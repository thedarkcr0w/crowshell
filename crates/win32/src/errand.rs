//! An errand for an administrator that is told things no command line should show (a password)
//! or that brings an answer back: this program is run elevated, as [`crate::elevated`] does,
//! and the two talk through a pipe only they may open. A program that is elevated already runs
//! its errands itself. Blocks: worker threads only.
//!
//! The pipe is made by the one that asks, for one connection from this PC, with access for
//! this user, administrators and Windows. What it is told goes to the process it started and
//! no other; that process opens the pipe so that nobody can act in its name.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createnamedpipew>
//! - <https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getnamedpipeclientprocessid>
//! - <https://learn.microsoft.com/en-us/windows/win32/ipc/impersonating-a-named-pipe-client>

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};

use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_ANONYMOUS,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::core::PCWSTR;

use crate::elevated;

/// What the elevated process is started with, before the pipe's name.
pub const ARGUMENT: &str = "--errand";

const PREFIX: &str = r"\\.\pipe\CrowShell.Errand.";
/// More than any errand says.
const MOST: usize = 4 << 20;

/// Does what the words say: what it found, or why it couldn't, for the user.
pub type Errand = fn(&[String]) -> Result<Vec<String>, String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The user said no to Windows' prompt.
    Cancelled,
    Failed(String),
}

impl Failure {
    /// As a note at the bottom of a window: the text, and whether it is bad news.
    pub fn note(self) -> (String, bool) {
        match self {
            Failure::Cancelled => ("Nothing was changed".into(), false),
            Failure::Failed(e) => (e, true),
        }
    }
}

fn pack(words: &[impl AsRef<str>]) -> Vec<u8> {
    let mut out = vec![0; 4];
    for w in words {
        let w = w.as_ref().as_bytes();
        out.extend((w.len() as u32).to_le_bytes());
        out.extend(w);
    }
    let n = (out.len() - 4) as u32;
    out[..4].copy_from_slice(&n.to_le_bytes());
    out
}

/// The words of a message, without its length.
fn unpack(mut data: &[u8]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let (n, rest) = data.split_at_checked(4)?;
        let n = u32::from_le_bytes(n.try_into().ok()?) as usize;
        let (word, rest) = rest.split_at_checked(n)?;
        out.push(String::from_utf8(word.to_vec()).ok()?);
        data = rest;
    }
    Some(out)
}

fn receive(f: &mut File) -> Option<Vec<String>> {
    let mut n = [0u8; 4];
    f.read_exact(&mut n).ok()?;
    let n = u32::from_le_bytes(n) as usize;
    if n > MOST {
        return None;
    }
    let mut data = vec![0u8; n];
    f.read_exact(&mut data).ok()?;
    unpack(&data)
}

/// Whether a pipe has such a name: nothing else is opened.
fn plausible(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A name nobody can guess, which says whose pipe it is.
fn new_name() -> crate::Result<String> {
    // SAFETY: a plain call.
    let id = unsafe { windows::Win32::System::Com::CoCreateGuid() }?;
    let random = format!("{:032x}", id.to_u128());
    Ok(format!("{:08x}{}", std::process::id(), &random[8..]))
}

/// The process whose pipe has such a name.
fn maker(name: &str) -> Option<u32> {
    u32::from_str_radix(name.get(..8)?, 16).ok()
}

fn make(name: &str) -> crate::Result<File> {
    let user = crate::account::user_sid().ok_or_else(crate::Error::empty)?;
    let sddl = crate::wide(&format!(
        "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;OW)(A;;GRGW;;;{user})"
    ));
    let path = crate::wide(&format!("{PREFIX}{name}"));
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: NUL-terminated strings; the descriptor outlives the call that reads it and is
    // freed once; the pipe's handle is ours, owned by the File from here on.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            ..Default::default()
        };
        let pipe = CreateNamedPipeW(
            PCWSTR(path.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            65536,
            65536,
            0,
            Some(&sa),
        );
        let e = crate::Error::from_thread();
        LocalFree(Some(HLOCAL(sd.0)));
        if pipe.is_invalid() {
            return Err(e);
        }
        Ok(File::from_raw_handle(pipe.0))
    }
}

/// Waits for process `pid` at the pipe, tells it `words` and hears its answer.
fn talk(mut pipe: File, pid: u32, words: &[u8]) -> Option<Vec<String>> {
    let h = HANDLE(pipe.as_raw_handle());
    let mut who = 0u32;
    // SAFETY: our own pipe, open until the end of this function; an out-pointer to a local.
    unsafe {
        match ConnectNamedPipe(h, None) {
            Err(e) if e.code() != ERROR_PIPE_CONNECTED.to_hresult() => return None,
            _ => GetNamedPipeClientProcessId(h, &mut who).ok()?,
        }
    }
    if who != pid {
        return None;
    }
    pipe.write_all(words).ok()?;
    receive(&mut pipe)
}

/// Has `errand` done with these words by an administrator: what it found.
pub fn run(words: &[&str], errand: Errand) -> Result<Vec<String>, Failure> {
    if elevated::already() {
        let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        return errand(&words).map_err(Failure::Failed);
    }
    ask(&pack(words)).map_err(|e| match elevated::cancelled(&e) {
        true => Failure::Cancelled,
        false => Failure::Failed(format!("It didn't work: {}", e.message())),
    })?
}

fn ask(words: &[u8]) -> crate::Result<Result<Vec<String>, Failure>> {
    let name = new_name()?;
    let pipe = make(&name)?;
    let process = elevated::start(&elevated::this()?, &format!("{ARGUMENT} {name}"))?;
    let pid = process.id();
    let answer = std::thread::scope(|s| {
        let t = s.spawn(|| talk(pipe, pid, words));
        let _ = process.wait();
        if !t.is_finished() {
            // It never came: who waits for it is woken up, and sees that it is not it.
            let _ = OpenOptions::new()
                .read(true)
                .open(format!("{PREFIX}{name}"));
        }
        t.join().ok().flatten()
    });
    Ok(match answer.as_deref() {
        Some([ok, rest @ ..]) if ok == "ok" => Ok(rest.to_vec()),
        Some([_, why, ..]) => Err(Failure::Failed(why.clone())),
        _ => Err(Failure::Failed("It didn't work".into())),
    })
}

/// In the elevated process: does what the one at the other end of the pipe says. The exit
/// code.
pub fn serve(name: &str, errand: Errand) -> u32 {
    if !plausible(name) {
        return 87; // ERROR_INVALID_PARAMETER
    }
    let pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_ANONYMOUS.0)
        .open(format!("{PREFIX}{name}"));
    let Ok(mut pipe) = pipe else {
        return 2; // ERROR_FILE_NOT_FOUND
    };
    // Another program's, of the same name, made when ours was gone.
    if !maker(name).is_some_and(|pid| elevated::made_by(&pipe, pid)) {
        return 5; // ERROR_ACCESS_DENIED
    }
    let Some(words) = receive(&mut pipe) else {
        return 13; // ERROR_INVALID_DATA
    };
    let answer = match errand(&words) {
        Ok(found) => {
            let mut v = vec!["ok".to_string()];
            v.extend(found);
            v
        }
        Err(why) => vec!["no".to_string(), why],
    };
    match pipe.write_all(&pack(&answer)) {
        Ok(()) => 0,
        Err(_) => 109, // ERROR_BROKEN_PIPE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_travel() {
        let words = ["add", "", "Zo\u{EB}", "two\nlines"];
        let sent = pack(&words);
        assert_eq!(unpack(&sent[4..]).unwrap(), words);
        assert_eq!(unpack(&sent[4..sent.len() - 1]), None);
        assert_eq!(unpack(&[]).unwrap(), Vec::<String>::new());
        assert!(plausible(&"0a".repeat(16)));
        assert!(!plausible(r"..\..\server\pipe\x"));
    }

    fn upper(w: &[String]) -> Result<Vec<String>, String> {
        match w {
            [] => Err("nothing to do".into()),
            w => Ok(w.iter().map(|w| w.to_uppercase()).collect()),
        }
    }

    /// Both ends in this process, without administrator rights.
    #[test]
    fn talks_through_a_pipe() {
        let me = std::process::id();
        let meet = |words: &[&str], pid: u32| {
            let name = new_name().unwrap();
            let pipe = make(&name).unwrap();
            let t = std::thread::spawn(move || serve(&name, upper));
            let answer = talk(pipe, pid, &pack(words));
            (answer, t.join().unwrap())
        };
        let (answer, code) = meet(&["a", "b"], me);
        assert_eq!((answer.unwrap().join(","), code), ("ok,A,B".into(), 0));
        let (answer, _) = meet(&[], me);
        assert_eq!(answer.unwrap(), ["no", "nothing to do"]);
        // Nor does it do what a pipe says that another made.
        let name = format!("{:08x}{}", me + 4, &new_name().unwrap()[8..]);
        let pipe = make(&name).unwrap();
        let t = std::thread::spawn(move || serve(&name, upper));
        assert_eq!(talk(pipe, me, &pack(&["a"])), None);
        assert_eq!(t.join().unwrap(), 5);
        // Nobody else is told anything.
        let (answer, code) = meet(&["secret"], me + 4);
        assert_eq!((answer, code), (None, 13));
    }
}
