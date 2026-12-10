//! CrowShell's Terminal as the "default terminal": console programs that other programs start
//! open in it.
//!
//! How Windows does that (the design and the interfaces are published, MIT, by
//! <https://github.com/microsoft/terminal>: `doc/specs/#492 - Default Terminal/spec.md`,
//! `src/host/proxy/ITerminalHandoff.idl`, `src/host/srvinit.cpp`):
//!
//! 1. A console program without a console makes Windows start its console host, `conhost.exe`.
//!    That one looks at `HKCU\Console\%%Startup`, where Windows' Settings keep the user's
//!    choice: `DelegationConsole`, a COM class to hand the program over to.
//! 2. That class is the newer console host that comes with Windows Terminal (`OpenConsole.exe`,
//!    part of Windows 11). There is no other, so Windows Terminal has to be installed, but it
//!    does not run. `OpenConsole` becomes the program's console and looks at
//!    `DelegationTerminal`, the COM class of the terminal.
//! 3. The terminal is a COM server ([`serve`]) with one method, `EstablishPtyHandoff`: it gets
//!    the program, and makes the pipes it is written and read through.
//!
//! Neither needs a package: a class in `HKCU\Software\Classes` is enough. What carries the
//! call from one process to the other (the proxy of the interface) comes with Windows
//! Terminal, registered for all programs. When anything of this fails, Windows opens the
//! program in its own console window as ever.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/com/localserver32>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-coregisterclassobject>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-cogetpsclsid>

use core::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, DUPLICATE_SAME_ACCESS, DuplicateHandle, E_POINTER, HANDLE,
};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CoCreateInstance, CoGetPSClsid, CoRegisterClassObject,
    CoRevokeClassObject, IClassFactory, IClassFactory_Impl, REGCLS_MULTIPLEUSE, REGCLS_SINGLEUSE,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessId, PROCESS_NAME_WIN32, QueryFullProcessImageNameW,
};
use windows::core::PWSTR;
use windows_core::{BOOL, GUID, HRESULT, IUnknown, Interface, Ref, implement, interface};

use crate::pty::{Handed, Handle, Start};
use crate::registry::{self, Key, Kind, Root, Value};

/// Terminal's own class.
pub const TERMINAL: GUID = GUID::from_u128(0x1f4568cc_e390_41ac_a4bd_1980a3e2d1ab);

/// The console hosts that hand programs over: of Windows Terminal, its Preview, and Canary.
const HOSTS: [&str; 3] = [
    "{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}",
    "{06EC847C-C0A5-46B8-92CB-7C92F6E35CD5}",
    "{A854D02A-F2FE-44A5-BB24-D03F4CF830D4}",
];

/// `STARTUPINFO`, as far as it is told.
#[repr(C)]
pub struct StartupInfo {
    title: *const u16,
    icon: *const u16,
    icon_index: i32,
    /// Place, size, colors and flags.
    rest: [u32; 8],
    show: u16,
}

// The interface has as many arguments as it has.
#[allow(clippy::too_many_arguments)]
mod interfaces {
    use super::*;

    #[interface("6F23DA90-15C5-4203-9DB0-64E73F1B1B00")]
    pub unsafe trait ITerminalHandoff3: IUnknown {
        /// `EstablishPtyHandoff`.
        pub unsafe fn establish_pty_handoff(
            &self,
            input: *mut HANDLE,
            output: *mut HANDLE,
            signal: HANDLE,
            reference: HANDLE,
            server: HANDLE,
            client: HANDLE,
            start: *const StartupInfo,
        ) -> HRESULT;
    }
}

use interfaces::{ITerminalHandoff3, ITerminalHandoff3_Impl};

type Receive = dyn Fn(Handed) + Send + Sync;

// Not agile: in-process callers, too, are to go through the proxy, as the real ones do.
#[implement(ITerminalHandoff3, Agile = false)]
struct Terminal {
    receive: Arc<Receive>,
}

/// A handle of our own for the one that is the caller's.
fn copy(h: HANDLE) -> crate::Result<Handle> {
    let mut new = HANDLE::default();
    // SAFETY: the handle is the caller's for the length of the call; the out-pointer outlives
    // ours.
    unsafe {
        let me = GetCurrentProcess();
        DuplicateHandle(me, h, me, &mut new, 0, false, DUPLICATE_SAME_ACCESS)?;
    }
    Ok(Handle(new))
}

/// A BSTR that stays the caller's.
///
/// # Safety
/// `s` is null or a valid BSTR.
unsafe fn text(s: *const u16) -> String {
    if s.is_null() {
        return String::new();
    }
    // SAFETY: the length in bytes of a BSTR is in the four bytes before it, as documented, and
    // the caller vouches for it.
    unsafe {
        let bytes = *(s.cast::<u8>().sub(4).cast::<u32>());
        let units = core::slice::from_raw_parts(s, (bytes / 2) as usize);
        String::from_utf16_lossy(units)
    }
}

/// The file of a program.
fn program(h: HANDLE) -> String {
    let mut buf = vec![0u16; 1024];
    let mut n = buf.len() as u32;
    // SAFETY: the handle is live; the buffer and its length outlive the call.
    let r = unsafe {
        QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n)
    };
    match r {
        Ok(()) => String::from_utf16_lossy(&buf[..n as usize]),
        Err(_) => String::new(),
    }
}

impl Terminal_Impl {
    /// # Safety
    /// As COM promises for the call: `input` and `output` can be written, the handles are
    /// live, and `start` is null or points to what it says.
    unsafe fn take(
        &self,
        input: *mut HANDLE,
        output: *mut HANDLE,
        signal: HANDLE,
        reference: HANDLE,
        client: HANDLE,
        start: *const StartupInfo,
    ) -> crate::Result<()> {
        if input.is_null() || output.is_null() {
            return Err(E_POINTER.into());
        }
        let mut s = Start {
            program: program(client),
            // SAFETY: a live process handle.
            pid: unsafe { GetProcessId(client) },
            ..Default::default()
        };
        // SAFETY: the caller vouches for `start`.
        if let Some(i) = unsafe { start.as_ref() } {
            const SW_SHOWMAXIMIZED: u16 = 3;
            // SAFETY: both are BSTRs or null, as the interface says.
            (s.title, s.icon) = unsafe { (text(i.title), text(i.icon)) };
            s.maximized = i.show == SW_SHOWMAXIMIZED;
        }
        let (theirs_in, ours_in) = crate::pty::pipe()?;
        let (ours_out, theirs_out) = crate::pty::pipe()?;
        let handed = Handed {
            input: ours_in,
            output: ours_out,
            signal: copy(signal)?,
            reference: copy(reference)?,
            client: copy(client)?,
            start: s,
        };
        // SAFETY: the caller vouches for both; the handles become the caller's.
        unsafe {
            *input = theirs_in.into_raw();
            *output = theirs_out.into_raw();
        }
        (self.receive)(handed);
        Ok(())
    }
}

impl ITerminalHandoff3_Impl for Terminal_Impl {
    unsafe fn establish_pty_handoff(
        &self,
        input: *mut HANDLE,
        output: *mut HANDLE,
        signal: HANDLE,
        reference: HANDLE,
        _server: HANDLE,
        client: HANDLE,
        start: *const StartupInfo,
    ) -> HRESULT {
        // SAFETY: COM's promises for this call.
        let r = unsafe { self.take(input, output, signal, reference, client, start) };
        r.map_or_else(|e| e.code(), |()| HRESULT(0))
    }
}

#[implement(IClassFactory)]
struct Factory {
    receive: Arc<Receive>,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        object: *mut *mut c_void,
    ) -> windows_core::Result<()> {
        if iid.is_null() || object.is_null() {
            return Err(E_POINTER.into());
        }
        if outer.as_ref().is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let t: ITerminalHandoff3 = Terminal {
            receive: self.receive.clone(),
        }
        .into();
        // SAFETY: COM's pointers are valid for this call.
        unsafe { t.query(iid, object) }.ok()
    }

    fn LockServer(&self, _lock: BOOL) -> windows_core::Result<()> {
        Ok(())
    }
}

/// Takes programs until it is dropped.
pub struct Server {
    _stop: Sender<()>,
}

/// Takes the programs that are handed over to Terminal: `receive` gets them, on threads of
/// COM's. With `once` only the first one; Windows starts another Terminal for the next.
pub fn serve(
    once: bool,
    receive: impl Fn(Handed) + Send + Sync + 'static,
) -> crate::Result<Server> {
    let (stop, stopped) = channel::<()>();
    let (tell, told) = channel();
    let receive: Arc<Receive> = Arc::new(receive);
    let _ = std::thread::Builder::new()
        .name("handoff".into())
        .spawn(move || {
            let _com = crate::com::init_mta();
            let factory: IClassFactory = Factory { receive }.into();
            let how = if once {
                REGCLS_SINGLEUSE
            } else {
                REGCLS_MULTIPLEUSE
            };
            // SAFETY: a live class object; what is registered is revoked below.
            let r = unsafe { CoRegisterClassObject(&TERMINAL, &factory, CLSCTX_LOCAL_SERVER, how) };
            let cookie = r.as_ref().ok().copied();
            let _ = tell.send(r.map(drop));
            // Until the server is dropped.
            let _ = stopped.recv();
            if let Some(c) = cookie {
                // SAFETY: registered above.
                let _ = unsafe { CoRevokeClassObject(c) };
            }
        });
    told.recv().unwrap_or_else(|_| Err(crate::Error::empty()))?;
    Ok(Server { _stop: stop })
}

/// Posts a message to a window, from any thread.
pub struct Teller(isize, u32);

impl Teller {
    pub fn new(win: crate::Win, msg: u32) -> Self {
        Self(win.hwnd().raw().0 as isize, msg)
    }

    pub fn post(&self) {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
        let h = HWND(self.0 as *mut c_void);
        // SAFETY: a plain posted message; a destroyed window makes it fail harmlessly.
        let _ = unsafe { PostMessageW(Some(h), self.1, WPARAM(0), LPARAM(0)) };
    }
}

// --- The user's choice -------------------------------------------------------------------------

const STARTUP: &str = r"Console\%%Startup";
const CONSOLE: &str = "DelegationConsole";
const CHOICE: &str = "DelegationTerminal";

fn braced(g: &GUID) -> String {
    format!("{{{g:?}}}").to_uppercase()
}

fn startup() -> Key {
    Key::new(Root::CurrentUser, STARTUP)
}

fn class() -> Key {
    let path = format!(r"Software\Classes\CLSID\{}", braced(&TERMINAL));
    Key::new(Root::CurrentUser, &path)
}

fn read(key: &Key, name: &str) -> Option<String> {
    let v = registry::value(key, name).ok().flatten()?;
    Some(v.text())
}

fn write(key: &Key, name: &str, text: &str) -> crate::Result<()> {
    let v = Value::parse(name, Kind::Text, text).map_err(|_| crate::Error::empty())?;
    registry::set(key, &v)
}

/// Makes a key and those it is in, as far as they are missing.
fn make(key: &Key) -> crate::Result<()> {
    if registry::keys(key).is_ok() {
        return Ok(());
    }
    if let Some(parent) = key.parent() {
        make(&parent)?;
    }
    registry::create_key(key)
}

/// Where what was chosen before is kept.
fn saved() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join("console-before"))
}

fn terminal() -> Option<PathBuf> {
    crate::filesapp::companion("crowshell-terminal.exe")
}

/// The console host that can hand programs over; `None`: Windows Terminal isn't installed.
fn host() -> Option<&'static str> {
    // The proxy of the interface comes with the host.
    let iid = ITerminalHandoff3::IID;
    // SAFETY: plain values.
    unsafe { CoGetPSClsid(&iid) }.ok()?;
    let there = |id: &&str| {
        let key = Key::new(Root::ClassesRoot, &format!(r"PackagedCom\ClassIndex\{id}"));
        registry::keys(&key).is_ok()
    };
    HOSTS.into_iter().find(there).or(Some(HOSTS[0]))
}

/// What Windows opens console programs in now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chosen {
    /// What it likes: Windows Terminal where it is installed.
    Windows,
    /// Its own console window.
    Console,
    /// CrowShell's Terminal.
    Ours,
    Other,
}

/// What a value of [`CHOICE`] means.
fn meaning(value: Option<&str>) -> Chosen {
    match value.map(str::to_uppercase).as_deref() {
        None | Some("" | "{00000000-0000-0000-0000-000000000000}") => Chosen::Windows,
        Some("{B23D10C0-E52E-411E-9D5B-C09FDF709C7D}") => Chosen::Console,
        Some(v) if v == braced(&TERMINAL) => Chosen::Ours,
        Some("{E12CFF52-A866-4C77-9A90-F570A7AA2C6B}") => Chosen::Windows,
        Some(_) => Chosen::Other,
    }
}

pub fn chosen() -> Chosen {
    meaning(read(&startup(), CHOICE).as_deref())
}

/// Console programs open in CrowShell's Terminal, the one that is installed here.
pub fn is_on() -> bool {
    let Some(exe) = terminal() else { return false };
    let server = read(&class().child("LocalServer32"), "");
    chosen() == Chosen::Ours
        && server.is_some_and(|s| {
            s.trim_matches('"')
                .eq_ignore_ascii_case(&exe.to_string_lossy())
        })
}

// --- Only what CrowShell itself starts --------------------------------------------------------

/// There while Windows can't hand programs over, and the user still wants those that
/// CrowShell starts (Files, the launcher, the Run window) in Terminal.
fn marker() -> Option<PathBuf> {
    saved().map(|s| s.with_file_name("console-own"))
}

/// Console programs that CrowShell starts open in Terminal, others where they did.
pub fn is_partly_on() -> bool {
    marker().is_some_and(|m| m.exists())
}

/// A program for consoles, by its file.
/// <https://learn.microsoft.com/en-us/windows/win32/debug/pe-format>
fn for_consoles(file: &str) -> bool {
    use std::io::Read;
    let mut head = Vec::new();
    let read = std::fs::File::open(file).and_then(|f| f.take(1024).read_to_end(&mut head));
    if read.is_err() {
        return false;
    }
    let at = |i: usize| Some(u16::from_le_bytes([*head.get(i)?, *head.get(i + 1)?]));
    let console = || {
        let pe = at(0x3C)? as usize;
        // After "PE", the file's header and 68 bytes of the next one.
        Some(head.get(pe..pe + 2)? == b"PE" && at(pe + 4 + 20 + 68)? == 3)
    };
    head.starts_with(b"MZ") && console().unwrap_or(false)
}

/// What Terminal is told, to run `program` with `args` in it; `None`: it is no console
/// program. (Pure but for `is_console`; unit tested.)
fn told(program: &str, args: &str, is_console: &dyn Fn(&str) -> bool) -> Option<String> {
    let program = program.trim().trim_matches('"');
    let lower = program.to_ascii_lowercase();
    let whole = std::path::Path::new(program).is_absolute();
    let name = lower.rsplit(['\\', '/']).next().unwrap_or("");
    let shell = matches!(
        name.trim_end_matches(".exe"),
        "cmd" | "powershell" | "pwsh" | "wsl"
    );
    let script = whole && (lower.ends_with(".bat") || lower.ends_with(".cmd"));
    if !shell && !script && !(whole && lower.ends_with(".exe") && is_console(program)) {
        return None;
    }
    let folder = program
        .rfind('\\')
        .filter(|_| script)
        .map(|i| &program[..i]);
    let cwd = folder
        .map(|f| format!("--cwd \"{f}\\\\\" "))
        .unwrap_or_default();
    let line = format!("{cwd}--run \"{program}\" {args}");
    Some(line.trim_end().to_string())
}

/// Terminal and its command line for a console program CrowShell is about to start, while the
/// user wants that.
pub(crate) fn instead(program: &str, args: &str) -> Option<(String, String)> {
    if !is_partly_on() {
        return None;
    }
    let line = told(program, args, &for_consoles)?;
    Some((terminal()?.to_string_lossy().into_owned(), line))
}

/// What was there before, as [`turn_off`] takes it: a line for each value.
fn before_text(console: Option<&str>, terminal: Option<&str>) -> String {
    let line = |name: &str, v: Option<&str>| match v {
        Some(v) => format!("{name}\t{v}\n"),
        None => format!("{name}\n"),
    };
    line(CONSOLE, console) + &line(CHOICE, terminal)
}

fn put_back(before: &str) -> crate::Result<()> {
    let key = startup();
    for line in before.lines() {
        match line.split_once('\t') {
            Some((name @ (CONSOLE | CHOICE), v)) => write(&key, name, v)?,
            None if [CONSOLE, CHOICE].contains(&line) && read(&key, line).is_some() => {
                registry::delete_value(&key, line)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Opens console programs in CrowShell's Terminal from now on. Windows' setting is only
/// changed after Windows was seen to start Terminal for one; when it can't, at least those that
/// CrowShell starts open there, and the error says why. Waits for Windows: worker threads
/// only, in a multithreaded apartment.
pub fn turn_on() -> Result<(), String> {
    let r = hand_over();
    if r.is_err() {
        take_back();
        if terminal().is_some()
            && let Some(m) = marker()
        {
            let _ = std::fs::write(m, "");
        }
    }
    r
}

fn hand_over() -> Result<(), String> {
    let said = |e: crate::Error| e.message();
    let exe = terminal().ok_or("crowshell-terminal.exe isn't here")?;
    let host = host().ok_or(
        "Windows Terminal has to be installed (it doesn't run): the part of Windows that \
         hands programs over comes with it",
    )?;
    let server = class().child("LocalServer32");
    make(&server).map_err(said)?;
    write(&class(), "", "CrowShell Terminal").map_err(said)?;
    // Windows adds "-Embedding".
    write(&server, "", &format!("\"{}\"", exe.display())).map_err(said)?;
    // SAFETY: COM is initialized on this thread; Terminal is started, and goes again.
    let test: crate::Result<ITerminalHandoff3> =
        unsafe { CoCreateInstance(&TERMINAL, None, CLSCTX_LOCAL_SERVER) };
    test.map_err(|e| format!("Windows can't start Terminal: {}", e.message()))?;
    let file = saved().ok_or("LOCALAPPDATA isn't set")?;
    let key = startup();
    if chosen() != Chosen::Ours {
        let (c, t) = (read(&key, CONSOLE), read(&key, CHOICE));
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // What can't be taken back is not done.
        std::fs::write(&file, before_text(c.as_deref(), t.as_deref()))
            .map_err(|e| e.to_string())?;
    }
    make(&key).map_err(said)?;
    write(&key, CONSOLE, host).map_err(said)?;
    write(&key, CHOICE, &braced(&TERMINAL)).map_err(said)
}

/// All that can be taken back, whatever fails.
fn take_back() {
    let _ = turn_off();
}

/// Puts back what was there before [`turn_on`], unless the user chose something else since.
pub fn turn_off() -> crate::Result<()> {
    if let Some(m) = marker() {
        let _ = std::fs::remove_file(m);
    }
    let file = saved();
    if chosen() == Chosen::Ours {
        let before = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        put_back(&before.unwrap_or_else(|| before_text(None, None)))?;
    }
    if let Some(f) = file {
        let _ = std::fs::remove_file(f);
    }
    let class = class();
    if registry::keys(&class).is_ok() {
        registry::delete_key(&class)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pty::Pty;
    use std::io::{Read, Write};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::sync::Mutex;
    use std::time::Duration;

    #[test]
    fn choices_are_understood() {
        assert_eq!(meaning(None), Chosen::Windows);
        let own = "{1F4568CC-E390-41AC-A4BD-1980A3E2D1AB}";
        assert_eq!(braced(&TERMINAL), own);
        assert_eq!(meaning(Some(&own.to_lowercase())), Chosen::Ours);
        assert_eq!(
            meaning(Some("{b23d10c0-e52e-411e-9d5b-c09fdf709c7d}")),
            Chosen::Console
        );
        assert_eq!(meaning(Some("{1234}")), Chosen::Other);
        assert_eq!(
            before_text(None, Some("{1}")),
            "DelegationConsole\nDelegationTerminal\t{1}\n"
        );
        assert_eq!(
            ITerminalHandoff3::IID,
            GUID::from_u128(0x6f23da90_15c5_4203_9db0_64e73f1b1b00)
        );
    }

    #[test]
    fn what_is_run_in_terminal() {
        let console = |f: &str| f == r"C:\t\tool.exe";
        let t = |p: &str, a: &str| told(p, a, &console);
        assert_eq!(t("cmd", "/k dir").as_deref(), Some("--run \"cmd\" /k dir"));
        assert_eq!(
            t(r"C:\a b\x.bat", "").as_deref(),
            Some("--cwd \"C:\\a b\\\\\" --run \"C:\\a b\\x.bat\"")
        );
        assert_eq!(
            t(r"C:\t\tool.exe", "-x").as_deref(),
            Some("--run \"C:\\t\\tool.exe\" -x")
        );
        assert_eq!(t(r"C:\t\window.exe", ""), None);
        assert_eq!(t("notepad", ""), None);
        assert_eq!(t("x.bat", ""), None);
        assert!(for_consoles(r"C:\Windows\System32\cmd.exe"));
        assert!(!for_consoles(r"C:\Windows\notepad.exe"));
        assert!(!for_consoles(r"C:\Windows\win.ini"));
    }

    /// A BSTR of ours: its length, its text, a zero.
    fn bstr(s: &str) -> Vec<u16> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let n = units.len() as u32 * 2;
        let mut v = vec![n as u16, (n >> 16) as u16];
        v.extend(units);
        v.push(0);
        v
    }

    fn file(h: HANDLE) -> std::fs::File {
        // SAFETY: the handle was given to us, and nobody else closes it.
        unsafe { std::fs::File::from_raw_handle(h.0) }
    }

    /// What a console host does: hands over this very process, and talks to the terminal.
    fn hand_over(t: &ITerminalHandoff3) -> (std::fs::File, std::fs::File, std::fs::File) {
        let (signal_ours, signal_theirs) = crate::pty::pipe().unwrap();
        let exe = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let reference = HANDLE(exe.as_raw_handle());
        let title = bstr("My title");
        let start = StartupInfo {
            title: title[2..].as_ptr(),
            icon: core::ptr::null(),
            icon_index: 0,
            rest: [0; 8],
            show: 3,
        };
        let (mut i, mut o) = (HANDLE::default(), HANDLE::default());
        // SAFETY: as the interface wants it; everything outlives the call.
        unsafe {
            let me = GetCurrentProcess();
            let r = t.establish_pty_handoff(
                &mut i,
                &mut o,
                signal_theirs.0,
                reference,
                me,
                copy(me).unwrap().0,
                &start,
            );
            r.ok().unwrap();
        }
        drop(signal_theirs);
        (file(i), file(o), file(signal_ours.into_raw()))
    }

    /// The terminal's end, and what it gets.
    fn object() -> (ITerminalHandoff3, Arc<Mutex<Vec<Handed>>>) {
        let got: Arc<Mutex<Vec<Handed>>> = Arc::default();
        let to = got.clone();
        let t = Terminal {
            receive: Arc::new(move |h| to.lock().unwrap().push(h)),
        };
        (t.into(), got)
    }

    fn check(t: &ITerminalHandoff3, got: &Mutex<Vec<Handed>>) {
        let (mut input, mut output, mut signal) = hand_over(t);
        let handed = got.lock().unwrap().pop().unwrap();
        assert_eq!(handed.start.title, "My title");
        assert!(handed.start.maximized);
        assert_eq!(handed.start.pid, std::process::id());
        let exe = std::env::current_exe().unwrap();
        assert!(
            handed
                .start
                .program
                .eq_ignore_ascii_case(&exe.to_string_lossy())
        );
        let (tell, told) = channel();
        let pty = Pty::adopt(
            handed,
            Box::new(move || {
                let _ = tell.send(());
            }),
        );
        // What the program writes arrives, and what is typed goes to it.
        output.write_all(b"hello").unwrap();
        told.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(pty.take_output(), b"hello");
        pty.write(b"keys");
        let mut four = [0u8; 4];
        input.read_exact(&mut four).unwrap();
        assert_eq!(&four, b"keys");
        pty.resize(100, 40);
        let mut six = [0u8; 6];
        signal.read_exact(&mut six).unwrap();
        assert_eq!(six, [8, 0, 100, 0, 40, 0]);
        // The program ends: so does it here.
        drop(output);
        told.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(pty.exited());
        // The tab is closed: the host hears of it.
        drop(pty);
        assert_eq!(signal.read(&mut six).unwrap_or(0), 0);
    }

    #[test]
    fn a_program_is_handed_over() {
        let (t, got) = object();
        check(&t, &got);
    }

    /// Windows opens a program in its own console then: it has to be told, and nothing of the
    /// program be kept.
    #[test]
    fn what_cannot_be_taken_is_refused() {
        let (t, got) = object();
        let (_ours, theirs) = crate::pty::pipe().unwrap();
        let none = HANDLE::default();
        let (mut i, mut o) = (HANDLE::default(), HANDLE::default());
        // SAFETY: as the interface wants it, but for what is tried: nowhere to write to, and
        // handles that are none.
        unsafe {
            let me = GetCurrentProcess();
            let h = theirs.0;
            let null = core::ptr::null_mut();
            let start = core::ptr::null();
            for r in [
                t.establish_pty_handoff(null, &mut o, h, h, me, me, start),
                t.establish_pty_handoff(&mut i, null, h, h, me, me, start),
                t.establish_pty_handoff(&mut i, &mut o, none, h, me, me, start),
                t.establish_pty_handoff(&mut i, &mut o, h, h, me, none, start),
            ] {
                assert!(r.is_err());
            }
        }
        assert!(got.lock().unwrap().is_empty());
        assert_eq!((i, o), (none, none));
    }

    /// The same from one process to another, through the proxy that Windows Terminal brings
    /// along: whether it can be used by programs without a package, and carries what we
    /// expect. Nothing is registered for that: COM finds the class where it is running.
    #[test]
    #[ignore = "needs Windows Terminal; starts a process"]
    fn a_program_is_handed_to_another_process() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "handoff::tests::other_process", "--ignored"])
            .env("CROWSHELL_HANDOFF_CHILD", "1")
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let _com = crate::com::init_mta().unwrap();
        let mut t = Err(crate::Error::empty());
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(100));
            // SAFETY: COM is initialized.
            t = unsafe {
                CoCreateInstance::<_, ITerminalHandoff3>(&TERMINAL, None, CLSCTX_LOCAL_SERVER)
            };
            if t.is_ok() {
                break;
            }
        }
        let (mut input, mut output, mut signal) = hand_over(&t.unwrap());
        let mut six = [0u8; 6];
        signal.read_exact(&mut six).unwrap();
        assert_eq!(six, [8, 0, 100, 0, 40, 0]);
        output.write_all(b"hello").unwrap();
        let mut eight = [0u8; 8];
        input.read_exact(&mut eight).unwrap();
        assert_eq!(&eight, b"My title");
        assert!(child.wait().unwrap().success());
        assert_eq!(signal.read(&mut six).unwrap_or(0), 0);
    }

    /// Terminal itself, hidden: it takes a program, and goes when that one ends
    /// (`CROWSHELL_TERMINAL_EXE`: which one).
    #[test]
    #[ignore = "needs Windows Terminal and crowshell-terminal.exe"]
    fn terminal_takes_a_program() {
        let exe = std::env::var("CROWSHELL_TERMINAL_EXE").unwrap();
        let log = std::env::temp_dir().join("crowshell-handoff.log");
        let _ = std::fs::remove_file(&log);
        let mut child = std::process::Command::new(exe)
            .arg("-Embedding")
            .env("CROWSHELL_TEST_MONITOR", "hidden")
            .env("CROWSHELL_TERMINAL_LOG", &log)
            .spawn()
            .unwrap();
        let _com = crate::com::init_mta().unwrap();
        let mut t = Err(crate::Error::empty());
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(100));
            // SAFETY: COM is initialized.
            t = unsafe {
                CoCreateInstance::<_, ITerminalHandoff3>(&TERMINAL, None, CLSCTX_LOCAL_SERVER)
            };
            if t.is_ok() {
                break;
            }
        }
        let (mut input, mut output, mut signal) = hand_over(&t.unwrap());
        // What the host asks first, and waits for.
        output.write_all(b"\x1b[c\x1b[?9001h\x1b[?1004h").unwrap();
        let mut buf = [0u8; 200];
        let n = input.read(&mut buf).unwrap();
        println!("answered {:?}", String::from_utf8_lossy(&buf[..n]));
        assert!(buf[..n].starts_with(b"\x1b[?6"));
        let mut all = Vec::new();
        while all.len() < 6 {
            let n = signal.read(&mut buf).unwrap();
            all.extend_from_slice(&buf[..n]);
        }
        println!("told {all:?}");
        assert_eq!(all[0], 8);
        output
            .write_all(b"hello from a console program\r\n")
            .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        drop(output);
        assert!(child.wait().unwrap().success());
        let log = std::fs::read(&log).unwrap();
        assert!(String::from_utf8_lossy(&log).contains("hello from"));
    }

    #[test]
    #[ignore = "started by the test before"]
    fn other_process() {
        if std::env::var_os("CROWSHELL_HANDOFF_CHILD").is_none() {
            return;
        }
        let (give, take) = channel();
        let _server = serve(false, move |h| give.send(h).unwrap()).unwrap();
        let handed = take.recv_timeout(Duration::from_secs(10)).unwrap();
        let title = handed.start.title.clone();
        let (tell, told) = channel();
        let pty = Pty::adopt(
            handed,
            Box::new(move || {
                let _ = tell.send(());
            }),
        );
        pty.resize(100, 40);
        told.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(pty.take_output(), b"hello");
        pty.write(title.as_bytes());
        std::thread::sleep(Duration::from_millis(200));
    }
}
