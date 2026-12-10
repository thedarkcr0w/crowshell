//! Pseudoconsoles (ConPTY): runs a console program (PowerShell, cmd) attached to a
//! pseudoconsole whose output is VT text read from a pipe, and whose input is VT text we write.
//! Used by CrowShell Terminal.
//!
//! A reader thread drains the output pipe into a shared buffer and tells the owner once per
//! batch (not again until the owner takes the output), so a chatty program never floods the
//! message queue, and waits when too much was not taken. Input is written by a thread, too: a
//! program that does not read must not stop the window. When the program ends, its console is
//! closed, which paints what is left; only then the owner is told of the end.
//!
//! <https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session>
//! <https://learn.microsoft.com/en-us/windows/console/createpseudoconsole>
//! <https://learn.microsoft.com/en-us/windows/console/resizepseudoconsole>
//! <https://learn.microsoft.com/en-us/windows/console/closepseudoconsole>

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{PCWSTR, PWSTR};

use crate::Win;

/// A handle closed on drop.
pub(crate) struct Handle(pub(crate) HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: we own this handle and close it once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

impl Handle {
    /// The handle, which is somebody else's to close from now on.
    pub(crate) fn into_raw(self) -> HANDLE {
        let h = self.0;
        core::mem::forget(self);
        h
    }
}

// SAFETY: a kernel handle may be used and closed from any thread; each `Handle` has one owner.
unsafe impl Send for Handle {}

/// Called, on a thread of the pseudoconsole's, when there is something to take.
pub type Notify = Box<dyn Fn() + Send + Sync>;

/// Posts `msg` with `wparam` = `id` to a window.
pub fn tell(win: Win, msg: u32, id: usize) -> Notify {
    let hwnd = win.hwnd().raw().0 as isize;
    Box::new(move || {
        let hwnd = HWND(hwnd as *mut _);
        // SAFETY: a plain posted message; a destroyed window makes it fail harmlessly.
        let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(id), LPARAM(0)) };
    })
}

struct Shared {
    output: Mutex<Vec<u8>>,
    /// Output was taken, or nobody will any more.
    room: Condvar,
    /// The owner was told of something it has not answered with `take_output`.
    posted: AtomicBool,
    exited: AtomicBool,
    exit_code: AtomicU32,
    /// The owner is gone.
    closed: AtomicBool,
    notify: Notify,
}

impl Shared {
    fn new(notify: Notify) -> Arc<Self> {
        Arc::new(Self {
            output: Mutex::default(),
            room: Condvar::new(),
            posted: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            exit_code: AtomicU32::new(0),
            closed: AtomicBool::new(false),
            notify,
        })
    }

    fn output(&self) -> MutexGuard<'_, Vec<u8>> {
        self.output.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notify(&self) {
        if !self.posted.swap(true, Ordering::SeqCst) {
            (self.notify)();
        }
    }

    fn end(&self) {
        self.exited.store(true, Ordering::SeqCst);
        self.posted.store(false, Ordering::SeqCst);
        self.notify();
    }
}

/// The pseudoconsole itself.
struct Console(HPCON);

// SAFETY: a pseudoconsole may be resized and closed from any thread; it is closed once, by its
// one owner.
unsafe impl Send for Console {}

impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: created in `spawn` and closed once. The reader thread keeps draining the
        // output pipe, so this does not block on a full pipe.
        unsafe { ClosePseudoConsole(self.0) };
    }
}

enum Host {
    /// One of ours; gone when the program ended.
    Own(Arc<Mutex<Option<Console>>>),
    /// A console host that handed its program over to us: what it is told through. Closing it
    /// closes the console.
    Handed(Handle),
}

/// A program running in a pseudoconsole. Dropping it closes the pseudoconsole, which ends the
/// programs attached to it.
pub struct Pty {
    host: Host,
    input: Sender<Vec<u8>>,
    shared: Arc<Shared>,
    pid: u32,
}

/// What a console host hands over ([`crate::handoff`]): our ends of its pipes, the pipe it
/// listens on for sizes, and the program.
pub struct Handed {
    pub(crate) input: Handle,
    pub(crate) output: Handle,
    pub(crate) signal: Handle,
    /// Keeps the console while nothing is connected to it.
    pub(crate) reference: Handle,
    pub(crate) client: Handle,
    pub start: Start,
}

/// How the program that is handed over was started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Start {
    pub title: String,
    pub icon: String,
    /// Its window is to be maximized.
    pub maximized: bool,
    pub pid: u32,
    /// The program's file.
    pub program: String,
}

/// What to run.
pub struct Command<'a> {
    /// The full command line ("pwsh.exe -NoLogo").
    pub command_line: &'a str,
    pub cwd: Option<&'a str>,
    /// Added to (or replacing in) this process's environment.
    pub env: &'a [(&'a str, &'a str)],
    pub cols: u16,
    pub rows: u16,
}

/// Room for output on its way to us, so a chatty program is read in large pieces.
const BUFFER: usize = 64 * 1024;

pub(crate) fn pipe() -> crate::Result<(Handle, Handle)> {
    let (mut r, mut w) = (HANDLE::default(), HANDLE::default());
    // SAFETY: out-pointers outlive the call; both handles are owned below.
    unsafe { CreatePipe(&mut r, &mut w, None, BUFFER as u32)? };
    Ok((Handle(r), Handle(w)))
}

/// This process's environment with `extra` set, as a sorted, double-NUL-terminated UTF-16
/// block (`CREATE_UNICODE_ENVIRONMENT`).
fn environment_block(extra: &[(&str, &str)]) -> Vec<u16> {
    let mut vars: Vec<(String, String)> = std::env::vars_os()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .filter(|(k, _)| !extra.iter().any(|(e, _)| e.eq_ignore_ascii_case(k)))
        .collect();
    vars.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    vars.sort_by_key(|(k, _)| k.to_uppercase());
    let mut block = Vec::new();
    for (k, v) in vars {
        block.extend(k.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(v.encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

/// Windows' own program that a command line begins with by its bare name ("cmd.exe /k x").
/// Windows itself would look in the folder this process is in first, which may be one of
/// downloads.
/// <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessw>
fn windows_own(line: &str) -> Option<std::path::PathBuf> {
    let line = line.trim_start();
    let name = match line.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => line.split([' ', '\t']).next()?,
    };
    if name.is_empty() || name.contains(['\\', '/', ':']) {
        return None;
    }
    let mut name = name.to_lowercase();
    if !name.contains('.') {
        name.push_str(".exe");
    }
    let dir = match name.as_str() {
        "powershell.exe" => r"WindowsPowerShell\v1.0\",
        n if n.ends_with(".exe") => "",
        _ => return None,
    };
    let file = std::path::PathBuf::from(crate::elevated::system32(&format!("{dir}{name}")));
    file.is_file().then_some(file)
}

/// How much output waits for the owner before the program has to.
const WAITING: usize = 1 << 20;

/// Sends what it gets to the program; ends when the sender is gone.
fn writer(pipe: Handle) -> Sender<Vec<u8>> {
    let (tx, rx) = channel::<Vec<u8>>();
    let _ = std::thread::Builder::new()
        .name("pty-write".into())
        .spawn(move || {
            let pipe = pipe;
            for bytes in rx {
                let mut off = 0;
                while off < bytes.len() {
                    let mut n = 0u32;
                    // SAFETY: the slice and `n` outlive the call; the pipe end is ours.
                    let r = unsafe { WriteFile(pipe.0, Some(&bytes[off..]), Some(&mut n), None) };
                    if r.is_err() || n == 0 {
                        break;
                    }
                    off += n as usize;
                }
            }
        });
    tx
}

/// Reads what the program writes until it ends. `until_then` is let go of with the first of it.
fn reader(pipe: Handle, s: Arc<Shared>, mut until_then: Option<Handle>) {
    let _ = std::thread::Builder::new()
        .name("pty-read".into())
        .spawn(move || {
            let pipe = pipe;
            let mut buf = vec![0u8; BUFFER];
            loop {
                let mut n = 0u32;
                // SAFETY: `buf` and `n` outlive the call; the pipe end is owned here.
                let r = unsafe { ReadFile(pipe.0, Some(&mut buf), Some(&mut n), None) };
                drop(until_then.take());
                if r.is_err() || n == 0 {
                    break;
                }
                let mut out = s.output();
                // A program that writes faster than we read waits.
                while out.len() > WAITING && !s.closed.load(Ordering::SeqCst) {
                    out = s.room.wait(out).unwrap_or_else(|e| e.into_inner());
                }
                if !s.closed.load(Ordering::SeqCst) {
                    out.extend_from_slice(&buf[..n as usize]);
                }
                drop(out);
                s.notify();
            }
            s.end();
        });
}

/// Waits for a program to end and notes what came of it.
fn wait_for(program: &Handle, s: &Shared) {
    // SAFETY: the handle is alive as long as it is borrowed.
    unsafe { WaitForSingleObject(program.0, INFINITE) };
    let mut code = 0u32;
    // SAFETY: as above; `code` outlives the call.
    if unsafe { GetExitCodeProcess(program.0, &mut code) }.is_ok() {
        s.exit_code.store(code, Ordering::SeqCst);
    }
}

impl Pty {
    /// Starts `cmd` in a new pseudoconsole. `notify` is called when there is output (call
    /// [`Pty::take_output`] then; it is not called again before that), and once more when the
    /// program has ended ([`Pty::exited`]) and everything it wrote is there.
    pub fn spawn(cmd: &Command<'_>, notify: Notify) -> crate::Result<Self> {
        let (in_read, in_write) = pipe()?;
        let (out_read, out_write) = pipe()?;
        let size = COORD {
            X: cmd.cols.max(1) as i16,
            Y: cmd.rows.max(1) as i16,
        };
        // SAFETY: the pipe ends are live; the pseudoconsole duplicates them.
        let console = Console(unsafe { CreatePseudoConsole(size, in_read.0, out_write.0, 0)? });
        // The pseudoconsole holds its own copies of these ends.
        drop(in_read);
        drop(out_write);
        // Closing the console waits until what it wrote is read.
        let shared = Shared::new(notify);
        reader(out_read, shared.clone(), None);
        let (program, pid) = Self::start_process(cmd, console.0)?;
        let console = Arc::new(Mutex::new(Some(console)));
        let (s, c) = (shared.clone(), console.clone());
        let _ = std::thread::Builder::new()
            .name("pty-wait".into())
            .spawn(move || {
                wait_for(&program, &s);
                // The console paints what is left, and goes: then the reader ends, too.
                let gone = c.lock().unwrap_or_else(|e| e.into_inner()).take();
                drop(gone);
            });
        Ok(Self {
            host: Host::Own(console),
            input: writer(in_write),
            shared,
            pid,
        })
    }

    /// Goes on with a program a console host handed over.
    pub fn adopt(h: Handed, notify: Notify) -> Self {
        let shared = Shared::new(notify);
        reader(h.output, shared.clone(), Some(h.reference));
        let (s, client) = (shared.clone(), h.client);
        // The host ends with the last of its programs, not with the first.
        let _ = std::thread::Builder::new()
            .name("pty-wait".into())
            .spawn(move || wait_for(&client, &s));
        Self {
            host: Host::Handed(h.signal),
            input: writer(h.input),
            shared,
            pid: h.start.pid,
        }
    }

    /// Starts `cmd` in a console host other than Windows' own, as that one is handed to us
    /// ([`Pty::adopt`]): for checking that its output is understood.
    #[doc(hidden)]
    pub fn spawn_in(host: &str, cmd: &Command<'_>, notify: Notify) -> crate::Result<Self> {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use std::process::Stdio;
        use windows::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        let (in_read, in_write) = pipe()?;
        let (out_read, out_write) = pipe()?;
        let (signal_read, signal_write) = pipe()?;
        // SAFETY: a handle of ours.
        unsafe { SetHandleInformation(signal_read.0, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)? };
        let stdio = |h: Handle| {
            // SAFETY: the handle is ours, and nobody else's from now on.
            Stdio::from(unsafe { OwnedHandle::from_raw_handle(h.into_raw().0) })
        };
        let mut c = std::process::Command::new(host);
        c.args(["--headless", "--width", &cmd.cols.to_string()])
            .args(["--height", &cmd.rows.to_string()])
            .args([
                "--signal",
                &format!("0x{:x}", signal_read.0.0 as usize),
                "--",
            ])
            .stdin(stdio(in_read))
            .stdout(stdio(out_write));
        std::os::windows::process::CommandExt::raw_arg(&mut c, cmd.command_line);
        let child = c.spawn().map_err(|_| crate::Error::empty())?;
        drop(signal_read);
        let shared = Shared::new(notify);
        reader(out_read, shared.clone(), None);
        Ok(Self {
            host: Host::Handed(signal_write),
            input: writer(in_write),
            shared,
            pid: child.id(),
        })
    }

    fn start_process(cmd: &Command<'_>, hpc: HPCON) -> crate::Result<(Handle, u32)> {
        let mut size = 0usize;
        // SAFETY: the documented size query (expected to fail with the size set).
        let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut size) };
        let mut storage = vec![0u8; size.max(64)];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());
        // SAFETY: `storage` has the size the system asked for and outlives the list.
        unsafe { InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)? };
        let result = (|| {
            // SAFETY: the attribute value is the HPCON itself (by value, as documented),
            // valid while the list is used.
            unsafe {
                UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    Some(hpc.0 as *const core::ffi::c_void),
                    size_of::<HPCON>(),
                    None,
                    None,
                )?
            };
            let mut si = STARTUPINFOEXW::default();
            si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            // No standard handles of ours: the program uses the pseudoconsole's.
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.lpAttributeList = list;
            let program = windows_own(cmd.command_line);
            let program = program.map(|p| crate::wide(&p.to_string_lossy()));
            let mut line = crate::wide(cmd.command_line);
            let cwd = cmd.cwd.map(crate::wide);
            let env = environment_block(cmd.env);
            let mut pi = PROCESS_INFORMATION::default();
            // SAFETY: every pointer refers to a buffer that outlives the call; the command line
            // buffer is writable as CreateProcessW requires.
            unsafe {
                CreateProcessW(
                    program
                        .as_ref()
                        .map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr())),
                    Some(PWSTR(line.as_mut_ptr())),
                    None,
                    None,
                    false,
                    EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                    Some(env.as_ptr().cast()),
                    cwd.as_ref().map_or(PCWSTR::null(), |c| PCWSTR(c.as_ptr())),
                    &si.StartupInfo,
                    &mut pi,
                )?
            };
            drop(Handle(pi.hThread));
            Ok((Handle(pi.hProcess), pi.dwProcessId))
        })();
        // SAFETY: initialized above; the process (if any) has been created.
        unsafe { DeleteProcThreadAttributeList(list) };
        result
    }

    /// Output read since the last call (VT text, UTF-8).
    pub fn take_output(&self) -> Vec<u8> {
        self.shared.posted.store(false, Ordering::SeqCst);
        let out = std::mem::take(&mut *self.shared.output());
        self.shared.room.notify_all();
        out
    }

    /// Sends input (VT text, UTF-8) to the program.
    pub fn write(&self, bytes: &[u8]) {
        let _ = self.input.send(bytes.to_vec());
    }

    /// Tells the console a new size. One of ours says so in its output when it has it
    /// (`CSI 8 ; rows ; columns t`), and paints its screen again; one that was handed over
    /// leaves that to the program.
    pub fn resize(&self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.clamp(1, 0x7FFF), rows.clamp(1, 0x7FFF));
        match &self.host {
            Host::Own(c) => {
                let c = c.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(c) = &*c {
                    let size = COORD {
                        X: cols as i16,
                        Y: rows as i16,
                    };
                    // SAFETY: the pseudoconsole is live while it is locked.
                    let _ = unsafe { ResizePseudoConsole(c.0, size) };
                }
            }
            Host::Handed(pipe) => signal(pipe, &resize_signal(cols, rows)),
        }
    }

    /// The window the program is in: what a host that handed it over calls the console's.
    pub fn belongs_to(&self, win: Win) {
        if let Host::Handed(pipe) = &self.host {
            let hwnd = win.hwnd().raw().0 as usize as u64;
            signal(pipe, &owner_signal(hwnd));
            signal(pipe, &show_signal(true));
        }
    }

    /// It was handed over to us.
    pub fn handed(&self) -> bool {
        matches!(self.host, Host::Handed(_))
    }

    /// The program has ended, and all it wrote is there to be taken.
    pub fn exited(&self) -> bool {
        self.shared.exited.load(Ordering::SeqCst)
    }

    pub fn exit_code(&self) -> u32 {
        self.shared.exit_code.load(Ordering::SeqCst)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        self.shared.room.notify_all();
        if let Host::Own(c) = &self.host
            && let Ok(mut c) = c.try_lock()
            && let Some(console) = c.take()
        {
            // Before Windows 11 24H2 this waits for the programs to end.
            let _ = std::thread::Builder::new()
                .name("pty-close".into())
                .spawn(move || drop(console));
        }
    }
}

// What a console host is told through its signal pipe: a number and what goes with it
// (microsoft/terminal, MIT: src/winconpty/winconpty.cpp, `_ResizePseudoConsole` and others).

fn signal(pipe: &Handle, bytes: &[u8]) {
    let mut n = 0u32;
    // SAFETY: the slice and `n` outlive the call; the pipe end is ours. A host that is gone
    // makes it fail.
    let _ = unsafe { WriteFile(pipe.0, Some(bytes), Some(&mut n), None) };
}

fn words(w: &[u16]) -> Vec<u8> {
    w.iter().flat_map(|w| w.to_le_bytes()).collect()
}

fn resize_signal(cols: u16, rows: u16) -> Vec<u8> {
    words(&[8, cols, rows])
}

fn show_signal(shown: bool) -> Vec<u8> {
    words(&[1, u16::from(shown)])
}

fn owner_signal(hwnd: u64) -> Vec<u8> {
    let mut v = words(&[3]);
    v.extend(hwnd.to_le_bytes());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shells that end, also in the middle of much they write, and ones that are closed while
    /// they run: all they wrote comes, and nothing is left of them.
    #[test]
    #[ignore = "starts programs"]
    fn shells_that_end() {
        use std::time::{Duration, Instant};
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
        let handles = || {
            let mut n = 0;
            // SAFETY: the pseudo handle of this process; the out-pointer is a local.
            unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut n) }.unwrap();
            n
        };
        let start = |line: &str| {
            let cmd = Command {
                command_line: line,
                cwd: Some(r"C:\Windows"),
                env: &[],
                cols: 80,
                rows: 20,
            };
            Pty::spawn(&cmd, Box::new(|| ())).unwrap()
        };
        let much = "cmd.exe /d /c (for /l %i in (1,1,1500) do @echo line %i) & exit 7";
        let mut first = 0;
        for round in 0..6 {
            let p = start(much);
            let (began, mut all) = (Instant::now(), Vec::new());
            loop {
                let ended = p.exited();
                all.extend(p.take_output());
                if ended {
                    break;
                }
                assert!(began.elapsed() < Duration::from_secs(30));
                std::thread::sleep(Duration::from_millis(1));
            }
            let text = String::from_utf8_lossy(&all);
            assert!(
                text.contains("line 1\r") && text.contains("line 1500"),
                "{text}"
            );
            assert_eq!(p.exit_code(), 7);
            p.write(b"anybody there?\r");
            p.resize(50, 10);
            drop(p);
            // Closed while they write and nobody reads it, and while they wait.
            drop(start(much));
            let p = start("cmd.exe /d /k");
            std::thread::sleep(Duration::from_millis(200));
            p.resize(30, 5);
            drop(p);
            assert!(
                Pty::spawn(
                    &Command {
                        command_line: "no-such-program.exe",
                        cwd: None,
                        env: &[],
                        cols: 0,
                        rows: 0,
                    },
                    Box::new(|| ())
                )
                .is_err()
            );
            std::thread::sleep(Duration::from_millis(900));
            if round == 1 {
                first = handles();
            }
        }
        let last = handles();
        assert!(last <= first + 6, "{first} handles, then {last}");
    }

    #[test]
    fn signals_are_as_the_host_reads_them() {
        assert_eq!(resize_signal(120, 30), [8, 0, 120, 0, 30, 0]);
        assert_eq!(show_signal(true), [1, 0, 1, 0]);
        assert_eq!(owner_signal(0x1234), [3, 0, 0x34, 0x12, 0, 0, 0, 0, 0, 0]);
    }
}
