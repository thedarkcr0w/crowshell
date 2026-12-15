//! A film as pictures, one after the other, already at the size they are shown at: what a USB
//! screen with a film behind its gadgets is sent. Media Foundation's source reader decodes
//! (with the graphics card where Windows' decoders use it without one of ours) and its video
//! processor turns each picture into BGRA of the size asked for; of a film that is cut to fill
//! the screen only the part that is seen is made ([`IMFVideoProcessorControl`]), so no
//! picture larger than the screen is ever kept. No sound is read.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/medfound/source-reader>
//! - <https://learn.microsoft.com/en-us/windows/win32/medfound/mf-source-reader-enable-advanced-video-processing>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/mfreadwrite/nf-mfreadwrite-imfsourcereaderex-gettransformforstream>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/mfidl/nf-mfidl-imfvideoprocessorcontrol-setsourcerectangle>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/mfobjects/nf-mfobjects-imf2dbuffer-lock2d>
//! - <https://learn.microsoft.com/en-us/windows/win32/directshow/avdecnumworkerthreads-property>
//!   (one thread of the decoder's: by itself it takes one a core, and memory for each)
//! - <https://learn.microsoft.com/en-us/windows/win32/medfound/mf-low-latency>
//! - <https://learn.microsoft.com/en-us/windows/win32/medfound/mf-source-reader-d3d-manager>
//!   (the graphics card decodes; its pictures are copied into memory as they are read)

use std::path::Path;

use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVDecNumWorkerThreads, ICodecAPI, IMF2DBuffer, IMFAttributes, IMFMediaType, IMFSample,
    IMFSourceReader, IMFSourceReaderEx, IMFTransform, IMFVideoProcessorControl, MF_LOW_LATENCY,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_PD_DURATION, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_D3D_MANAGER, MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_ERROR, MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL,
    MFMediaType_Video, MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantClear, PropVariantToInt64,
};
use windows::core::{GUID, Interface, PCWSTR};

/// Media Foundation counts in tenths of microseconds.
const SECOND: f64 = 10_000_000.0;
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
/// The largest picture a film is read at (when the part that is seen can't be asked for).
const MOST_PIXELS: u64 = 4096 * 4096;

/// What part of a film's pictures is wanted, at which size: the size the whole picture is
/// scaled to, and the part of that which is seen (x, y, width, height).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Wanted {
    pub scaled: (u32, u32),
    pub crop: (u32, u32, u32, u32),
    /// Pictures a second, at most (the video processor leaves out the others before it
    /// works on them); 0: as many as the film has.
    pub fps: u32,
}

/// An open film. Stays on the thread it was opened on, which needs a COM apartment.
pub struct Stills {
    reader: IMFSourceReader,
    /// The size of its pictures as they are stored.
    pub source: (u32, u32),
    /// The size of what [`Stills::read`] gives.
    pub size: (u32, u32),
    /// What is cut from each picture here, when the video processor couldn't do it: the part
    /// (x, y) of pictures of `made` pixels.
    cut: Option<((u32, u32), (u32, u32))>,
    /// How long it is.
    pub seconds: f64,
    /// The last picture read, until it is copied or the next is read.
    held: Option<IMFSample>,
}

fn both(a: u32, b: u32) -> u64 {
    (u64::from(a) << 32) | u64::from(b)
}

impl Stills {
    /// Opens a film; `plan` says, of the size of its pictures, what is wanted of them.
    /// `hardware`: the graphics card decodes where it can (a Direct3D device of its own is
    /// made for it: its driver is loaded into the process).
    pub fn open(
        path: &Path,
        hardware: bool,
        plan: impl FnOnce((u32, u32)) -> Wanted,
    ) -> crate::Result<Self> {
        crate::decode::start()?;
        let w = crate::wide(&path.to_string_lossy());
        // SAFETY: a NUL-terminated path; out-pointers are locals that outlive the calls; COM
        // interfaces are released on drop; the property is cleared once.
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 3)?;
            let attrs = attrs.ok_or_else(crate::Error::empty)?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            // No pictures decoded ahead: each is shown as it comes.
            attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
            if hardware && let Ok(m) = crate::video::decoders() {
                attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
                attrs.SetUnknown(
                    &MF_SOURCE_READER_D3D_MANAGER,
                    &m.cast::<windows::core::IUnknown>()?,
                )?;
            }
            let reader = MFCreateSourceReaderFromURL(PCWSTR(w.as_ptr()), &attrs)?;
            let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            reader.SetStreamSelection(VIDEO, true)?;
            let native = reader.GetNativeMediaType(VIDEO, 0)?;
            let both = native.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let source = ((both >> 32) as u32, both as u32);
            if source.0 == 0 || source.1 == 0 {
                return Err(E_FAIL.into());
            }
            let want = plan(source);
            let fps = want.fps;
            let (sw, sh) = (want.scaled.0.max(1), want.scaled.1.max(1));
            let (cx, cy, cw, ch) = want.crop;
            let (cw, ch) = (cw.clamp(1, sw), ch.clamp(1, sh));
            let (cx, cy) = (cx.min(sw - cw), cy.min(sh - ch));
            let whole = (cx, cy, cw, ch) == (0, 0, sw, sh);
            let mut stills = Self {
                reader,
                source,
                size: (cw, ch),
                cut: None,
                seconds: 0.0,
                held: None,
            };
            // Only the part that is seen, at its size, when the video processor lets it be
            // asked for; else the whole picture, cut here.
            let cropped = !whole && {
                stills.output((cw, ch), fps).is_ok() && {
                    let to = |v: u32, of: u32, src: u32| {
                        (f64::from(v) * f64::from(src) / f64::from(of)).round() as i32
                    };
                    let r = RECT {
                        left: to(cx, sw, source.0),
                        top: to(cy, sh, source.1),
                        right: to(cx + cw, sw, source.0),
                        bottom: to(cy + ch, sh, source.1),
                    };
                    stills
                        .processor()
                        .is_some_and(|p| p.SetSourceRectangle(Some(&r)).is_ok())
                }
            };
            if !cropped {
                if u64::from(sw) * u64::from(sh) > MOST_PIXELS {
                    return Err(E_FAIL.into());
                }
                stills.output((sw, sh), fps)?;
                if !whole {
                    stills.cut = Some(((sw, sh), (cx, cy)));
                }
            }
            stills.one_thread();
            stills.seconds = stills
                .reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .and_then(|mut v| {
                    let n = PropVariantToInt64(&v).ok();
                    let _ = PropVariantClear(&mut v);
                    n
                })
                .map_or(0.0, |n| n as f64 / SECOND);
            Ok(stills)
        }
    }

    /// Asks for BGRA pictures of `size`, `fps` a second at most where that can be asked for.
    fn output(&self, size: (u32, u32), fps: u32) -> crate::Result<()> {
        // SAFETY: a media type of our own, handed over for the call.
        unsafe {
            let want: IMFMediaType = MFCreateMediaType()?;
            want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            want.SetUINT64(&MF_MT_FRAME_SIZE, both(size.0, size.1))?;
            if fps > 0 {
                want.SetUINT64(&MF_MT_FRAME_RATE, both(fps, 1))?;
                if self.reader.SetCurrentMediaType(VIDEO, None, &want).is_ok() {
                    return Ok(());
                }
                want.DeleteItem(&MF_MT_FRAME_RATE)?;
            }
            self.reader.SetCurrentMediaType(VIDEO, None, &want)
        }
    }

    /// Has the decoder work on one thread, not one a core (each with pictures of its own).
    fn one_thread(&self) {
        let Ok(ex) = self.reader.cast::<IMFSourceReaderEx>() else {
            return;
        };
        let one = windows::Win32::System::Variant::VARIANT::from(1u32);
        for i in 0..8 {
            let mut t: Option<IMFTransform> = None;
            // SAFETY: the out-pointer is a local; the value outlives the call that reads it.
            unsafe {
                if ex.GetTransformForStream(VIDEO, i, None, &mut t).is_err() {
                    return;
                }
                if let Some(c) = t.and_then(|t| t.cast::<ICodecAPI>().ok()) {
                    let _ = c.SetValue(&CODECAPI_AVDecNumWorkerThreads, &one);
                }
            }
        }
    }

    /// The video processor the reader put after the decoder.
    fn processor(&self) -> Option<IMFVideoProcessorControl> {
        let ex: IMFSourceReaderEx = self.reader.cast().ok()?;
        for i in 0..8 {
            let mut t: Option<IMFTransform> = None;
            // SAFETY: the out-pointer is a local; no category is asked for.
            unsafe { ex.GetTransformForStream(VIDEO, i, None, &mut t) }.ok()?;
            if let Some(p) = t.and_then(|t| t.cast::<IMFVideoProcessorControl>().ok()) {
                return Some(p);
            }
        }
        None
    }

    /// Reads the next picture; when in the film it is, in seconds. `None` at the end. It is
    /// only copied when asked ([`Stills::copy`]).
    pub fn read(&mut self) -> crate::Result<Option<f64>> {
        self.held = None;
        loop {
            let (mut flags, mut at) = (0u32, 0i64);
            let mut sample: Option<IMFSample> = None;
            // SAFETY: out-pointers are locals.
            unsafe {
                self.reader.ReadSample(
                    VIDEO,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut at),
                    Some(&mut sample),
                )?;
            }
            // After an error it is not to be asked again, says the documentation.
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(E_FAIL.into());
            }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                self.check_size()?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
            // A gap in the stream: there is more after it.
            let Some(sample) = sample else { continue };
            self.held = Some(sample);
            return Ok(Some(at as f64 / SECOND));
        }
    }

    /// The pictures are still of the size asked for (a film may change its own midway).
    fn check_size(&self) -> crate::Result<()> {
        let made = self.cut.map_or(self.size, |c| c.0);
        // SAFETY: plain getters of the reader's current type.
        let both = unsafe {
            self.reader
                .GetCurrentMediaType(VIDEO)?
                .GetUINT64(&MF_MT_FRAME_SIZE)?
        };
        if ((both >> 32) as u32, both as u32) != made {
            return Err(E_FAIL.into());
        }
        Ok(())
    }

    /// The picture read last, as opaque BGRA rows of [`Stills::size`] written into `into`
    /// (made as large as one is).
    pub fn copy(&self, into: &mut Vec<u8>) -> crate::Result<()> {
        let sample = self.held.as_ref().ok_or_else(crate::Error::empty)?;
        let (w, h) = self.size;
        let (made, (cx, cy)) = self.cut.unwrap_or((self.size, (0, 0)));
        let row = w as usize * 4;
        into.clear();
        into.resize(row * h as usize, 0);
        // SAFETY: the buffer is locked while it is read and unlocked once; rows are read
        // within the pitch Lock2D reports (or the length Lock reports) for pictures of `made`
        // pixels, of which the part (cx, cy, w, h) lies within (checked when it was opened,
        // and the size again on every change of type).
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let two: Option<IMF2DBuffer> = buffer.cast().ok();
            let (mut first, mut pitch) = (core::ptr::null_mut::<u8>(), 0i32);
            let mut length = 0u32;
            let locked2d = match &two {
                Some(t) => t.Lock2D(&mut first, &mut pitch).is_ok(),
                None => false,
            };
            if !locked2d {
                // Rows from the bottom up when the type says its stride is negative.
                let up = self
                    .reader
                    .GetCurrentMediaType(VIDEO)
                    .and_then(|t| t.GetUINT32(&MF_MT_DEFAULT_STRIDE))
                    .is_ok_and(|s| (s as i32) < 0);
                buffer.Lock(&mut first, None, Some(&mut length))?;
                pitch = (made.0 * 4) as i32;
                if (length as usize) < made.0 as usize * 4 * made.1 as usize {
                    let _ = buffer.Unlock();
                    return Err(E_FAIL.into());
                }
                if up {
                    first = first.add((made.1 as usize - 1) * made.0 as usize * 4);
                    pitch = -pitch;
                }
            }
            for y in 0..h as usize {
                let src = first
                    .offset((cy as isize + y as isize) * pitch as isize)
                    .add(cx as usize * 4);
                let line = core::slice::from_raw_parts(src, row);
                let out = &mut into[y * row..(y + 1) * row];
                out.copy_from_slice(line);
                // X8R8G8B8: the fourth byte is anything.
                out.as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .for_each(|p| p[3] = 255);
            }
            match (&two, locked2d) {
                (Some(t), true) => t.Unlock2D()?,
                _ => buffer.Unlock()?,
            }
        }
        Ok(())
    }

    /// From the beginning again.
    pub fn rewind(&mut self) -> crate::Result<()> {
        self.held = None;
        let at = PROPVARIANT::from(0i64);
        // SAFETY: no time format means the usual one; the value outlives the call.
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &at) }
    }
}

/// Writes a short H.264 film whose pictures `picture(i)` draws (opaque BGRA, `w` x `h`), for
/// checks; `Err` where Windows has no H.264 encoder.
pub fn write_film(
    path: &Path,
    (w, h): (u32, u32),
    rate: u32,
    frames: u32,
    mut picture: impl FnMut(u32) -> Vec<u8>,
) -> crate::Result<()> {
    use windows::Win32::Media::MediaFoundation::{
        IMFSinkWriter, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_INTERLACE_MODE,
        MF_MT_PIXEL_ASPECT_RATIO, MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL,
        MFVideoFormat_H264, MFVideoInterlace_Progressive,
    };
    crate::decode::start()?;
    let wide = crate::wide(&path.to_string_lossy());
    let progressive = MFVideoInterlace_Progressive.0 as u32;
    // SAFETY: a NUL-terminated path; media types and samples are our own; buffers are locked
    // while they are written and within the length they were made with, and unlocked once.
    unsafe {
        let writer: IMFSinkWriter =
            MFCreateSinkWriterFromURL(PCWSTR(wide.as_ptr()), None, None::<&IMFAttributes>)?;
        let out: IMFMediaType = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, 800_000)?;
        out.SetUINT32(&MF_MT_INTERLACE_MODE, progressive)?;
        out.SetUINT64(&MF_MT_FRAME_SIZE, both(w, h))?;
        out.SetUINT64(&MF_MT_FRAME_RATE, both(rate, 1))?;
        out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, both(1, 1))?;
        let stream = writer.AddStream(&out)?;
        let input: IMFMediaType = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, progressive)?;
        input.SetUINT64(&MF_MT_FRAME_SIZE, both(w, h))?;
        input.SetUINT64(&MF_MT_FRAME_RATE, both(rate, 1))?;
        input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, both(1, 1))?;
        // Rows from the top down.
        input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
        writer.SetInputMediaType(stream, &input, None)?;
        writer.BeginWriting()?;
        let length = w * h * 4;
        let each = (SECOND / f64::from(rate.max(1))) as i64;
        for i in 0..frames {
            let pixels = picture(i);
            if pixels.len() != length as usize {
                return Err(E_FAIL.into());
            }
            let buffer = MFCreateMemoryBuffer(length)?;
            let mut at = core::ptr::null_mut::<u8>();
            buffer.Lock(&mut at, None, None)?;
            core::ptr::copy_nonoverlapping(pixels.as_ptr(), at, pixels.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(length)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(each * i64::from(i))?;
            sample.SetSampleDuration(each)?;
            writer.WriteSample(stream, &sample)?;
        }
        writer.Finalize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Left half red, right half blue, a green band at the top; brighter with each picture.
    fn picture(w: u32, h: u32, i: u32) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let level = 120 + (i * 10).min(130) as u8;
                if y < h / 4 {
                    v.extend([0, 200, 0, 255]);
                } else if x < w / 2 {
                    v.extend([0, 0, level, 255]);
                } else {
                    v.extend([level, 0, 0, 255]);
                }
            }
        }
        v
    }

    #[test]
    fn films_become_pictures_of_the_size_asked_for() {
        let _com = crate::com::init_mta();
        let dir = std::env::temp_dir().join(format!("crow-stills-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("halves.mp4");
        let (w, h) = (160, 96);
        if let Err(e) = write_film(&path, (w, h), 10, 12, |i| picture(w, h, i)) {
            eprintln!("no film made here (no H.264 encoder?): {e}");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        // The whole film, smaller.
        let mut s = Stills::open(&path, false, |src| {
            assert_eq!(src, (w, h));
            Wanted {
                scaled: (80, 48),
                crop: (0, 0, 80, 48),
                fps: 0,
            }
        })
        .unwrap();
        assert_eq!(s.size, (80, 48));
        assert!(s.seconds > 1.0 && s.seconds < 1.5, "{}", s.seconds);
        let mut buf = Vec::new();
        let at = s.read().unwrap().unwrap();
        s.copy(&mut buf).unwrap();
        assert!(at < 0.05);
        assert_eq!(buf.len(), 80 * 48 * 4);
        let px = |b: &[u8], x: usize, y: usize, w: usize| {
            let i = (y * w + x) * 4;
            [b[i], b[i + 1], b[i + 2], b[i + 3]]
        };
        // Red on the left, blue on the right, opaque, the right way up.
        let left = px(&buf, 10, 30, 80);
        let right = px(&buf, 70, 30, 80);
        let top = px(&buf, 40, 4, 80);
        assert!(left[2] > 80 && left[0] < 60 && left[3] == 255, "{left:?}");
        assert!(right[0] > 80 && right[2] < 60, "{right:?}");
        assert!(top[1] > 120 && top[0] < 60 && top[2] < 60, "{top:?}");
        // Skipped ones are not copied; all of them, then the end (nothing to copy), then again
        // from the start.
        let mut n = 1;
        while s.read().unwrap().is_some() {
            n += 1;
        }
        // All of them (the decoder in low latency may keep the very last one).
        assert!((11..=12).contains(&n), "{n}");
        assert!(s.copy(&mut buf).is_err());
        s.rewind().unwrap();
        assert!(s.read().unwrap().is_some());
        assert!(s.copy(&mut buf).is_ok());
        drop(s);
        // Only the right half, twice as large: all blue.
        let mut s = Stills::open(&path, false, |_| Wanted {
            scaled: (320, 192),
            crop: (180, 60, 120, 100),
            fps: 0,
        })
        .unwrap();
        assert_eq!(s.size, (120, 100));
        // Windows' video processor made only that part.
        assert!(s.cut.is_none());
        s.read().unwrap().unwrap();
        s.copy(&mut buf).unwrap();
        assert_eq!(buf.len(), 120 * 100 * 4);
        for (x, y) in [(5, 5), (60, 50), (115, 95)] {
            let p = px(&buf, x, y, 120);
            assert!(p[0] > 80 && p[2] < 60, "{x},{y}: {p:?}");
        }
        drop(s);
        assert!(
            Stills::open(&dir.join("none.mp4"), false, |_| Wanted {
                scaled: (1, 1),
                crop: (0, 0, 1, 1),
                fps: 0,
            })
            .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A film of ten seconds that moves (1080p), for measuring what showing one costs:
    /// `CROWSHELL_STILLS_FILM=<file.mp4> cargo test -p crow-win32 a_film_to_measure_with --
    /// --ignored`.
    #[test]
    #[ignore = "makes a film for measuring"]
    fn a_film_to_measure_with() {
        let Some(path) = std::env::var_os("CROWSHELL_STILLS_FILM") else {
            return;
        };
        let _com = crate::com::init_mta();
        // `CROWSHELL_STILLS_SIZE=1920x462`: of another size.
        let (w, h) = std::env::var("CROWSHELL_STILLS_SIZE")
            .ok()
            .and_then(|v| {
                let (w, h) = v.split_once('x')?;
                Some((w.parse().ok()?, h.parse().ok()?))
            })
            .unwrap_or((1920u32, 1080u32));
        // A wide band of colors that slides along, and a bright bar that goes down.
        let band: Vec<u8> = (0..w * 2)
            .flat_map(|x| {
                let t = x as f32 / w as f32 * std::f32::consts::TAU;
                let c = |p: f32| ((t + p).sin() * 100.0 + 120.0) as u8;
                [c(0.0), c(2.1), c(4.2), 255]
            })
            .collect();
        write_film(std::path::Path::new(&path), (w, h), 30, 300, |i| {
            let shift = (i * 16 % w) as usize * 4;
            let mut v = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                if (y + i * 6) % h < 40 {
                    v.extend(std::iter::repeat_n(230u8, (w * 4) as usize));
                } else {
                    v.extend_from_slice(&band[shift..shift + (w * 4) as usize]);
                }
            }
            v
        })
        .unwrap();
    }
}
