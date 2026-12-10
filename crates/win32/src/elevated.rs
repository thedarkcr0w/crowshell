//! Doing one thing as an administrator: a program is run elevated (Windows asks the user with
//! its UAC prompt, nothing is bypassed) and waited for. Blocks: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/ns-shellapi-shellexecuteinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createnamedpipew>
//! - <https://learn.microsoft.com/en-us/windows/win32/ipc/impersonating-a-named-pipe-client>

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;

use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, WIN32_ERROR};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, SECURITY_IDENTIFICATION,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetExitCodeProcess, GetProcessId, INFINITE, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCWSTR, w};

pub use crate::elevation::elevated as already;

/// What a console program run without a window says, and its exit code.
pub fn says(program: &str, args: &[&str]) -> std::io::Result<(u32, String)> {
    let out = std::process::Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(std::process::Stdio::null())
        .output()?;
    let code = out.status.code().unwrap_or(1) as u32;
    Ok((code, String::from_utf8_lossy(&out.stdout).into_owned()))
}

/// Runs a console program without a window and waits for it: its exit code.
pub fn quietly(program: &str, args: &str) -> crate::Result<u32> {
    quietly_with(program, args, &[])
}

/// [`quietly`], with more in its environment: what no command line should show.
pub(crate) fn quietly_with(program: &str, args: &str, env: &[(&str, &str)]) -> crate::Result<u32> {
    let status = std::process::Command::new(program)
        .raw_arg(args)
        .envs(env.iter().copied())
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| match e.raw_os_error() {
            Some(c) => WIN32_ERROR(c as u32).to_hresult().into(),
            None => crate::Error::empty(),
        })?;
    Ok(status.code().unwrap_or(1) as u32)
}

/// Runs a program of Windows' (in System32) or this one ([`this`]) as an administrator,
/// without a window, and waits for it: its exit code. Fails with "cancelled" when the user
/// says no.
pub fn run(program: &str, args: &str) -> crate::Result<u32> {
    if already() {
        return quietly(program, args);
    }
    start(program, args)?.wait()
}

/// A process that was started elevated.
pub(crate) struct Started(HANDLE);

impl Started {
    pub(crate) fn id(&self) -> u32 {
        // SAFETY: the process handle is ours until dropped.
        unsafe { GetProcessId(self.0) }
    }

    /// Waits until it ends: its exit code.
    pub(crate) fn wait(&self) -> crate::Result<u32> {
        let mut code = 0u32;
        // SAFETY: the process handle is ours until dropped; an out-pointer to a local.
        unsafe {
            WaitForSingleObject(self.0, INFINITE);
            GetExitCodeProcess(self.0, &mut code)?;
        }
        Ok(code)
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        // SAFETY: ours, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Starts a program as [`run`] does, after Windows' prompt.
pub(crate) fn start(program: &str, args: &str) -> crate::Result<Started> {
    let program = crate::wide(program);
    let args = crate::wide(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` and its strings outlive the call; the process handle it returns is ours.
    unsafe { ShellExecuteExW(&mut info)? };
    match info.hProcess.is_invalid() {
        true => Err(crate::Error::empty()),
        false => Ok(Started(info.hProcess)),
    }
}

/// `arg` as one argument of a command line, whatever is in it.
/// <https://learn.microsoft.com/en-us/cpp/c-language/parsing-c-command-line-arguments>
pub fn quoted(arg: &str) -> String {
    let mut out = String::from('"');
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                // The backslashes before a quote count, and the quote needs one.
                out.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

const PIPE: &str = r"\\.\pipe\crowshell-";

/// Runs this program as an administrator to read something: `args` is given the name of a
/// pipe, which that program gives to [`answer`]. What it answered; fails with its exit code
/// when that is not 0.
pub fn ask(args: impl FnOnce(&str) -> String) -> crate::Result<String> {
    hear(|pipe| this().and_then(|p| run(&p, &args(pipe))))
}

/// What a program that `start` runs and waits for (its exit code) [`answer`]s.
fn hear(start: impl FnOnce(&str) -> crate::Result<u32>) -> crate::Result<String> {
    use std::io::Read;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = format!("{PIPE}{}-{now:x}", std::process::id());
    let wide = crate::wide(&name);
    // SAFETY: a NUL-terminated name that outlives the call; the handle is owned right away.
    let pipe = unsafe {
        let h = CreateNamedPipeW(
            PCWSTR(wide.as_ptr()),
            PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            0,
            64 * 1024,
            0,
            None,
        );
        if h.is_invalid() {
            return Err(crate::Error::from_thread());
        }
        OwnedHandle::from_raw_handle(h.0)
    };
    let reader = std::thread::spawn(move || {
        // SAFETY: the handle is this thread's. Failing means that the other end was there
        // already, which is as good.
        let _ = unsafe { ConnectNamedPipe(HANDLE(pipe.as_raw_handle()), None) };
        let mut text = Vec::new();
        let _ = std::fs::File::from(pipe)
            .take(4 * 1024 * 1024)
            .read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    let code = start(&name);
    // Where nobody came (the user said no), the reader waits for somebody.
    drop(std::fs::OpenOptions::new().write(true).open(&name));
    let text = reader.join().unwrap_or_default();
    error_of(code?)?;
    Ok(text)
}

/// Answers [`ask`], in the program it started.
pub fn answer(pipe: &str, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    /// The other end may know who we are, but not act as us.
    const SECURITY_IDENTIFICATION: u32 = 0x1_0000;
    let ours = pipe
        .strip_prefix(PIPE)
        .is_some_and(|n| !n.contains(['\\', '/']));
    if !ours {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(pipe)?;
    f.write_all(text.as_bytes())
}

/// This program's path, for [`run`].
pub fn this() -> crate::Result<String> {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|_| crate::Error::empty())
}

// --- An elevated run that tells things -------------------------------------------------------

/// Before the name of every pipe of ours.
const TOLD: &str = "crowshell-told-";

fn pipe_path(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}

/// Runs this program as an administrator with `args` and, after them, the name of a pipe, and
/// hands on each line that it says there ([`Teller`]): its exit code.
pub fn told(args: &str, mut line: impl FnMut(&str)) -> crate::Result<u32> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let name = format!(
        "{TOLD}{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    );
    let path = pipe_path(&name);
    let w = crate::wide(&path);
    // SAFETY: a NUL-terminated name; the only instance of it, read from here, by programs of
    // this PC; the handle is checked below and owned by the file.
    let pipe = unsafe {
        let h = CreateNamedPipeW(
            PCWSTR(w.as_ptr()),
            PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            0,
            1 << 16,
            0,
            None,
        );
        if h.is_invalid() {
            return Err(crate::Error::from_thread());
        }
        File::from_raw_handle(h.0)
    };
    let program = this()?;
    let args = format!("{args} {name}");
    let runs = std::thread::Builder::new()
        .name("elevated".into())
        .spawn(move || {
            let _com = crate::com::init_sta();
            let code = run(&program, &args);
            // Nobody came to the pipe (the user said no): it must not be waited for.
            drop(File::options().write(true).open(&path));
            code
        })
        .map_err(|_| crate::Error::empty())?;
    // SAFETY: the pipe is open. An error means that somebody already came, or came and left.
    let _ = unsafe { ConnectNamedPipe(HANDLE(pipe.as_raw_handle()), None) };
    for l in BufReader::new(pipe).split(b'\n').map_while(Result::ok) {
        line(String::from_utf8_lossy(&l).trim_end());
    }
    runs.join().map_err(|_| crate::Error::empty())?
}

/// The elevated side of [`told`].
pub struct Teller(Option<File>);

impl Teller {
    /// `name` as it came on the command line. Only a pipe of this PC with a name of ours is
    /// written to, and whoever made it may not act with the rights we have.
    pub fn open(name: &str) -> Self {
        let ours =
            name.starts_with(TOLD) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        let file = ours.then(|| {
            File::options()
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION.0)
                .open(pipe_path(name))
                .ok()
        });
        Self(file.flatten())
    }

    /// Says one line.
    pub fn say(&mut self, line: &str) {
        if let Some(f) = &mut self.0 {
            let _ = f.write_all(format!("{}\n", line.replace(['\r', '\n'], " ")).as_bytes());
        }
    }
}

/// Whether the pipe that was opened was made by the process `pid`: what an elevated process
/// is told to do comes only from the one that started it, not from another that made a pipe
/// of the same name when that one's was gone.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getnamedpipeserverprocessid>
pub(crate) fn made_by(pipe: &File, pid: u32) -> bool {
    let mut who = 0u32;
    // SAFETY: an open pipe and an out-pointer to a local.
    let r = unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut who) };
    r.is_ok() && who == pid
}

/// Any text as a word for a command line.
pub fn word(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

/// The text that [`word`] made a word of.
pub fn unword(s: &str) -> Option<String> {
    let bytes: Option<Vec<u8>> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

/// A program in System32, by its full path: nothing else of that name runs as an
/// administrator. (Not by the environment, which any program can change for those that
/// Windows starts as an administrator.)
/// <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getsystemdirectoryw>
pub fn system32(name: &str) -> String {
    let mut buf = [0u16; 260];
    // SAFETY: the binding passes the buffer's length.
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    let dir = match n {
        1..260 => String::from_utf16_lossy(&buf[..n]),
        _ => r"C:\Windows\System32".into(),
    };
    PathBuf::from(dir).join(name).to_string_lossy().into_owned()
}

/// The user said no to Windows' prompt.
pub fn cancelled(e: &crate::Error) -> bool {
    e.code() == ERROR_CANCELLED.to_hresult()
}

/// An exit code that is a Windows error, as [`code_of`] made it.
pub fn error_of(code: u32) -> crate::Result<()> {
    match code {
        0 => Ok(()),
        n => Err(WIN32_ERROR(n).to_hresult().into()),
    }
}

/// The exit code for `r`: 0, or the Windows error.
pub fn code_of(r: &crate::Result<()>) -> u32 {
    match r {
        Ok(()) => 0,
        Err(e) => match e.code().0 as u32 {
            c if c >> 16 == 0x8007 && c & 0xFFFF != 0 => c & 0xFFFF,
            _ => 31, // ERROR_GEN_FAILURE
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_come_back() {
        let said = hear(|pipe| {
            answer(pipe, &"Kr\u{E4}he\n".repeat(20_000)).unwrap();
            Ok(0)
        });
        assert_eq!(said.unwrap().lines().count(), 20_000);
        // Nobody came: the user said no, or it failed.
        assert!(hear(|_| Err(WIN32_ERROR(1223).to_hresult().into())).is_err());
        assert_eq!(
            hear(|_| Ok(5)).unwrap_err().code(),
            WIN32_ERROR(5).to_hresult()
        );
        assert!(answer(r"C:\file", "x").is_err() && answer(r"\\.\pipe\other", "x").is_err());
    }

    #[test]
    fn texts_travel_as_words() {
        let name = "Crow's \"App\" \u{E9}";
        assert_eq!(unword(&word(name)).as_deref(), Some(name));
        assert_eq!(unword("zz"), None);
        // Pipes of other names are not touched.
        assert!(Teller::open("lsass").0.is_none());
        assert!(Teller::open(r"crowshell-told-..\x").0.is_none());
    }

    #[test]
    fn errors_travel_as_exit_codes() {
        assert_eq!(code_of(&Ok(())), 0);
        let denied: crate::Result<()> = Err(WIN32_ERROR(5).to_hresult().into());
        assert_eq!(code_of(&denied), 5);
        assert_eq!(quoted("a b"), r#""a b""#);
        assert_eq!(quoted(r#"a"b\"#), r#""a\"b\\""#);
        assert_eq!(quoted(r#"a\"b"#), r#""a\\\"b""#);
        assert_eq!(error_of(5).unwrap_err().code(), WIN32_ERROR(5).to_hresult());
        assert!(
            system32("netsh.exe")
                .to_lowercase()
                .ends_with(r"\system32\netsh.exe")
        );
    }
}
