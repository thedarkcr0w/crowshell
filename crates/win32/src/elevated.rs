//! Doing one thing as an administrator: a program is run elevated (Windows asks the user with
//! its UAC prompt, nothing is bypassed) and waited for. Blocks: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/ns-shellapi-shellexecuteinfow>

use std::os::windows::process::CommandExt;
use std::path::PathBuf;

use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WIN32_ERROR};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetExitCodeProcess, INFINITE, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCWSTR, w};

pub use crate::elevation::elevated as already;

/// Runs a console program without a window and waits for it: its exit code.
pub fn quietly(program: &str, args: &str) -> crate::Result<u32> {
    let status = std::process::Command::new(program)
        .raw_arg(args)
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
    // SAFETY: `info` and its strings outlive the call; the process handle it returns is ours,
    // waited for and closed once.
    unsafe {
        ShellExecuteExW(&mut info)?;
        if info.hProcess.is_invalid() {
            return Err(crate::Error::empty());
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 0u32;
        let r = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        r?;
        Ok(code)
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

/// This program's path, for [`run`].
pub fn this() -> crate::Result<String> {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|_| crate::Error::empty())
}

/// A program in System32, by its full path: nothing else of that name runs as an
/// administrator.
pub fn system32(name: &str) -> String {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root)
        .join("System32")
        .join(name)
        .to_string_lossy()
        .into_owned()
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
