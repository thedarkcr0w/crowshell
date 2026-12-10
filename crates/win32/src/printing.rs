//! Putting pages on paper: the sheet a printer would use, and the job itself, either for
//! Direct2D's print control (`crow_render`) or as pictures through GDI. Waits for the print
//! service and the printer's driver: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/direct2d/printing-and-command-lists>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/documenttarget/nf-documenttarget-iprintdocumentpackagetargetfactory-createdocumentpackagetargetforprintjob>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/prntvpt/nf-prntvpt-ptconvertdevmodetoprintticket>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/documentproperties>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/how-to--print-using-the-gdi-print-api>

use windows::Win32::Foundation::{E_FAIL, HGLOBAL};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDCW, CreateICW, DEVMODE_COLLATE, DEVMODE_COLOR,
    DEVMODE_DUPLEX, DEVMODEW, DIB_RGB_COLORS, DM_COLLATE, DM_COLOR, DM_COPIES, DM_DUPLEX,
    DM_FORMNAME, DM_ORIENTATION, DM_PAPERLENGTH, DM_PAPERSIZE, DM_PAPERWIDTH, DeleteDC,
    GET_DEVICE_CAPS_INDEX, GetDeviceCaps, HDC, HORZRES, LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT,
    PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH, SRCCOPY, StretchDIBits, VERTRES,
};
use windows::Win32::Graphics::Printing::PrintTicket::{
    PTCloseProvider, PTConvertDevModeToPrintTicket, PTOpenProvider, kPTJobScope,
};
use windows::Win32::Storage::Xps::Printing::{
    IPrintDocumentPackageTargetFactory, PrintDocumentPackageTargetFactory,
};
use windows::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, STREAM_SEEK_SET};
use windows::core::{PCWSTR, w};

pub use windows::Win32::Storage::Xps::Printing::IPrintDocumentPackageTarget;

use crate::printers;
use crate::shell::Bgra;

/// How something is to be printed. What is `None` is as the printer has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub printer: String,
    pub paper: Option<i16>,
    pub landscape: bool,
    pub color: Option<bool>,
    pub both_sides: Option<bool>,
    pub copies: u16,
}

/// A sheet of paper in device-independent pixels (96 to an inch), and how much of its edges
/// the printer can't reach.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheet {
    pub w: f32,
    pub h: f32,
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Sheet {
    /// A4, where there is no printer to ask.
    pub fn a4(landscape: bool) -> Self {
        let (w, h) = (793.7, 1122.5);
        let edge = 16.0;
        Self {
            w: if landscape { h } else { w },
            h: if landscape { w } else { h },
            left: edge,
            top: edge,
            right: edge,
            bottom: edge,
        }
    }
}

/// A printer and everything that was chosen for it.
pub struct Setup {
    printer: Vec<u16>,
    /// A `DEVMODEW` and what the driver keeps behind it.
    mode: Vec<u64>,
    pub sheet: Sheet,
}

/// A device context of a printer's, deleted once.
struct Dc(HDC);

impl Drop for Dc {
    fn drop(&mut self) {
        // SAFETY: ours, made by CreateDCW or CreateICW.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

impl Dc {
    fn cap(&self, what: GET_DEVICE_CAPS_INDEX) -> f32 {
        // SAFETY: a live device context.
        unsafe { GetDeviceCaps(Some(self.0), what) as f32 }
    }
}

impl Setup {
    pub fn new(c: &Choice) -> crate::Result<Self> {
        let name = crate::wide(&c.printer);
        let p = printers::open_to_print(&c.printer)?;
        let mut mode = printers::devmode(&p, &name, None)?;
        {
            // SAFETY: the driver filled a whole DEVMODEW in our buffer.
            let d = unsafe { &mut *mode.as_mut_ptr().cast::<DEVMODEW>() };
            // SAFETY: a printer's DEVMODEW has this part of the union.
            let page = unsafe { &mut d.Anonymous1.Anonymous1 };
            let mut fields = DM_ORIENTATION.0 | DM_COPIES.0 | DM_COLLATE.0;
            page.dmOrientation = if c.landscape { 2 } else { 1 };
            page.dmCopies = c.copies.clamp(1, 999) as i16;
            d.dmCollate = DEVMODE_COLLATE(1);
            if let Some(n) = c.paper {
                page.dmPaperSize = n;
                d.dmFields.0 &= !(DM_PAPERLENGTH.0 | DM_PAPERWIDTH.0 | DM_FORMNAME.0);
                fields |= DM_PAPERSIZE.0;
            }
            if let Some(on) = c.color {
                d.dmColor = DEVMODE_COLOR(if on { 2 } else { 1 });
                fields |= DM_COLOR.0;
            }
            if let Some(on) = c.both_sides {
                // Bound at the long edge, whichever that is.
                d.dmDuplex = DEVMODE_DUPLEX(match (on, c.landscape) {
                    (false, _) => 1,
                    (true, false) => 2,
                    (true, true) => 3,
                });
                fields |= DM_DUPLEX.0;
            }
            d.dmFields.0 |= fields;
        }
        // The driver makes what it keeps itself fit.
        let mode = printers::devmode(&p, &name, Some(&mode))?;
        let mut s = Self {
            printer: name,
            mode,
            sheet: Sheet::a4(c.landscape),
        };
        s.sheet = s.measure()?;
        Ok(s)
    }

    fn devmode(&self) -> *const DEVMODEW {
        self.mode.as_ptr().cast()
    }

    fn measure(&self) -> crate::Result<Sheet> {
        // SAFETY: NUL-terminated names and a DEVMODEW the driver filled, which outlive the
        // call.
        let dc = Dc(unsafe {
            CreateICW(
                w!("WINSPOOL"),
                PCWSTR(self.printer.as_ptr()),
                None,
                Some(self.devmode()),
            )
        });
        if dc.0.is_invalid() {
            return Err(crate::Error::from_thread());
        }
        let x = 96.0 / dc.cap(LOGPIXELSX).max(1.0);
        let y = 96.0 / dc.cap(LOGPIXELSY).max(1.0);
        let (w, h) = (dc.cap(PHYSICALWIDTH) * x, dc.cap(PHYSICALHEIGHT) * y);
        let (left, top) = (dc.cap(PHYSICALOFFSETX) * x, dc.cap(PHYSICALOFFSETY) * y);
        let s = Sheet {
            w,
            h,
            left,
            top,
            right: (w - left - dc.cap(HORZRES) * x).max(0.0),
            bottom: (h - top - dc.cap(VERTRES) * y).max(0.0),
        };
        if s.w < 50.0 || s.h < 50.0 {
            return Err(crate::Error::new(E_FAIL, "the printer names no paper size"));
        }
        Ok(s)
    }

    /// Where Direct2D's print control sends its pages.
    pub fn target(&self, title: &str) -> crate::Result<IPrintDocumentPackageTarget> {
        let title = crate::wide(title);
        let name = PCWSTR(self.printer.as_ptr());
        // SAFETY: COM is initialized on this thread; names are NUL-terminated; the DEVMODEW
        // is as long as its two sizes say (the driver's own buffer), and both encodings have
        // them at the place the function looks (it takes the Unicode one, as documented);
        // the provider is closed once.
        unsafe {
            let d = &*self.devmode();
            let size = u32::from(d.dmSize) + u32::from(d.dmDriverExtra);
            let ticket = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            let provider = PTOpenProvider(name, 1)?;
            let made = PTConvertDevModeToPrintTicket(
                provider,
                size,
                self.devmode().cast(),
                kPTJobScope,
                &ticket,
            );
            let _ = PTCloseProvider(provider);
            made?;
            ticket.Seek(0, STREAM_SEEK_SET, None)?;
            let make: IPrintDocumentPackageTargetFactory = CoCreateInstance(
                &PrintDocumentPackageTargetFactory,
                None,
                CLSCTX_INPROC_SERVER,
            )?;
            make.CreateDocumentPackageTargetForPrintJob(name, PCWSTR(title.as_ptr()), None, &ticket)
        }
    }

    /// Prints pictures of the pages: `page` draws one, `w` by `h` pixels.
    pub fn pictures(
        &self,
        title: &str,
        pages: usize,
        mut page: impl FnMut(usize, u32, u32) -> crate::Result<Bgra>,
    ) -> crate::Result<()> {
        // Finer than one can see; a printer's own dots would be gigabytes.
        const DPI: f32 = 300.0;
        let (w, h) = (
            (self.sheet.w / 96.0 * DPI) as u32,
            (self.sheet.h / 96.0 * DPI) as u32,
        );
        let title = crate::wide(title);
        let info = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: PCWSTR(title.as_ptr()),
            ..Default::default()
        };
        // SAFETY: NUL-terminated names and structures that outlive the calls; the picture
        // has as many rows as its header says.
        unsafe {
            let dc = Dc(CreateDCW(
                w!("WINSPOOL"),
                PCWSTR(self.printer.as_ptr()),
                None,
                Some(self.devmode()),
            ));
            if dc.0.is_invalid() || StartDocW(dc.0, &info) <= 0 {
                return Err(crate::Error::from_thread());
            }
            let give_up = |e: crate::Error| {
                AbortDoc(dc.0);
                Err(e)
            };
            for i in 0..pages {
                let p = match page(i, w, h) {
                    Ok(p) => p,
                    Err(e) => return give_up(e),
                };
                let header = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: p.width as i32,
                        biHeight: -(p.height as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                if StartPage(dc.0) <= 0 {
                    return give_up(crate::Error::from_thread());
                }
                // The origin is where the printer can begin, not the paper's corner.
                StretchDIBits(
                    dc.0,
                    -(dc.cap(PHYSICALOFFSETX) as i32),
                    -(dc.cap(PHYSICALOFFSETY) as i32),
                    dc.cap(PHYSICALWIDTH) as i32,
                    dc.cap(PHYSICALHEIGHT) as i32,
                    0,
                    0,
                    p.width as i32,
                    p.height as i32,
                    Some(p.data.as_ptr().cast()),
                    &header,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
                if EndPage(dc.0) <= 0 {
                    return give_up(crate::Error::from_thread());
                }
            }
            if EndDoc(dc.0) <= 0 {
                return Err(crate::Error::from_thread());
            }
        }
        Ok(())
    }
}

/// Which pages "1-3, 5" means, of so many; all of them when nothing is said. `None`: it
/// means nothing.
pub fn pages(said: &str, of: usize) -> Option<Vec<usize>> {
    if said.trim().is_empty() {
        return Some((0..of).collect());
    }
    let mut v = Vec::new();
    for part in said.split([',', ';']).map(str::trim) {
        if part.is_empty() {
            continue;
        }
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => {
                let end = match b.trim() {
                    "" => of,
                    b => b.parse().ok()?,
                };
                (a.trim().parse().ok()?, end)
            }
            None => {
                let n = part.parse().ok()?;
                (n, n)
            }
        };
        if a == 0 || b < a {
            return None;
        }
        v.extend((a..=b.min(of)).map(|n| n - 1));
    }
    (!v.is_empty()).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_pages() {
        assert_eq!(pages("", 3), Some(vec![0, 1, 2]));
        assert_eq!(pages("1-2, 4", 5), Some(vec![0, 1, 3]));
        assert_eq!(pages("3-", 5), Some(vec![2, 3, 4]));
        assert_eq!(pages("2-99", 3), Some(vec![1, 2]));
        assert_eq!(pages("9", 3), None);
        assert_eq!(pages("0", 3), None);
        assert_eq!(pages("3-1", 3), None);
        assert_eq!(pages("x", 3), None);
        let a4 = Sheet::a4(true);
        assert!(a4.w > a4.h);
    }
}
