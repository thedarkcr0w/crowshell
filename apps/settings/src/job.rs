//! What an administrator has to do and takes a while: this program runs itself elevated
//! (`--job FILE WHAT ...`), which tells in a file how it goes, line by line. The page reads
//! the lines as they come, on its worker. A file beside it asks the other to stop.
//!
//! Also running the tools of Windows' that have no API (`sfc`, `bcdedit` and the like, always
//! by their full path), with what they print while they run.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use crow_win32::{codepage, elevated};

use crate::page::Note;

pub const ARGUMENT: &str = "--job";
/// Windows errors, as exit codes.
pub const WRONG: u32 = 87; // ERROR_INVALID_PARAMETER
pub const FAILED: u32 = 31; // ERROR_GEN_FAILURE
pub const STOPPED: u32 = 1223; // ERROR_CANCELLED

/// How often is looked whether there is something new, while a job runs.
const LOOK: Duration = Duration::from_millis(300);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// An argument as the program it is given to reads it back.
/// <https://learn.microsoft.com/en-us/cpp/c-language/parsing-c-command-line-arguments>
pub fn quote(arg: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                // Backslashes before a quote count twice, and it needs one of its own.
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

fn folder() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let dir = local.join("CrowShell").join("jobs");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn stop_file(told: &Path) -> PathBuf {
    told.with_extension("stop")
}

/// Reads the whole lines that were added to a file since the last time.
#[derive(Default)]
struct Follow {
    at: u64,
    rest: Vec<u8>,
}

impl Follow {
    fn read(&mut self, path: &Path, on: &mut dyn FnMut(&str)) {
        let Ok(mut f) = File::open(path) else { return };
        if f.seek(SeekFrom::Start(self.at)).is_err() {
            return;
        }
        let mut new = Vec::new();
        let Ok(n) = f.read_to_end(&mut new) else {
            return;
        };
        self.at += n as u64;
        self.rest.extend(new);
        while let Some(end) = self.rest.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.rest.drain(..=end).collect();
            on(String::from_utf8_lossy(&line).trim_end());
        }
    }
}

/// Does `what` as an administrator and hears what it tells. Blocks: worker threads only.
pub fn run(
    what: &str,
    args: &[&str],
    stop: &AtomicBool,
    mut on: impl FnMut(&str),
) -> crow_win32::Result<()> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let Some(dir) = folder() else {
        return elevated::error_of(FAILED);
    };
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let told = dir.join(format!("{}-{n}.txt", std::process::id()));
    let stopping = stop_file(&told);
    let _ = std::fs::remove_file(&told);
    let _ = std::fs::remove_file(&stopping);
    let mut line = format!("{ARGUMENT} {}", quote(&told.to_string_lossy()));
    for a in [what].iter().chain(args) {
        line.push(' ');
        line.push_str(&quote(a));
    }
    let (tx, rx) = channel();
    let thread = std::thread::Builder::new()
        .name("settings-job".into())
        .spawn(move || {
            let _com = crow_win32::com::init_sta();
            let _ = tx.send(elevated::this().and_then(|p| elevated::run(&p, &line)));
        });
    if thread.is_err() {
        return elevated::error_of(FAILED);
    }
    let mut follow = Follow::default();
    let end = loop {
        match rx.recv_timeout(LOOK) {
            Ok(end) => break end,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break Ok(FAILED),
        }
        if stop.load(Ordering::Relaxed) && !stopping.exists() {
            let _ = std::fs::write(&stopping, b"");
        }
        follow.read(&told, &mut on);
    };
    follow.read(&told, &mut on);
    let _ = std::fs::remove_file(&told);
    let _ = std::fs::remove_file(&stopping);
    end.and_then(elevated::error_of)
}

/// [`run`], for what is done at once and tells nothing.
pub fn quick(what: &str, args: &[&str]) -> crow_win32::Result<()> {
    run(what, args, &AtomicBool::new(false), |_| ())
}

/// What a page says of how a job ended.
pub fn note(r: crow_win32::Result<()>, good: &str, bad: &str) -> Note {
    Some(match r {
        Ok(()) => (good.into(), false),
        Err(e) if elevated::cancelled(&e) => ("Nothing was changed".into(), false),
        Err(e) => (format!("{bad}: {}", e.message()), true),
    })
}

// --- The elevated half ----------------------------------------------------------------------

/// Where an elevated job tells how it goes.
pub struct Teller {
    file: Option<File>,
    stop: PathBuf,
}

impl Teller {
    /// A file of its own in a folder of jobs: nothing that exists is written to.
    fn new(path: &Path) -> Option<Self> {
        if !path.parent()?.ends_with(r"CrowShell\jobs") {
            return None;
        }
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .ok()?;
        Some(Self {
            file: Some(file),
            stop: stop_file(path),
        })
    }

    /// Tells nobody.
    #[cfg(test)]
    pub fn nowhere() -> Self {
        Self {
            file: None,
            stop: PathBuf::new(),
        }
    }

    pub fn tell(&mut self, line: &str) {
        if let Some(f) = &mut self.file {
            let _ = writeln!(f, "{}", line.replace(['\r', '\n'], " "));
        }
    }

    pub fn stopped(&self) -> bool {
        self.stop.exists()
    }
}

/// `--job FILE WHAT ...`, run elevated: the exit code.
pub fn command(file: &str, args: &[String]) -> u32 {
    let Some(mut t) = Teller::new(Path::new(file)) else {
        return FAILED;
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some((what, args)) = args.split_first() else {
        return WRONG;
    };
    let _com = crow_win32::com::init_mta();
    crate::computer_page::job(what, args, &mut t)
        .or_else(|| crate::recovery_page::job(what, args, &mut t))
        .or_else(|| crate::trouble_page::job(what, args, &mut t))
        .or_else(|| crate::rating_page::job(what, args, &mut t))
        .unwrap_or(WRONG)
}

// --- Windows' tools --------------------------------------------------------------------------

/// What a console tool prints, as lines: its code page, or UTF-16 as `sfc` writes; a carriage
/// return, which only goes back to the line's start, ends a line too.
#[derive(Default)]
struct Printed {
    wide: Option<bool>,
    rest: Vec<u8>,
}

impl Printed {
    fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        self.rest.extend(bytes);
        if self.wide.is_none() && self.rest.len() >= 4 {
            // Every second byte of Western text in UTF-16 is 0.
            self.wide = Some(self.rest[1] == 0 && self.rest[3] == 0);
        }
        let size = if self.wide == Some(true) { 2 } else { 1 };
        let is_end = |u: &[u8]| matches!(u, [b'\r' | b'\n'] | [b'\r' | b'\n', 0]);
        let Some(last) = self.rest.chunks_exact(size).rposition(is_end) else {
            return Vec::new();
        };
        let all: Vec<u8> = self.rest.drain(..(last + 1) * size).collect();
        self.lines(&all)
    }

    fn lines(&self, bytes: &[u8]) -> Vec<String> {
        const CP_OEMCP: u32 = 1;
        let text = match self.wide {
            Some(true) => {
                let units: Vec<u16> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes(*b))
                    .collect();
                String::from_utf16_lossy(&units)
            }
            _ => codepage::decode(CP_OEMCP, bytes),
        };
        text.split(['\r', '\n'])
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect()
    }

    fn end(&mut self) -> Vec<String> {
        let rest = std::mem::take(&mut self.rest);
        self.lines(&rest)
    }
}

/// Runs a tool in System32 without a window: its exit code, `None` when it was stopped. `on`
/// hears each line it prints; answering false stops it.
pub fn tool(
    exe: &str,
    args: &str,
    mut on: impl FnMut(Option<&str>) -> bool,
) -> std::io::Result<Option<u32>> {
    let mut child = Command::new(elevated::system32(exe))
        .raw_arg(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let (tx, rx) = channel::<Vec<u8>>();
    let out = child.stdout.take();
    let reader = std::thread::Builder::new()
        .name("settings-tool".into())
        .spawn(move || {
            let Some(mut out) = out else { return };
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = out.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        })?;
    let mut printed = Printed::default();
    let mut go_on = true;
    while go_on {
        match rx.recv_timeout(LOOK) {
            Ok(bytes) => go_on = printed.feed(&bytes).iter().all(|l| on(Some(l))),
            Err(RecvTimeoutError::Timeout) => go_on = on(None),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    if !go_on {
        let _ = child.kill();
    }
    let code = child.wait()?;
    drop(rx);
    let _ = reader.join();
    if !go_on {
        return Ok(None);
    }
    for l in printed.end() {
        on(Some(&l));
    }
    Ok(Some(code.code().unwrap_or(1) as u32))
}

/// Runs a tool and gives back what it printed, and its exit code.
pub fn output(exe: &str, args: &str) -> std::io::Result<(Vec<String>, u32)> {
    let mut lines = Vec::new();
    let code = tool(exe, args, |l| {
        lines.extend(l.map(str::to_string));
        true
    })?;
    Ok((lines, code.unwrap_or(1)))
}

/// Runs a tool that only has to work: 0, or an error for an exit code.
pub fn done(exe: &str, args: &str) -> u32 {
    match elevated::quietly(&elevated::system32(exe), args) {
        Ok(0) => 0,
        Ok(_) => FAILED,
        Err(e) => elevated::code_of(&Err(e)),
    }
}

/// The last percentage in a line: "[==   12.5%  ]" is 12.5 (pure; unit tested).
pub fn percent(line: &str) -> Option<f32> {
    let end = line.rfind('%')?;
    let before = line[..end].trim_end();
    let start = before
        .rfind(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
        .map_or(0, |i| {
            i + before[i..].chars().next().map_or(1, char::len_utf8)
        });
    let n: f32 = before[start..].replace(',', ".").parse().ok()?;
    (0.0..=100.0).contains(&n).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_arguments() {
        assert_eq!(quote("a b"), r#""a b""#);
        assert_eq!(quote(r"C:\"), r#""C:\\""#);
        assert_eq!(quote(r"a\b"), r#""a\b""#);
        assert_eq!(quote(r#"a"b\"c"#), r#""a\"b\\\"c""#);
        assert_eq!(quote(""), r#""""#);
    }

    #[test]
    fn reads_percentages() {
        assert_eq!(percent("[===   20.0%      ] "), Some(20.0));
        assert_eq!(percent("Verification 5% complete."), Some(5.0));
        assert_eq!(percent("Stage: 80%; Total: 12%; ETA: 0:01"), Some(12.0));
        assert_eq!(
            percent("\u{DC}berpr\u{FC}fung 7 % abgeschlossen"),
            Some(7.0)
        );
        assert_eq!(percent("4,5%"), Some(4.5));
        assert_eq!(
            (percent("none"), percent("%"), percent("900%")),
            (None, None, None)
        );
    }

    #[test]
    fn reads_what_tools_print() {
        let mut p = Printed::default();
        assert!(p.feed(b"one").is_empty());
        assert_eq!(p.feed(b" line\r\ntwo\rthr"), ["one line", "two"]);
        assert_eq!(p.end(), ["thr"]);
        // As sfc writes, cut in the middle of a character.
        let wide: Vec<u8> = "Check 5%\r\r\nDone\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut p = Printed::default();
        let mut lines = p.feed(&wide[..7]);
        lines.extend(p.feed(&wide[7..]));
        assert_eq!(lines, ["Check 5%", "Done"]);
    }

    #[test]
    fn runs_a_tool() {
        let (lines, code) = output("where.exe", "where.exe").unwrap();
        assert_eq!(code, 0);
        assert!(lines[0].to_lowercase().ends_with(r"\where.exe"));
        // Stopped at its first line.
        assert_eq!(
            tool("where.exe", "where.exe", |l| l.is_none()).unwrap(),
            None
        );
    }

    #[test]
    fn follows_a_file() {
        let path = std::env::temp_dir().join(format!("crowshell-job-{}", std::process::id()));
        let mut lines = Vec::new();
        let mut f = Follow::default();
        std::fs::write(&path, "one\ntw").unwrap();
        f.read(&path, &mut |l| lines.push(l.to_string()));
        std::fs::write(&path, "one\ntwo\r\n").unwrap();
        f.read(&path, &mut |l| lines.push(l.to_string()));
        let _ = std::fs::remove_file(&path);
        assert_eq!(lines, ["one", "two"]);
        // Only in a folder of jobs, only a file that is new.
        assert!(Teller::new(&path).is_none() && !path.exists());
    }
}
