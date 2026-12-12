//! Writing a picture that was edited: in the format its name says, with what the original said
//! about itself (when it was taken, with which camera, where).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/wic/-wic-codec-readingwritingmetadata>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wincodecsdk/nn-wincodecsdk-iwicmetadatablockwriter>
//! - <https://learn.microsoft.com/en-us/windows/win32/wic/-wic-creating-encoder#encoder-options-usage>

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{E_ACCESSDENIED, GENERIC_WRITE};
use windows::Win32::Graphics::Imaging::{
    GUID_ContainerFormatBmp, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng,
    GUID_ContainerFormatTiff, GUID_MetadataFormatChunkcHRM, GUID_MetadataFormatChunkgAMA,
    GUID_MetadataFormatChunkiCCP, GUID_MetadataFormatUnknown, GUID_WICPixelFormat24bppBGR,
    GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA, IWICBitmapFrameDecode,
    IWICBitmapFrameEncode, IWICBitmapSource, IWICMetadataBlockReader, IWICMetadataBlockWriter,
    IWICMetadataQueryReader, IWICMetadataQueryWriter, WICBitmapDitherTypeNone,
    WICBitmapEncoderNoCache, WICBitmapPaletteTypeMedianCut,
};
use windows::Win32::System::Com::StructuredStorage::{IPropertyBag2, PROPBAG2, PROPVARIANT};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface, PCWSTR, PWSTR};

use crate::{Pixels, Renderer, Result};

/// JPEG's quality: hard to tell from the original, and not much bigger.
const QUALITY: f32 = 0.93;

/// The format of a file of that name, if it is one that can be written.
fn container(path: &Path) -> Option<GUID> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    Some(match ext.as_str() {
        "jpg" | "jpeg" | "jpe" | "jfif" => GUID_ContainerFormatJpeg,
        "png" => GUID_ContainerFormatPng,
        "bmp" | "dib" => GUID_ContainerFormatBmp,
        "tif" | "tiff" => GUID_ContainerFormatTiff,
        _ => return None,
    })
}

/// Whether pictures can be written to a file of that name.
pub fn can_write(path: &Path) -> bool {
    container(path).is_some()
}

impl Renderer {
    /// How many pictures a file has in it: the pages of a fax or a scan, the frames of an
    /// animation. (One, also when it can't be read.)
    pub fn pages(&self, path: &Path) -> u32 {
        let Ok(d) = self.decoder(&path.to_string_lossy()) else {
            return 1;
        };
        // SAFETY: a live decoder.
        unsafe { d.GetFrameCount() }.unwrap_or(1)
    }

    /// Writes `p` (upright, sRGB) to `to`, which is there whole or not at all, with the
    /// metadata of `from`, the picture it was made of. Not over a file of several pages, of
    /// which only this one would be left.
    pub fn save_edited(&self, from: &Path, to: &Path, p: &Pixels) -> Result<()> {
        let kind = container(to).ok_or_else(crow_win32::Error::empty)?;
        if to.exists() && self.pages(to) > 1 {
            let text = "the file has several pages, and only this one would be left";
            return Err(crow_win32::Error::new(E_ACCESSDENIED, text));
        }
        let mut name = to.as_os_str().to_owned();
        name.push(".new");
        let tmp = PathBuf::from(name);
        // What can't be taken over is no reason not to save the picture.
        let done = self
            .write_edited(Some(from), &tmp, kind, p)
            .or_else(|_| self.write_edited(None, &tmp, kind, p))
            .and_then(|()| Ok(std::fs::rename(&tmp, to)?));
        if done.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        done
    }

    fn write_edited(&self, from: Option<&Path>, to: &Path, kind: GUID, p: &Pixels) -> Result<()> {
        let wic = self.wic()?;
        let see_through = (kind == GUID_ContainerFormatPng || kind == GUID_ContainerFormatTiff)
            && p.data.as_chunks::<4>().0.iter().any(|c| c[3] < 255);
        let mut format = if see_through {
            GUID_WICPixelFormat32bppBGRA
        } else {
            GUID_WICPixelFormat24bppBGR
        };
        let flat;
        let data = if see_through {
            &p.data
        } else {
            flat = crate::raster::on_white(&p.data);
            &flat
        };
        // SAFETY: the source buffer is as `Pixels` says; strings and structs outlive their
        // calls; all objects (and the files they hold open) are released at the end.
        unsafe {
            let src = wic.CreateBitmapFromMemory(
                p.width,
                p.height,
                &GUID_WICPixelFormat32bppPBGRA,
                p.width * 4,
                data,
            )?;
            let path = crow_win32::wide(&to.to_string_lossy());
            let stream = wic.CreateStream()?;
            stream.InitializeFromFilename(PCWSTR(path.as_ptr()), GENERIC_WRITE.0)?;
            let encoder = wic.CreateEncoder(&kind, core::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame: Option<IWICBitmapFrameEncode> = None;
            let mut options: Option<IPropertyBag2> = None;
            encoder.CreateNewFrame(&mut frame, &mut options)?;
            let frame = frame.ok_or_else(crow_win32::Error::empty)?;
            if let Some(o) = &options
                && kind == GUID_ContainerFormatJpeg
            {
                let mut name = crow_win32::wide("ImageQuality");
                let what = PROPBAG2 {
                    pstrName: PWSTR(name.as_mut_ptr()),
                    ..Default::default()
                };
                let _ = o.Write(1, &what, &VARIANT::from(QUALITY));
            }
            frame.Initialize(options.as_ref())?;
            frame.SetSize(p.width, p.height)?;
            frame.SetPixelFormat(&mut format)?;
            let decoder = from.and_then(|f| self.decoder(&f.to_string_lossy()).ok());
            if let Some(f) = decoder.as_ref().and_then(|d| d.GetFrame(0).ok()) {
                let _ = copy_metadata(&f, &frame, (p.width, p.height));
            }
            let c = wic.CreateFormatConverter()?;
            c.Initialize(
                &src,
                &format,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )?;
            let source: IWICBitmapSource = c.cast()?;
            frame.WriteSource(&source, core::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()
        }
    }
}

/// Gives a new frame the metadata of the frame it was made of. Blocks are copied as they are
/// between files of one format; from another format, the photo's own block (EXIF) is.
///
/// # Safety
/// Both must be live; `to` is initialized and has its size, but no pixels yet.
unsafe fn copy_metadata(
    from: &IWICBitmapFrameDecode,
    to: &IWICBitmapFrameEncode,
    size: (u32, u32),
) -> Result<()> {
    // SAFETY: per the contract; names are NUL-terminated and values outlive their calls.
    unsafe {
        let there: IWICMetadataBlockReader = from.cast()?;
        let here: IWICMetadataBlockWriter = to.cast()?;
        let w = to.GetMetadataQueryWriter()?;
        let kind = w.GetContainerFormat()?;
        if there.GetContainerFormat()? == kind {
            here.InitializeFromBlockReader(&there)?;
            // The pixels are sRGB now. A color profile of the old ones would turn them again
            // (a photo in Display P3 or Adobe RGB came out too bright), and what WIC does not
            // know of a JPEG (its profile is one, multi-picture offsets another) is not true
            // of a new one.
            let jpeg = kind == GUID_ContainerFormatJpeg;
            let stale = |f: GUID| {
                [
                    GUID_MetadataFormatChunkiCCP,
                    GUID_MetadataFormatChunkgAMA,
                    GUID_MetadataFormatChunkcHRM,
                ]
                .contains(&f)
                    || (jpeg && f == GUID_MetadataFormatUnknown)
            };
            for i in (0..here.GetCount()?).rev() {
                let format = here.GetWriterByIndex(i).and_then(|w| w.GetMetadataFormat());
                if format.is_ok_and(stale) {
                    here.RemoveWriterByIndex(i)?;
                }
            }
        } else if kind == GUID_ContainerFormatJpeg {
            let q = from.GetMetadataQueryReader()?;
            if let Some(v) = get(&q, "/ifd") {
                set(&w, "/app1/ifd", &v);
            }
        }
        // It stands upright now, and has another size. The small copy inside it is the old
        // picture's.
        let w = to.GetMetadataQueryWriter()?;
        let q: IWICMetadataQueryReader = w.cast()?;
        for ifd in ["/app1/ifd", "/ifd"] {
            for (tag, value) in [
                ("{ushort=274}", PROPVARIANT::from(1u16)),
                ("exif/{ushort=40962}", PROPVARIANT::from(size.0)),
                ("exif/{ushort=40963}", PROPVARIANT::from(size.1)),
            ] {
                let name = format!("{ifd}/{tag}");
                if get(&q, &name).is_some() {
                    set(&w, &name, &value);
                }
            }
        }
        // TIFF keeps its profile among its tags.
        for name in ["/app1/thumb", "/ifd/{ushort=34675}"] {
            let name = crow_win32::wide(name);
            let _ = w.RemoveMetadataByName(PCWSTR(name.as_ptr()));
        }
    }
    Ok(())
}

/// # Safety
/// `q` must be live.
unsafe fn get(q: &IWICMetadataQueryReader, name: &str) -> Option<PROPVARIANT> {
    let name = crow_win32::wide(name);
    let mut v = PROPVARIANT::default();
    // SAFETY: per the contract; NUL-terminated name; the value is cleared when it is dropped.
    unsafe { q.GetMetadataByName(PCWSTR(name.as_ptr()), &mut v).ok()? };
    Some(v)
}

/// # Safety
/// `w` must be live.
unsafe fn set(w: &IWICMetadataQueryWriter, name: &str, v: &PROPVARIANT) {
    let name = crow_win32::wide(name);
    // SAFETY: per the contract; NUL-terminated name; the value outlives the call.
    let _ = unsafe { w.SetMetadataByName(PCWSTR(name.as_ptr()), v) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32) -> Pixels {
        Pixels {
            width: w,
            height: h,
            data: (0..w * h)
                .flat_map(|i| [(i % 251) as u8, 90, 200, 255])
                .collect(),
        }
    }

    /// Writes a JPEG with EXIF in it, as a camera held sideways does.
    fn photo(r: &Renderer, path: &Path) {
        let wic = r.wic().unwrap();
        let p = picture(64, 48);
        // SAFETY: as in `write_edited`.
        unsafe {
            let src = wic
                .CreateBitmapFromMemory(64, 48, &GUID_WICPixelFormat32bppPBGRA, 256, &p.data)
                .unwrap();
            let name = crow_win32::wide(&path.to_string_lossy());
            let stream = wic.CreateStream().unwrap();
            stream
                .InitializeFromFilename(PCWSTR(name.as_ptr()), GENERIC_WRITE.0)
                .unwrap();
            let e = wic
                .CreateEncoder(&GUID_ContainerFormatJpeg, core::ptr::null())
                .unwrap();
            e.Initialize(&stream, WICBitmapEncoderNoCache).unwrap();
            let mut frame: Option<IWICBitmapFrameEncode> = None;
            e.CreateNewFrame(&mut frame, core::ptr::null_mut()).unwrap();
            let frame = frame.unwrap();
            frame.Initialize(None).unwrap();
            frame.SetSize(64, 48).unwrap();
            let mut f = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut f).unwrap();
            let w = frame.GetMetadataQueryWriter().unwrap();
            let iso = "/app1/ifd/exif/{ushort=34855}";
            set(&w, "/app1/ifd/{ushort=274}", &PROPVARIANT::from(6u16));
            set(&w, iso, &PROPVARIANT::from(400u16));
            let c = wic.CreateFormatConverter().unwrap();
            let (none, median) = (WICBitmapDitherTypeNone, WICBitmapPaletteTypeMedianCut);
            c.Initialize(&src, &f, none, None, 0.0, median).unwrap();
            let s: IWICBitmapSource = c.cast().unwrap();
            frame.WriteSource(&s, core::ptr::null()).unwrap();
            frame.Commit().unwrap();
            e.Commit().unwrap();
        }
    }

    /// Writes a picture that has a color profile in it.
    fn profiled(r: &Renderer, path: &Path, kind: GUID) {
        let wic = r.wic().unwrap();
        let p = picture(8, 8);
        let windows = std::env::var("SystemRoot").unwrap();
        let icc = format!(r"{windows}\System32\spool\drivers\color\sRGB Color Space Profile.icm");
        // SAFETY: as in `write_edited`; the profile's name outlives its call.
        unsafe {
            let src = wic
                .CreateBitmapFromMemory(8, 8, &GUID_WICPixelFormat32bppPBGRA, 32, &p.data)
                .unwrap();
            let name = crow_win32::wide(&path.to_string_lossy());
            let stream = wic.CreateStream().unwrap();
            stream
                .InitializeFromFilename(PCWSTR(name.as_ptr()), GENERIC_WRITE.0)
                .unwrap();
            let e = wic.CreateEncoder(&kind, core::ptr::null()).unwrap();
            e.Initialize(&stream, WICBitmapEncoderNoCache).unwrap();
            let mut frame: Option<IWICBitmapFrameEncode> = None;
            e.CreateNewFrame(&mut frame, core::ptr::null_mut()).unwrap();
            let frame = frame.unwrap();
            frame.Initialize(None).unwrap();
            frame.SetSize(8, 8).unwrap();
            let mut f = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut f).unwrap();
            let context = wic.CreateColorContext().unwrap();
            let icc = crow_win32::wide(&icc);
            context
                .InitializeFromFilename(PCWSTR(icc.as_ptr()))
                .unwrap();
            frame.SetColorContexts(&[Some(context)]).unwrap();
            let c = wic.CreateFormatConverter().unwrap();
            let (none, median) = (WICBitmapDitherTypeNone, WICBitmapPaletteTypeMedianCut);
            c.Initialize(&src, &f, none, None, 0.0, median).unwrap();
            let s: IWICBitmapSource = c.cast().unwrap();
            frame.WriteSource(&s, core::ptr::null()).unwrap();
            frame.Commit().unwrap();
            e.Commit().unwrap();
        }
    }

    fn profiles(r: &Renderer, path: &Path) -> u32 {
        let d = r.decoder(&path.to_string_lossy()).unwrap();
        let mut n = 0;
        // SAFETY: live objects; no contexts are asked for, only how many there are.
        unsafe {
            d.GetFrame(0)
                .unwrap()
                .GetColorContexts(&mut [], &mut n)
                .unwrap();
        }
        n
    }

    /// What is saved is sRGB, and says no other profile.
    #[test]
    fn no_old_color_profile() {
        let _com = crow_win32::com::init_mta();
        let r = Renderer::new().unwrap();
        let dir = std::env::temp_dir().join(format!("crow-profiled-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, kind) in [
            ("a.jpg", GUID_ContainerFormatJpeg),
            ("a.png", GUID_ContainerFormatPng),
            ("a.tif", GUID_ContainerFormatTiff),
        ] {
            let from = dir.join(name);
            profiled(&r, &from, kind);
            assert_eq!(profiles(&r, &from), 1, "{name}");
            let to = dir.join(format!("edited-{name}"));
            r.save_edited(&from, &to, &picture(8, 8)).unwrap();
            assert_eq!(profiles(&r, &to), 0, "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn number(r: &Renderer, path: &Path, name: &str) -> Option<u32> {
        let d = r.decoder(&path.to_string_lossy()).ok()?;
        // SAFETY: live objects.
        unsafe {
            let q = d.GetFrame(0).ok()?.GetMetadataQueryReader().ok()?;
            u32::try_from(&get(&q, name)?).ok()
        }
    }

    #[test]
    fn keeps_what_the_photo_says_and_stands_upright() {
        let _com = crow_win32::com::init_mta();
        let r = Renderer::new().unwrap();
        let dir = std::env::temp_dir().join(format!("crow-edited-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let from = dir.join("camera.jpg");
        photo(&r, &from);
        assert_eq!(number(&r, &from, "/app1/ifd/{ushort=274}"), Some(6));
        let shown = r
            .decode_photo(&from.to_string_lossy(), (u32::MAX, u32::MAX), 0)
            .unwrap();
        assert_eq!(shown.full, (48, 64)); // stood upright
        let to = dir.join("edited.jpg");
        r.save_edited(&from, &to, &shown.pixels).unwrap();
        assert_eq!(number(&r, &to, "/app1/ifd/{ushort=274}"), Some(1));
        assert_eq!(number(&r, &to, "/app1/ifd/exif/{ushort=34855}"), Some(400));
        let again = r
            .decode_photo(&to.to_string_lossy(), (1000, 1000), 0)
            .unwrap();
        assert_eq!(again.full, (48, 64));
        // Over the original, and into other formats.
        r.save_edited(&from, &from, &shown.pixels).unwrap();
        assert_eq!(number(&r, &from, "/app1/ifd/{ushort=274}"), Some(1));
        let png = dir.join("edited.png");
        r.save_edited(&from, &png, &shown.pixels).unwrap();
        assert_eq!(r.file_image_size(&png.to_string_lossy()), Ok((48, 64)));
        let tif = dir.join("edited.tif");
        r.save_edited(&from, &tif, &shown.pixels).unwrap();
        // TIFF has EXIF in another place, where it can be read from, not written to.
        assert_eq!(r.file_image_size(&tif.to_string_lossy()), Ok((48, 64)));
        r.save_edited(&tif, &to, &shown.pixels).unwrap();
        assert!(!can_write(Path::new("a.webp")) && can_write(Path::new("a.JPG")));
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(left.len(), 4); // nothing half written
        let _ = std::fs::remove_dir_all(&dir);
    }
}
