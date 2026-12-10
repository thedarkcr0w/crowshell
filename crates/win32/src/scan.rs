//! Scanners: what they can do, and scanning with one. By Windows' own scanning
//! (`Windows.Devices.Scanners`), which goes through the scanner's WIA driver and shows
//! nothing. Everything here waits for the scanner: worker threads only, in a multithreaded
//! apartment.
//!
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.devices.scanners.imagescanner>
//! - <https://learn.microsoft.com/en-us/windows/uwp/devices-sensors/scan-from-your-app>

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use windows::Devices::Enumeration::{DeviceClass, DeviceInformation};
use windows::Devices::Scanners::{
    IImageScannerFormatConfiguration, IImageScannerSourceConfiguration, ImageScanner,
    ImageScannerColorMode, ImageScannerFormat, ImageScannerResolution, ImageScannerScanSource,
};
use windows::Foundation::{IClosable, Rect};
use windows::Storage::Streams::FileRandomAccessStream;
use windows::Storage::{FileAccessMode, StorageFolder};
use windows::core::{HSTRING, Interface};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scanner {
    pub id: String,
    pub name: String,
}

/// The scanners that are connected.
pub fn list() -> crate::Result<Vec<Scanner>> {
    let found = DeviceInformation::FindAllAsyncDeviceClass(DeviceClass::ImageScanner)?.join()?;
    let mut out = Vec::new();
    for i in 0..found.Size()? {
        let d = found.GetAt(i)?;
        out.push(Scanner {
            id: d.Id()?.to_string_lossy(),
            name: d.Name()?.to_string_lossy(),
        });
    }
    Ok(out)
}

/// Where the paper lies.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Flatbed,
    Feeder,
    /// The scanner finds out.
    Auto,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Flatbed => "Flatbed",
            Source::Feeder => "Feeder",
            Source::Auto => "Automatic",
        }
    }

    fn raw(self) -> ImageScannerScanSource {
        match self {
            Source::Flatbed => ImageScannerScanSource::Flatbed,
            Source::Feeder => ImageScannerScanSource::Feeder,
            Source::Auto => ImageScannerScanSource::AutoConfigured,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Colors {
    Color,
    Gray,
    Black,
}

impl Colors {
    pub const ALL: [Colors; 3] = [Colors::Color, Colors::Gray, Colors::Black];

    pub fn name(self) -> &'static str {
        match self {
            Colors::Color => "Color",
            Colors::Gray => "Gray",
            Colors::Black => "Black and white",
        }
    }

    fn raw(self) -> ImageScannerColorMode {
        match self {
            Colors::Color => ImageScannerColorMode::Color,
            Colors::Gray => ImageScannerColorMode::Grayscale,
            Colors::Black => ImageScannerColorMode::Monochrome,
        }
    }
}

/// What a scanner can do with the paper in one place.
#[derive(Clone, Debug, PartialEq)]
pub struct Can {
    pub source: Source,
    pub colors: Vec<Colors>,
    /// The least and the most, in dots per inch; 0 where it decides itself.
    pub dpi: (u32, u32),
    /// The largest page, in inches.
    pub size: (f32, f32),
    pub both_sides: bool,
    pub preview: bool,
}

fn open(id: &str) -> crate::Result<ImageScanner> {
    ImageScanner::FromIdAsync(&HSTRING::from(id))?.join()
}

/// The settings of one of the places the paper lies in.
fn settings(s: &ImageScanner, source: Source) -> crate::Result<IImageScannerSourceConfiguration> {
    match source {
        Source::Flatbed => s.FlatbedConfiguration()?.cast(),
        Source::Feeder => s.FeederConfiguration()?.cast(),
        Source::Auto => Err(crate::Error::empty()),
    }
}

/// What a scanner can do.
pub fn abilities(id: &str) -> crate::Result<Vec<Can>> {
    let s = open(id)?;
    let mut out = Vec::new();
    for source in [Source::Flatbed, Source::Feeder, Source::Auto] {
        if !s.IsScanSourceSupported(source.raw()).unwrap_or(false) {
            continue;
        }
        let preview = s.IsPreviewSupported(source.raw()).unwrap_or(false);
        let mut can = Can {
            source,
            colors: Vec::new(),
            dpi: (0, 0),
            size: (0.0, 0.0),
            both_sides: false,
            preview,
        };
        if let Ok(c) = settings(&s, source) {
            can.colors = Colors::ALL
                .into_iter()
                .filter(|m| c.IsColorModeSupported(m.raw()).unwrap_or(false))
                .collect();
            let least = c.MinResolution().map_or(0.0, |r| r.DpiX);
            let most = c.MaxResolution().map_or(0.0, |r| r.DpiX);
            can.dpi = (least.ceil() as u32, most as u32);
            if let Ok(a) = c.MaxScanArea() {
                can.size = (a.Width, a.Height);
            }
        }
        if source == Source::Feeder {
            can.both_sides = s
                .FeederConfiguration()
                .and_then(|f| f.CanScanDuplex())
                .unwrap_or(false);
        }
        out.push(can);
    }
    // Automatic is only worth offering when there is nothing else.
    if out.len() > 1 {
        out.retain(|c| c.source != Source::Auto);
    }
    Ok(out)
}

/// What to scan, and how.
#[derive(Clone, Debug)]
pub struct Order {
    pub scanner: String,
    pub source: Source,
    pub colors: Colors,
    pub dpi: u32,
    pub both_sides: bool,
    /// The part of the flatbed, in inches: from the left, from the top, width, height.
    pub area: Option<(f32, f32, f32, f32)>,
}

type Cancel = Box<dyn Fn() + Send>;

/// Stops a scan that goes on.
#[derive(Clone, Default)]
pub struct Stop(Arc<Mutex<Option<Cancel>>>);

impl Stop {
    pub fn stop(&self) {
        if let Ok(f) = self.0.lock()
            && let Some(f) = &*f
        {
            f();
        }
    }
}

/// Formats that can be read again, the best first.
const FORMATS: [ImageScannerFormat; 4] = [
    ImageScannerFormat::Png,
    ImageScannerFormat::DeviceIndependentBitmap,
    ImageScannerFormat::Jpeg,
    ImageScannerFormat::Tiff,
];

fn set_format(c: &IImageScannerFormatConfiguration) {
    let best = FORMATS
        .into_iter()
        .find(|f| c.IsFormatSupported(*f).unwrap_or(false));
    if let Some(f) = best {
        let _ = c.SetFormat(f);
    }
}

/// Scans into picture files in `folder`, one for each page: their paths, in order.
pub fn scan(o: &Order, folder: &Path, stop: &Stop) -> crate::Result<Vec<PathBuf>> {
    let s = open(&o.scanner)?;
    match settings(&s, o.source) {
        Ok(c) => {
            if c.IsColorModeSupported(o.colors.raw()).unwrap_or(false) {
                c.SetColorMode(o.colors.raw())?;
            }
            if o.dpi > 0 {
                let dpi = o.dpi as f32;
                c.SetDesiredResolution(ImageScannerResolution {
                    DpiX: dpi,
                    DpiY: dpi,
                })?;
            }
            if let Some((x, y, w, h)) = o.area.filter(|_| o.source == Source::Flatbed) {
                c.SetSelectedScanRegion(Rect {
                    X: x,
                    Y: y,
                    Width: w,
                    Height: h,
                })?;
            }
            set_format(&c.cast()?);
        }
        Err(_) => set_format(&s.AutoConfiguration()?.cast()?),
    }
    if o.source == Source::Feeder {
        let f = s.FeederConfiguration()?;
        // All pages there are.
        let _ = f.SetMaxNumberOfPages(0);
        if f.CanScanDuplex().unwrap_or(false) {
            f.SetDuplex(o.both_sides)?;
        }
    }
    let path = HSTRING::from(folder.as_os_str());
    let folder = StorageFolder::GetFolderFromPathAsync(&path)?.join()?;
    let going = s.ScanFilesToFolderAsync(o.source.raw(), &folder)?;
    let ours = going.clone();
    if let Ok(mut f) = stop.0.lock() {
        *f = Some(Box::new(move || {
            let _ = ours.Cancel();
        }));
    }
    let done = going.join();
    if let Ok(mut f) = stop.0.lock() {
        *f = None;
    }
    let files = done?.ScannedFiles()?;
    let mut out = Vec::new();
    for i in 0..files.Size()? {
        out.push(PathBuf::from(files.GetAt(i)?.Path()?.to_os_string()));
    }
    Ok(out)
}

/// A quick look at what lies on the scanner, as a picture file.
pub fn preview(scanner: &str, source: Source, file: &Path) -> crate::Result<bool> {
    let s = open(scanner)?;
    std::fs::write(file, []).map_err(|_| crate::Error::empty())?;
    let path = HSTRING::from(file.as_os_str());
    let stream = FileRandomAccessStream::OpenAsync(&path, FileAccessMode::ReadWrite)?.join()?;
    let done = s
        .ScanPreviewToStreamAsync(source.raw(), &stream)?
        .join()
        .and_then(|r| r.Succeeded());
    stream.cast::<IClosable>()?.Close()?;
    done
}

/// What went wrong, for people. (Codes of `wiadef.h`.)
/// <https://learn.microsoft.com/en-us/windows/win32/wia/-wia-error-codes>
pub fn trouble(e: &crate::Error) -> String {
    let words = match e.code().0 as u32 {
        0x8021_0002 => "The paper is jammed.",
        0x8021_0003 => "There is no paper in the feeder.",
        0x8021_0004 => "There is a problem with the paper.",
        0x8021_0005 => "The scanner is off or not connected.",
        0x8021_0006 => "The scanner is busy.",
        0x8021_0007 => "The scanner is warming up: try again in a moment.",
        0x8021_0008 => "The scanner wants something: look at it.",
        0x8021_000A => "The scanner doesn't answer.",
        0x8021_000D => "The scanner is locked, or its light doesn't work.",
        0x8021_0016 => "The scanner's lid is open.",
        0x8021_0017 => "The scanner's lamp is off.",
        0x8021_0020 => "Several pages went in at once.",
        0x800704C7 => "Stopped.",
        _ => return e.message(),
    };
    words.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn troubles_have_words() {
        let e = |c: u32| crate::Error::from_hresult(windows::core::HRESULT(c as i32));
        assert!(trouble(&e(0x8021_0003)).contains("no paper"));
        assert!(!trouble(&e(0x8007_0005)).is_empty());
    }

    #[test]
    #[ignore = "asks for this machine's scanners"]
    fn lists_scanners() {
        let _com = crate::com::init_mta();
        for s in list().unwrap() {
            println!("{s:?} {:?}", abilities(&s.id));
        }
    }
}
