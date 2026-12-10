//! Printers of this user: listing them and choosing the default. Windows' own dialogs do the
//! rest (queue, properties, test page), through the documented `printui.dll` entry point.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/enumprinters>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/setdefaultprinter>
//! - <https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/rundll32-printui>

use windows::Win32::Graphics::Printing::{
    EnumPrintersW, GetDefaultPrinterW, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL,
    PRINTER_INFO_2W, SetDefaultPrinterW,
};
use windows::core::{PCWSTR, PWSTR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Printer {
    pub name: String,
    pub driver: String,
    pub port: String,
    pub jobs: u32,
    /// What is wrong, when something is.
    pub trouble: Option<&'static str>,
    pub default: bool,
}

/// One of Windows' own printer windows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dialog {
    Queue,
    Properties,
    TestPage,
    /// Asks Windows to remove it.
    Remove,
}

/// The printers. Fails while Windows' print service is off.
pub fn list() -> crate::Result<Vec<Printer>> {
    let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
    let (mut need, mut count) = (0, 0);
    // SAFETY: the first call only asks for the size.
    let first = unsafe { EnumPrintersW(flags, PCWSTR::null(), 2, None, &mut need, &mut count) };
    if need == 0 {
        first?;
        return Ok(Vec::new());
    }
    // Aligned for the pointers in PRINTER_INFO_2W.
    let mut buf = vec![0u64; (need as usize).div_ceil(8)];
    // SAFETY: the byte view covers exactly the buffer.
    let bytes =
        unsafe { core::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8) };
    // SAFETY: the buffer outlives the call and is at least as large as asked for.
    unsafe { EnumPrintersW(flags, PCWSTR::null(), 2, Some(bytes), &mut need, &mut count)? };
    let default = default();
    // SAFETY: on success the buffer starts with `count` PRINTER_INFO_2W, whose strings are in
    // the same buffer.
    let infos = unsafe {
        core::slice::from_raw_parts(buf.as_ptr().cast::<PRINTER_INFO_2W>(), count as usize)
    };
    Ok(infos
        .iter()
        .map(|i| {
            let name = text(i.pPrinterName);
            Printer {
                default: Some(&name) == default.as_ref(),
                driver: text(i.pDriverName),
                port: text(i.pPortName),
                jobs: i.cJobs,
                trouble: trouble(i.Status, i.Attributes),
                name,
            }
        })
        .collect())
}

fn text(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated string in the buffer EnumPrinters filled.
    unsafe { p.to_string() }.unwrap_or_default()
}

/// The status bits that matter (winspool.h `PRINTER_STATUS_*`, `PRINTER_ATTRIBUTE_*`).
fn trouble(status: u32, attributes: u32) -> Option<&'static str> {
    const WORK_OFFLINE: u32 = 0x400;
    [
        (0x10, "Out of paper"),
        (0x8, "Paper jam"),
        (0x40_0000, "Door open"),
        (0x4_0000, "Out of toner or ink"),
        (0x2, "Error"),
        (0x80, "Offline"),
        (0x1, "Paused"),
    ]
    .into_iter()
    .find(|(bit, _)| status & bit != 0)
    .map(|(_, t)| t)
    .or((attributes & WORK_OFFLINE != 0).then_some("Offline"))
}

fn default() -> Option<String> {
    let mut n = 0u32;
    // SAFETY: the first call only asks for the length, in characters.
    let _ = unsafe { GetDefaultPrinterW(None, &mut n) };
    let mut buf = vec![0u16; n as usize];
    if buf.is_empty() {
        return None;
    }
    // SAFETY: the buffer holds `n` characters.
    unsafe { GetDefaultPrinterW(Some(PWSTR(buf.as_mut_ptr())), &mut n) }
        .as_bool()
        .then(|| {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        })
}

/// Makes a printer this user's default.
pub fn set_default(name: &str) -> crate::Result<()> {
    let w = crate::wide(name);
    // SAFETY: NUL-terminated name that outlives the call.
    unsafe { SetDefaultPrinterW(PCWSTR(w.as_ptr())) }.ok()
}

/// Opens one of Windows' windows for a printer.
pub fn open(name: &str, d: Dialog) -> crate::Result<()> {
    let switch = match d {
        Dialog::Queue => "/o",
        Dialog::Properties => "/p",
        Dialog::TestPage => "/k",
        Dialog::Remove => "/dl",
    };
    crate::shell::run(
        "rundll32.exe",
        &format!("printui.dll,PrintUIEntry {switch} /n \"{name}\""),
    )
}

/// Opens Windows' window for adding a printer.
pub fn add() -> crate::Result<()> {
    crate::shell::run("rundll32.exe", "printui.dll,PrintUIEntry /il")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_wrong() {
        assert_eq!(trouble(0, 0), None);
        assert_eq!(trouble(0x10 | 0x80, 0), Some("Out of paper"));
        assert_eq!(trouble(0, 0x400), Some("Offline"));
    }

    #[test]
    #[ignore = "reads this machine's printers"]
    fn lists_printers() {
        println!("{:?}", list());
    }
}
