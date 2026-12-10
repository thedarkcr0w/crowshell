//! Printers of this user: listing them and choosing the default, what they are printing, how
//! they print, adding and removing one. A printer's own windows (its driver's properties and
//! preferences, the test page) open through the documented `printui.dll` entry point. All
//! but [`open`] may wait for the print service or a driver: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/enumprinters>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/setdefaultprinter>
//! - <https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/rundll32-printui>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/enumjobs>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/setjob>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/setprinter>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/findfirstprinterchangenotification>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/documentproperties>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-devicecapabilitiesw>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/addprinter>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/addprinterconnection2>
//! - <https://learn.microsoft.com/en-us/windows/win32/printdocs/installprinterdriverfrompackage>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/print/tcpmon-xcv-interface>

use std::sync::Arc;

use crate::signal::Signal;

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_PRINTER_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0,
    WIN32_ERROR,
};
use windows::Win32::Graphics::Gdi::{
    DEVMODE_COLOR, DEVMODE_DUPLEX, DEVMODEW, DM_COLOR, DM_DUPLEX, DM_FORMNAME, DM_ORIENTATION,
    DM_PAPERLENGTH, DM_PAPERSIZE, DM_PAPERWIDTH,
};
use windows::Win32::Graphics::Printing::{
    AddPrinterConnection2W, AddPrinterW, ClosePrinter, DRIVER_INFO_1W, DeletePrinter,
    DeletePrinterConnectionW, DocumentPropertiesW, EnumJobsW, EnumPortsW, EnumPrinterDriversW,
    EnumPrintersW, FindClosePrinterChangeNotification, FindFirstPrinterChangeNotification,
    FindNextPrinterChangeNotification, GetDefaultPrinterW, GetPrinterW,
    InstallPrinterDriverFromPackageW, JOB_CONTROL_DELETE, JOB_CONTROL_PAUSE, JOB_CONTROL_RESTART,
    JOB_CONTROL_RESUME, JOB_INFO_2W, OpenPrinterW, PORT_DATA_1, PORT_INFO_1W,
    PRINTER_ACCESS_ADMINISTER, PRINTER_ACCESS_RIGHTS, PRINTER_ACCESS_USE, PRINTER_ALL_ACCESS,
    PRINTER_CHANGE_JOB, PRINTER_CHANGE_PRINTER, PRINTER_CONNECTION_INFO_1W,
    PRINTER_CONNECTION_NO_UI, PRINTER_CONTROL_PAUSE, PRINTER_CONTROL_PURGE, PRINTER_CONTROL_RESUME,
    PRINTER_DEFAULTSW, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_HANDLE,
    PRINTER_INFO_2W, PRINTER_INFO_9W, PROTOCOL_RAWTCP_TYPE, SERVER_ACCESS_ADMINISTER,
    SetDefaultPrinterW, SetJobW, SetPrinterW, XcvDataW,
};
use windows::Win32::Storage::Xps::{
    DC_COLORDEVICE, DC_DUPLEX, DC_PAPERNAMES, DC_PAPERS, DeviceCapabilitiesW,
    PRINTER_DEVICE_CAPABILITIES,
};
use windows::Win32::System::Threading::WaitForMultipleObjects;
use windows::core::{PCWSTR, PWSTR, w};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Printer {
    pub name: String,
    pub driver: String,
    pub port: String,
    pub jobs: u32,
    /// What is wrong, when something is.
    pub trouble: Option<&'static str>,
    pub default: bool,
    pub paused: bool,
    /// One of another PC's that is shared: "\\server\printer".
    pub shared: bool,
    pub location: String,
    pub comment: String,
}

/// A window of the printer's driver's, or of Windows' printing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dialog {
    Properties,
    /// How it prints, for this user.
    Preferences,
    TestPage,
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
                paused: i.Status & 1 != 0,
                shared: i.Attributes & NETWORK != 0 && name.starts_with(r"\\"),
                location: text(i.pLocation),
                comment: text(i.pComment),
                name,
            }
        })
        .collect())
}

/// `PRINTER_ATTRIBUTE_NETWORK`
const NETWORK: u32 = 0x10;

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
        Dialog::Properties => "/p",
        Dialog::Preferences => "/e",
        Dialog::TestPage => "/k",
    };
    crate::shell::run(
        "rundll32.exe",
        &format!("printui.dll,PrintUIEntry {switch} /n \"{name}\""),
    )
}

/// Opens Windows' window for adding a printer, for a driver in the maker's files.
pub fn add() -> crate::Result<()> {
    crate::shell::run("rundll32.exe", "printui.dll,PrintUIEntry /il")
}

fn last() -> crate::Error {
    crate::Error::from_thread()
}

fn win32(code: WIN32_ERROR) -> crate::Error {
    code.to_hresult().into()
}

/// Windows wants an administrator for it.
pub fn denied(e: &crate::Error) -> bool {
    e.code() == ERROR_ACCESS_DENIED.to_hresult()
}

/// An open printer.
pub(crate) struct Open(PRINTER_HANDLE);

// SAFETY: a printer handle is the print service's, usable from any thread.
unsafe impl Send for Open {}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: ours, closed once.
        let _ = unsafe { ClosePrinter(self.0) };
    }
}

/// Opens a printer to print on it.
pub(crate) fn open_to_print(name: &str) -> crate::Result<Open> {
    open_for(name, PRINTER_ACCESS_USE)
}

fn open_for(name: &str, access: PRINTER_ACCESS_RIGHTS) -> crate::Result<Open> {
    let w = crate::wide(name);
    let d = PRINTER_DEFAULTSW {
        DesiredAccess: access,
        ..Default::default()
    };
    let mut h = PRINTER_HANDLE::default();
    // SAFETY: the name is NUL-terminated; everything outlives the call.
    unsafe { OpenPrinterW(PCWSTR(w.as_ptr()), &mut h, Some(&d))? };
    Ok(Open(h))
}

/// What one of the `Enum` functions finds: structures of `count` at the beginning of a buffer
/// that their strings are in too.
fn enumerate(
    mut f: impl FnMut(Option<&mut [u8]>, &mut u32, &mut u32) -> crate::Result<()>,
) -> crate::Result<(Vec<u64>, usize)> {
    let (mut need, mut count) = (0, 0);
    let first = f(None, &mut need, &mut count);
    // More may come while it is being read.
    for _ in 0..3 {
        if need == 0 {
            first?;
            return Ok((Vec::new(), 0));
        }
        let mut buf = vec![0u64; (need as usize).div_ceil(8) + 64];
        // SAFETY: the byte view covers exactly the buffer.
        let bytes = unsafe {
            core::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8)
        };
        if f(Some(bytes), &mut need, &mut count).is_ok() {
            return Ok((buf, count as usize));
        }
    }
    Err(last())
}

// --- What is being printed --------------------------------------------------------------------

/// A document in a printer's queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: u32,
    pub document: String,
    pub owner: String,
    /// 0: not known yet.
    pub pages: u32,
    pub printed: u32,
    /// In bytes.
    pub size: u32,
    /// Bits of winspool.h's `JOB_STATUS_*`.
    pub status: u32,
    /// What the driver says about it, where it does.
    pub says: String,
}

impl Job {
    pub fn paused(&self) -> bool {
        self.status & 1 != 0
    }

    /// How it is doing, and whether that is bad.
    pub fn state(&self) -> (String, bool) {
        if !self.says.is_empty() {
            return (self.says.clone(), false);
        }
        let found = [
            (0x2, "Something is wrong", true),
            (0x40, "Out of paper", true),
            (0x400, "The printer wants something", true),
            (0x200, "The printer can't take it", true),
            (0x20, "The printer is off", true),
            (0x4, "Being cancelled", false),
            (0x1, "Paused", false),
            (0x10, "Printing", false),
            (0x8, "Getting ready", false),
            (0x1000 | 0x80, "Printed", false),
        ]
        .into_iter()
        .find(|(bits, ..)| self.status & bits != 0);
        found.map_or(("Waiting".into(), false), |(_, t, bad)| (t.into(), bad))
    }
}

/// The documents a printer has, in order.
pub fn jobs(printer: &str) -> crate::Result<Vec<Job>> {
    let p = open_for(printer, PRINTER_ACCESS_USE)?;
    let (buf, n) = enumerate(|b, need, count| {
        // SAFETY: an open printer; the binding passes the buffer's length.
        unsafe { EnumJobsW(p.0, 0, 1000, 2, b, need, count) }
    })?;
    if n == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: on success the buffer, aligned for it, begins with `n` of these.
    let all = unsafe { core::slice::from_raw_parts(buf.as_ptr().cast::<JOB_INFO_2W>(), n) };
    Ok(all
        .iter()
        .map(|j| Job {
            id: j.JobId,
            document: text(j.pDocument),
            owner: text(j.pUserName),
            pages: j.TotalPages,
            printed: j.PagesPrinted,
            size: j.Size,
            status: j.Status,
            says: text(j.pStatus),
        })
        .collect())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobDo {
    Pause,
    Resume,
    Restart,
    Cancel,
}

/// Does something with a document in the queue.
pub fn job(printer: &str, id: u32, what: JobDo) -> crate::Result<()> {
    let p = open_for(printer, PRINTER_ACCESS_USE)?;
    let command = match what {
        JobDo::Pause => JOB_CONTROL_PAUSE,
        JobDo::Resume => JOB_CONTROL_RESUME,
        JobDo::Restart => JOB_CONTROL_RESTART,
        JobDo::Cancel => JOB_CONTROL_DELETE,
    };
    // SAFETY: an open printer; level 0 takes no structure.
    let done = unsafe { SetJobW(p.0, id, 0, None, command) };
    if done.as_bool() { Ok(()) } else { Err(last()) }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PrinterDo {
    Pause,
    Resume,
    /// Cancels all documents.
    Empty,
}

/// Does something with a printer; for most of them an administrator is needed ([`denied`]).
pub fn control(printer: &str, what: PrinterDo) -> crate::Result<()> {
    let p = open_for(printer, PRINTER_ACCESS_ADMINISTER)?;
    let command = match what {
        PrinterDo::Pause => PRINTER_CONTROL_PAUSE,
        PrinterDo::Resume => PRINTER_CONTROL_RESUME,
        PrinterDo::Empty => PRINTER_CONTROL_PURGE,
    };
    // SAFETY: an open printer; level 0 takes no structure.
    unsafe { SetPrinterW(p.0, 0, None, command) }
}

/// Watches a printer's queue until it is dropped.
pub struct Watch(Arc<Signal>);

impl Watch {
    /// `changed` is called on a thread of its own.
    pub fn start(printer: &str, changed: impl Fn() + Send + 'static) -> crate::Result<Self> {
        let p = open_for(printer, PRINTER_ACCESS_USE)?;
        let end = Arc::new(Signal::new()?);
        let ended = end.clone();
        std::thread::Builder::new()
            .name("print-queue".into())
            .spawn(move || watch(&p, &ended, changed))
            .map_err(|_| crate::Error::empty())?;
        Ok(Self(end))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.raise();
    }
}

fn watch(p: &Open, ended: &Signal, changed: impl Fn()) {
    let what = PRINTER_CHANGE_JOB | PRINTER_CHANGE_PRINTER;
    // SAFETY: an open printer, which outlives the notification.
    let h = unsafe { FindFirstPrinterChangeNotification(p.0, what, 0, None) };
    if h.is_invalid() || h.0.is_null() {
        return;
    }
    loop {
        // SAFETY: two live handles, waited for without a limit.
        let r = unsafe { WaitForMultipleObjects(&[h, ended.handle()], false, u32::MAX) };
        if r != WAIT_OBJECT_0 {
            break; // it ended, or the print service did
        }
        // SAFETY: the live notification; no details are asked for.
        if !unsafe { FindNextPrinterChangeNotification(h, None, None, None) }.as_bool() {
            break;
        }
        changed();
    }
    // SAFETY: ours, closed once.
    let _ = unsafe { FindClosePrinterChangeNotification(h) };
}

// --- How it prints ----------------------------------------------------------------------------

/// How a printer prints for this user, and what it could.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prints {
    /// Paper sizes it takes: their numbers and names.
    pub papers: Vec<(i16, String)>,
    pub paper: i16,
    pub landscape: bool,
    /// `None`: it has no color.
    pub color: Option<bool>,
    /// `None`: on one side only.
    pub both_sides: Option<bool>,
}

/// One thing of it to change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Paper(i16),
    Landscape(bool),
    Color(bool),
    BothSides(bool),
}

/// The user's settings of a printer (a `DEVMODEW` and what its driver keeps behind it).
pub(crate) fn devmode(p: &Open, name: &[u16], input: Option<&[u64]>) -> crate::Result<Vec<u64>> {
    let device = PCWSTR(name.as_ptr());
    // SAFETY: an open printer and its NUL-terminated name: asks for the size.
    let n = unsafe { DocumentPropertiesW(None, p.0, device, None, None, 0) };
    if n < size_of::<DEVMODEW>() as i32 {
        return Err(last());
    }
    let mut out = vec![0u64; (n as usize).div_ceil(8)];
    const OUT: u32 = 2; // DM_OUT_BUFFER
    const IN: u32 = 8; // DM_IN_BUFFER
    let mode = if input.is_some() { IN | OUT } else { OUT };
    // SAFETY: the buffer has the size asked for and is aligned; `input` came from here too.
    let r = unsafe {
        DocumentPropertiesW(
            None,
            p.0,
            device,
            Some(out.as_mut_ptr().cast()),
            input.map(|i| i.as_ptr().cast()),
            mode,
        )
    };
    if r < 0 { Err(last()) } else { Ok(out) }
}

fn capability(
    name: &[u16],
    port: &[u16],
    what: PRINTER_DEVICE_CAPABILITIES,
    out: Option<&mut [u16]>,
) -> i32 {
    let p = out.map(|b| PWSTR(b.as_mut_ptr()));
    // SAFETY: NUL-terminated names; the caller's buffer is as large as a call without one
    // said it has to be.
    unsafe { DeviceCapabilitiesW(PCWSTR(name.as_ptr()), PCWSTR(port.as_ptr()), what, p, None) }
}

/// How a printer prints, as its driver says.
pub fn prints(printer: &Printer) -> crate::Result<Prints> {
    let (name, port) = (crate::wide(&printer.name), crate::wide(&printer.port));
    let p = open_for(&printer.name, PRINTER_ACCESS_USE)?;
    let now = devmode(&p, &name, None)?;
    // SAFETY: the driver filled a whole DEVMODEW.
    let d = unsafe { &*now.as_ptr().cast::<DEVMODEW>() };
    // SAFETY: a printer's DEVMODEW has this part of the union.
    let page = unsafe { d.Anonymous1.Anonymous1 };
    let can = |what| capability(&name, &port, what, None);
    let n = can(DC_PAPERS).max(0) as usize;
    let mut papers = Vec::new();
    if n > 0 && can(DC_PAPERNAMES) as usize == n {
        const NAME: usize = 64;
        // More than was asked for, in case there is more the second time.
        let mut sizes = vec![0u16; n * 2 + 16];
        let mut names = vec![0u16; (n * 2 + 16) * NAME];
        capability(&name, &port, DC_PAPERS, Some(&mut sizes));
        capability(&name, &port, DC_PAPERNAMES, Some(&mut names));
        for (size, text) in sizes.iter().zip(names.chunks(NAME)).take(n) {
            let end = text.iter().position(|c| *c == 0).unwrap_or(NAME);
            let text = String::from_utf16_lossy(&text[..end]);
            if !text.trim().is_empty() {
                papers.push((*size as i16, text));
            }
        }
    }
    Ok(Prints {
        papers,
        paper: page.dmPaperSize,
        landscape: page.dmOrientation == 2,
        color: (can(DC_COLORDEVICE) == 1).then_some(d.dmColor.0 == 2),
        both_sides: (can(DC_DUPLEX) == 1).then_some(d.dmDuplex.0 > 1),
    })
}

/// Changes how a printer prints for this user.
pub fn set_prints(printer: &str, change: Change) -> crate::Result<()> {
    let name = crate::wide(printer);
    let p = open_for(printer, PRINTER_ACCESS_USE)?;
    let mut now = devmode(&p, &name, None)?;
    {
        // SAFETY: the driver filled a whole DEVMODEW in our buffer.
        let d = unsafe { &mut *now.as_mut_ptr().cast::<DEVMODEW>() };
        // SAFETY: a printer's DEVMODEW has this part of the union.
        let page = unsafe { &mut d.Anonymous1.Anonymous1 };
        let changed = match change {
            Change::Paper(n) => {
                page.dmPaperSize = n;
                // A size or a name of its own would win over the number.
                d.dmFields.0 &= !(DM_PAPERLENGTH.0 | DM_PAPERWIDTH.0 | DM_FORMNAME.0);
                DM_PAPERSIZE
            }
            Change::Landscape(on) => {
                page.dmOrientation = if on { 2 } else { 1 };
                DM_ORIENTATION
            }
            Change::Color(on) => {
                d.dmColor = DEVMODE_COLOR(if on { 2 } else { 1 });
                DM_COLOR
            }
            Change::BothSides(on) => {
                d.dmDuplex = DEVMODE_DUPLEX(if on { 2 } else { 1 });
                DM_DUPLEX
            }
        };
        d.dmFields.0 |= changed.0;
    }
    // The driver makes what it keeps itself fit.
    let mut new = devmode(&p, &name, Some(&now))?;
    let info = PRINTER_INFO_9W {
        pDevMode: new.as_mut_ptr().cast(),
    };
    // SAFETY: the structure of this level, which outlives the call.
    unsafe {
        SetPrinterW(
            p.0,
            9,
            Some((&info as *const PRINTER_INFO_9W).cast::<u8>()),
            0,
        )
    }
}

// --- Adding, renaming, removing ---------------------------------------------------------------

/// The drivers that are installed.
pub fn drivers() -> crate::Result<Vec<String>> {
    let (buf, n) = enumerate(|b, need, count| {
        // SAFETY: this PC, its own environment; the binding passes the buffer's length.
        unsafe { EnumPrinterDriversW(PCWSTR::null(), PCWSTR::null(), 1, b, need, count) }
    })?;
    if n == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: on success the buffer begins with `n` of these.
    let all = unsafe { core::slice::from_raw_parts(buf.as_ptr().cast::<DRIVER_INFO_1W>(), n) };
    let mut names: Vec<String> = all.iter().map(|d| text(d.pName)).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    Ok(names)
}

/// Drivers Windows brings along that many printers understand; they are installed when one
/// is chosen.
pub const CLASS_DRIVERS: [&str; 3] = [
    "Microsoft PCL6 Class Driver",
    "Microsoft PS Class Driver",
    "Generic / Text Only",
];

/// The ports a printer can be plugged into.
pub fn ports() -> crate::Result<Vec<String>> {
    let (buf, n) = enumerate(|b, need, count| {
        // SAFETY: this PC; the binding passes the buffer's length.
        let ok = unsafe { EnumPortsW(PCWSTR::null(), 1, b, need, count) };
        if ok.as_bool() { Ok(()) } else { Err(last()) }
    })?;
    if n == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: on success the buffer begins with `n` of these.
    let all = unsafe { core::slice::from_raw_parts(buf.as_ptr().cast::<PORT_INFO_1W>(), n) };
    Ok(all.iter().map(|p| text(p.pName)).collect())
}

/// Adds a network printer another PC shares ("\\server\printer"), for this user.
pub fn connect(path: &str) -> crate::Result<()> {
    let w = crate::wide(path);
    let info = PRINTER_CONNECTION_INFO_1W {
        dwFlags: PRINTER_CONNECTION_NO_UI,
        ..Default::default()
    };
    // SAFETY: NUL-terminated name, and the structure of this level; both outlive the call.
    let ok = unsafe {
        AddPrinterConnection2W(
            None,
            PCWSTR(w.as_ptr()),
            1,
            (&info as *const PRINTER_CONNECTION_INFO_1W).cast(),
        )
    };
    if ok.as_bool() { Ok(()) } else { Err(last()) }
}

fn fill<const N: usize>(to: &mut [u16; N], s: &str) {
    for (a, b) in to[..N - 1].iter_mut().zip(s.encode_utf16()) {
        *a = b;
    }
}

/// Makes a port for a printer at a network address, which is listened to on port 9100 as
/// almost all are; its name. Administrators only.
fn network_port(address: &str) -> crate::Result<String> {
    let name = format!("IP_{address}");
    let mut d = PORT_DATA_1 {
        dwVersion: 1,
        dwProtocol: PROTOCOL_RAWTCP_TYPE,
        cbSize: size_of::<PORT_DATA_1>() as u32,
        dwPortNumber: 9100,
        dwSNMPDevIndex: 1,
        ..Default::default()
    };
    fill(&mut d.sztPortName, &name);
    fill(&mut d.sztHostAddress, address);
    let monitor = open_for(",XcvMonitor Standard TCP/IP Port", SERVER_ACCESS_ADMINISTER)?;
    let (mut need, mut status) = (0u32, 0u32);
    // SAFETY: the structure as bytes, which live as long as it does.
    let input = unsafe {
        core::slice::from_raw_parts(
            (&d as *const PORT_DATA_1).cast::<u8>(),
            size_of::<PORT_DATA_1>(),
        )
    };
    // SAFETY: an open port monitor; everything outlives the call.
    let ok = unsafe {
        XcvDataW(
            HANDLE(monitor.0.Value),
            w!("AddPort"),
            Some(input),
            None,
            &mut need,
            Some(&mut status),
        )
    };
    match WIN32_ERROR(status) {
        _ if !ok.as_bool() => Err(last()),
        // Of an earlier printer at this address.
        WIN32_ERROR(0) | ERROR_ALREADY_EXISTS => Ok(name),
        e => Err(win32(e)),
    }
}

/// Where a printer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place<'a> {
    /// Its address or name on the network.
    Address(&'a str),
    /// One of [`ports`].
    Port(&'a str),
}

/// Adds a printer. Administrators only.
pub fn add_printer(place: Place<'_>, driver: &str, name: &str) -> crate::Result<()> {
    if CLASS_DRIVERS.contains(&driver) && !drivers()?.iter().any(|d| d == driver) {
        let d = crate::wide(driver);
        // SAFETY: NUL-terminated name; no .inf file: one of Windows' own.
        unsafe {
            InstallPrinterDriverFromPackageW(
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR(d.as_ptr()),
                PCWSTR::null(),
                0,
            )?;
        }
    }
    let port = match place {
        Place::Address(a) => network_port(a)?,
        Place::Port(p) => p.to_string(),
    };
    let [mut port, mut driver, mut name] = [port.as_str(), driver, name].map(crate::wide);
    let (mut raw, mut processor) = (crate::wide("RAW"), crate::wide("winprint"));
    let info = PRINTER_INFO_2W {
        pPrinterName: PWSTR(name.as_mut_ptr()),
        pPortName: PWSTR(port.as_mut_ptr()),
        pDriverName: PWSTR(driver.as_mut_ptr()),
        pPrintProcessor: PWSTR(processor.as_mut_ptr()),
        pDatatype: PWSTR(raw.as_mut_ptr()),
        ..Default::default()
    };
    // SAFETY: the structure of this level and its NUL-terminated strings outlive the call;
    // the printer it opens is closed.
    unsafe {
        let h = AddPrinterW(
            PCWSTR::null(),
            2,
            (&info as *const PRINTER_INFO_2W).cast::<u8>(),
        )?;
        drop(Open(PRINTER_HANDLE { Value: h.0 }));
    }
    Ok(())
}

/// There is a printer of that name.
pub fn name_taken(e: &crate::Error) -> bool {
    e.code() == ERROR_PRINTER_ALREADY_EXISTS.to_hresult()
}

/// Gives a printer another name. Administrators only.
pub fn rename(printer: &str, to: &str) -> crate::Result<()> {
    let p = open_for(printer, PRINTER_ALL_ACCESS)?;
    let (buf, _) = enumerate(|b, need, count| {
        *count = 1;
        // SAFETY: an open printer; the binding passes the buffer's length.
        unsafe { GetPrinterW(p.0, 2, b, need) }
    })?;
    let mut to = crate::wide(to);
    // SAFETY: on success the buffer begins with one of these.
    let mut info = unsafe { *buf.as_ptr().cast::<PRINTER_INFO_2W>() };
    info.pPrinterName = PWSTR(to.as_mut_ptr());
    // Who may use it stays as it is.
    info.pSecurityDescriptor = Default::default();
    // SAFETY: the structure of this level; its strings are in `buf` and `to`.
    unsafe {
        SetPrinterW(
            p.0,
            2,
            Some((&info as *const PRINTER_INFO_2W).cast::<u8>()),
            0,
        )
    }
}

/// Removes a printer; one of this PC's needs an administrator.
pub fn remove(printer: &str, shared: bool) -> crate::Result<()> {
    if shared {
        let w = crate::wide(printer);
        // SAFETY: NUL-terminated name.
        let ok = unsafe { DeletePrinterConnectionW(PCWSTR(w.as_ptr())) };
        return if ok.as_bool() { Ok(()) } else { Err(last()) };
    }
    let p = open_for(printer, PRINTER_ALL_ACCESS)?;
    // SAFETY: an open printer, opened with the right to delete it.
    unsafe { DeletePrinter(p.0) }
}

/// Windows makes the printer used last the default one, by itself.
/// <https://learn.microsoft.com/en-us/troubleshoot/windows-client/printing/cannot-set-default-printer>
pub fn windows_chooses() -> bool {
    let key = crate::registry::Key::new(crate::registry::Root::CurrentUser, CHOOSES);
    let v = crate::registry::value(&key, "LegacyDefaultPrinterMode");
    v.ok().flatten().and_then(|v| v.number()) != Some(1)
}

const CHOOSES: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Windows";

pub fn let_windows_choose(on: bool) -> crate::Result<()> {
    crate::userreg::set_dword(CHOOSES, "LegacyDefaultPrinterMode", u32::from(!on))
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
    fn says_how_a_document_is_doing() {
        let mut j = Job {
            id: 1,
            document: "A".into(),
            owner: String::new(),
            pages: 0,
            printed: 0,
            size: 0,
            status: 0,
            says: String::new(),
        };
        assert_eq!(j.state(), ("Waiting".into(), false));
        j.status = 0x10 | 0x40;
        assert_eq!(j.state(), ("Out of paper".into(), true));
        j.status = 1;
        assert!(j.paused());
        j.says = "Warming up".into();
        assert_eq!(j.state().0, "Warming up");
    }

    #[test]
    fn names_fit_their_room() {
        let mut room = [9u16; 4];
        room[3] = 0;
        fill(&mut room, "abcdef");
        assert_eq!(room, [97, 98, 99, 0]);
        assert_eq!(size_of::<PORT_DATA_1>() % 4, 0);
    }

    #[test]
    #[ignore = "reads this machine's printers"]
    fn lists_printers() {
        println!("{:?}", list());
    }
}
