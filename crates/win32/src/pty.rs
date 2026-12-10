//! Pseudoconsoles (ConPTY): runs a console program (PowerShell, cmd) attached to a
//! pseudoconsole whose output is VT text read from a pipe, and whose input is VT text we write.
//! Used by CrowShell Terminal.
//!
//! A reader thread drains the output pipe into a shared buffer and posts one message to the
//! owner window per batch (it does not post again until the owner takes the output), so a
//! chatty program never floods the message queue. A waiter thread posts when the program ends.
//!
//! <https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session>
//! <https://learn.microsoft.com/en-us/windows/console/createpseudoconsole>
//! <https://learn.microsoft.com/en-us/windows/console/resizepseudoconsole>
//! <https://learn.microsoft.com/en-us/windows/console/closepseudoconsole>

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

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
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: we own this handle and close it once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

// SAFETY: a kernel handle may be used and closed from any thread; each `Handle` has one owner.
unsafe impl Send for Handle {}

struct Shared {
    output: Mutex<Vec<u8>>,
    /// A message is in the owner's queue that has not been answered with `take_output`.
    posted: AtomicBool,
    exited: AtomicBool,
    exit_code: AtomicU32,
    hwnd: isize,
    msg: u32,
    id: usize,
}

impl Shared {
    fn notify(&self) {
        if !self.posted.swap(true, Ordering::SeqCst) {
            // SAFETY: a plain posted message; a destroyed window makes it fail harmlessly.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(self.hwnd as *mut _)),
                    self.msg,
                    WPARAM(self.id),
                    LPARAM(0),
                )
            };
        }
    }
}

/// A program running in a pseudoconsole. Dropping it closes the pseudoconsole, which ends the
/// programs attached to it.
pub struct Pty {
    hpc: HPCON,
    input: Handle,
    shared: Arc<Shared>,
    pid: u32,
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

fn pipe() -> crate::Result<(Handle, Handle)> {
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

impl Pty {
    /// Starts `cmd` in a new pseudoconsole. Output arrives as `msg` posted to `notify` with
    /// `wparam` = `id`; call [`Pty::take_output`] then. The same message is posted once more
    /// when the program has ended ([`Pty::exited`]).
    pub fn spawn(cmd: &Command<'_>, notify: Win, msg: u32, id: usize) -> crate::Result<Self> {
        let (in_read, in_write) = pipe()?;
        let (out_read, out_write) = pipe()?;
        let size = COORD {
            X: cmd.cols.max(1) as i16,
            Y: cmd.rows.max(1) as i16,
        };
        // SAFETY: the pipe ends are live; the pseudoconsole duplicates them.
        let hpc = unsafe { CreatePseudoConsole(size, in_read.0, out_write.0, 0)? };
        let started = Self::start_process(cmd, hpc);
        // The pseudoconsole holds its own copies of these ends.
        drop(in_read);
        drop(out_write);
        let process = match started {
            Ok(p) => p,
            Err(e) => {
                // SAFETY: created above and not used afterwards.
                unsafe { ClosePseudoConsole(hpc) };
                return Err(e);
            }
        };
        let shared = Arc::new(Shared {
            output: Mutex::new(Vec::new()),
            posted: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            exit_code: AtomicU32::new(0),
            hwnd: notify.hwnd().raw().0 as isize,
            msg,
            id,
        });
        let pid = process.1;
        let s = shared.clone();
        let _ = std::thread::Builder::new()
            .name("pty-read".into())
            .spawn(move || {
                let out = out_read;
                let mut buf = vec![0u8; BUFFER];
                loop {
                    let mut n = 0u32;
                    // SAFETY: `buf` and `n` outlive the call; the pipe end is owned here.
                    let r = unsafe { ReadFile(out.0, Some(&mut buf), Some(&mut n), None) };
                    if r.is_err() || n == 0 {
                        break;
                    }
                    s.output
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .extend_from_slice(&buf[..n as usize]);
                    s.notify();
                }
                s.exited.store(true, Ordering::SeqCst);
                s.posted.store(false, Ordering::SeqCst);
                s.notify();
            });
        let s = shared.clone();
        let proc_handle = process.0;
        let _ = std::thread::Builder::new()
            .name("pty-wait".into())
            .spawn(move || {
                let h = proc_handle;
                // SAFETY: the process handle is owned by this thread until it ends.
                unsafe { WaitForSingleObject(h.0, INFINITE) };
                let mut code = 0u32;
                // SAFETY: as above; `code` outlives the call.
                if unsafe { GetExitCodeProcess(h.0, &mut code) }.is_ok() {
                    s.exit_code.store(code, Ordering::SeqCst);
                }
                s.exited.store(true, Ordering::SeqCst);
                s.posted.store(false, Ordering::SeqCst);
                s.notify();
            });
        Ok(Self {
            hpc,
            input: in_write,
            shared,
            pid,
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
            let mut line = crate::wide(cmd.command_line);
            let cwd = cmd.cwd.map(crate::wide);
            let env = environment_block(cmd.env);
            let mut pi = PROCESS_INFORMATION::default();
            // SAFETY: every pointer refers to a buffer that outlives the call; the command line
            // buffer is writable as CreateProcessW requires.
            unsafe {
                CreateProcessW(
                    PCWSTR::null(),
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
        std::mem::take(&mut *self.shared.output.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Sends input (VT text, UTF-8) to the program.
    pub fn write(&self, bytes: &[u8]) -> crate::Result<()> {
        let mut off = 0;
        while off < bytes.len() {
            let mut n = 0u32;
            // SAFETY: the slice and `n` outlive the call; the pipe end is ours.
            unsafe { WriteFile(self.input.0, Some(&bytes[off..]), Some(&mut n), None)? };
            if n == 0 {
                break;
            }
            off += n as usize;
        }
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> crate::Result<()> {
        let size = COORD {
            X: cols.max(1) as i16,
            Y: rows.max(1) as i16,
        };
        // SAFETY: `hpc` is live until drop.
        unsafe { ResizePseudoConsole(self.hpc, size) }
    }

    /// The program has ended (or its output closed).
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
        // SAFETY: created in `spawn` and closed once. The reader thread keeps draining the
        // output pipe, so this does not block on a full pipe.
        unsafe { ClosePseudoConsole(self.hpc) };
    }
}
