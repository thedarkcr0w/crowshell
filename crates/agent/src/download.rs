//! Downloading one file: it goes on from where it was, whatever came in between, and counts
//! only when its SHA-256 is the one we know. Blocks: worker threads only.

use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crow_win32::{fileinfo, http};

pub struct Item {
    pub url: String,
    pub to: PathBuf,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Downloading,
    /// Looking whether it is what it should be.
    Checking,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// It was told to stop; what is there stays for the next time.
    Stopped,
    Said(String),
}

/// What a file is called until it is whole.
pub fn part(to: &Path) -> PathBuf {
    let mut p = to.as_os_str().to_owned();
    p.push(".part");
    p.into()
}

/// How much of it is there.
pub fn have(i: &Item) -> u64 {
    let len = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    match len(&i.to) == i.size {
        true => i.size,
        false => len(&part(&i.to)).min(i.size),
    }
}

/// How often it tries again without getting anything.
const TRIES: u32 = 8;
/// The server is silent for longer: try again.
const PATIENCE: Duration = Duration::from_secs(30);

/// Whether "bytes 5-9/10" goes on from where we are, in a file of the size we know.
fn goes_on(range: &str, from: u64, size: u64) -> bool {
    let Some((start, total)) = range
        .trim()
        .strip_prefix("bytes ")
        .and_then(|r| r.split_once('/'))
    else {
        return false;
    };
    start.split('-').next().and_then(|s| s.parse().ok()) == Some(from)
        && (total == "*" || total.parse() == Ok(size))
}

/// Downloads it. `on` hears how many bytes are there (or checked) and says whether to go on.
/// `again` is the first wait before trying again, which doubles.
pub fn fetch(i: &Item, again: Duration, on: impl FnMut(Step, u64) -> bool) -> Result<(), Failure> {
    fetch_as("CrowShell", i, again, on)
}

/// [`fetch`], with `agent` as the `User-Agent` ([`http::request_as`]).
pub fn fetch_as(
    agent: &str,
    i: &Item,
    again: Duration,
    mut on: impl FnMut(Step, u64) -> bool,
) -> Result<(), Failure> {
    let said = |e: std::io::Error| Failure::Said(format!("It can't be saved: {e}"));
    if have(i) == i.size && i.to.exists() {
        return Ok(());
    }
    if let Some(d) = i.to.parent() {
        std::fs::create_dir_all(d).map_err(said)?;
    }
    let url = http::Url::parse(&i.url).ok_or(Failure::Said("Its address is wrong".into()))?;
    let part = part(&i.to);
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&part)
        .map_err(said)?;
    let mut tries = 0;
    loop {
        let mut at = file.seek(SeekFrom::End(0)).map_err(said)?;
        if at > i.size {
            file.set_len(0).map_err(said)?;
            at = file.seek(SeekFrom::Start(0)).map_err(said)?;
        }
        if at == i.size {
            break;
        }
        if !on(Step::Downloading, at) {
            return Err(Failure::Stopped);
        }
        let began = at;
        let range = [format!("Range: bytes={at}-")];
        let question = http::Request {
            method: "GET",
            url: &url,
            headers: &range[..usize::from(at > 0)],
            body: &[],
            patience: PATIENCE,
        };
        let mut status = 0;
        let mut whole = false; // it sends all of it again
        let mut wrong = false; // it sends something else
        let mut broken: Option<std::io::Error> = None;
        let r = http::request_as(agent, &question, |h, data| {
            if data.is_empty() {
                // The beginning of its answer.
                status = h.status;
                return match h.status {
                    206 => {
                        wrong = !h.range.as_deref().is_some_and(|r| goes_on(r, at, i.size));
                        !wrong
                    }
                    200 => {
                        whole = true;
                        wrong = h.length.is_some_and(|n| n != i.size);
                        !wrong
                    }
                    _ => false,
                };
            }
            if std::mem::take(&mut whole) {
                let emptied = file.set_len(0).and_then(|()| file.seek(SeekFrom::Start(0)));
                if let Err(e) = emptied {
                    broken = Some(e);
                    return false;
                }
                at = 0;
            }
            if at + data.len() as u64 > i.size {
                wrong = true;
                return false;
            }
            if let Err(e) = file.write_all(data) {
                broken = Some(e);
                return false;
            }
            at += data.len() as u64;
            on(Step::Downloading, at)
        });
        if let Some(e) = broken {
            return Err(said(e));
        }
        if wrong {
            return Err(Failure::Said(
                "The server has a different file now: CrowShell has to be updated".into(),
            ));
        }
        match status {
            404 | 410 => {
                return Err(Failure::Said("It isn't there any more".into()));
            }
            401 | 403 => {
                return Err(Failure::Said("The server doesn't give it away".into()));
            }
            416 => file.set_len(0).map_err(said)?, // more of it than there is
            _ => {}
        }
        let why = match r {
            Ok(()) => "the connection broke off".to_string(),
            Err(e) if http::stopped(&e) && matches!(status, 200 | 206) => {
                return Err(Failure::Stopped);
            }
            Err(_) if status >= 300 => format!("the server says {status}"),
            Err(e) => http::words(&e),
        };
        if at == i.size {
            continue;
        }
        // Getting anywhere is what counts.
        tries = if at > began { 1 } else { tries + 1 };
        if tries > TRIES {
            return Err(Failure::Said(format!("The download stopped: {why}")));
        }
        let mut left = again * (1 << tries.min(5));
        while !left.is_zero() {
            if !on(Step::Downloading, at) {
                return Err(Failure::Stopped);
            }
            let nap = left.min(Duration::from_millis(200));
            std::thread::sleep(nap);
            left -= nap;
        }
    }
    file.sync_all().map_err(said)?;
    drop(file);
    let on = std::cell::RefCell::new(on);
    let found = fileinfo::sha256(&part, |n| on.borrow_mut()(Step::Checking, n))
        .map_err(|e| Failure::Said(format!("It can't be read: {}", e.message())))?
        .ok_or(Failure::Stopped)?;
    if !found.eq_ignore_ascii_case(&i.sha256) {
        let _ = std::fs::remove_file(&part);
        return Err(Failure::Said(
            "What came is not what it should be, and was thrown away. Try again".into(),
        ));
    }
    std::fs::rename(&part, &i.to).map_err(said)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// How the made-up server behaves.
    #[derive(Clone, Copy, PartialEq)]
    pub enum Mood {
        Good,
        /// Hangs up after so many bytes of each answer.
        Breaks(usize),
        /// Doesn't know how to go on from the middle.
        Forgetful,
        Missing,
    }

    /// A server on this PC that has one file; the ranges it was asked for are noted.
    pub fn server(data: Vec<u8>, mood: Mood) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/file", l.local_addr().unwrap().port());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let notes = asked.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                    head.push(b[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let range = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Range: bytes="))
                    .map(|r| r.trim_end_matches('-').parse::<usize>().unwrap());
                notes.lock().unwrap().push(format!("{range:?}"));
                let from = range.filter(|_| mood != Mood::Forgetful).unwrap_or(0);
                let rest = &data[from.min(data.len())..];
                let line = match (mood, from) {
                    (Mood::Missing, _) => "404 Not Found\r\n".to_string(),
                    (_, 0) => "200 OK\r\n".to_string(),
                    _ => format!(
                        "206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\n",
                        data.len() - 1,
                        data.len()
                    ),
                };
                let n = if mood == Mood::Missing { 0 } else { rest.len() };
                let _ = write!(
                    s,
                    "HTTP/1.1 {line}Content-Length: {n}\r\nConnection: close\r\n\r\n"
                );
                let some = match mood {
                    Mood::Breaks(most) => &rest[..rest.len().min(most)],
                    _ => &rest[..n],
                };
                let _ = s.write_all(some);
            }
        });
        (url, asked)
    }

    pub fn sha(data: &[u8]) -> String {
        let f = temp("sha");
        std::fs::write(&f, data).unwrap();
        let s = fileinfo::sha256(&f, |_| true).unwrap().unwrap();
        let _ = std::fs::remove_file(f);
        s
    }

    pub fn temp(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let id = std::process::id();
        std::env::temp_dir().join(format!("crow-agent-{id}-{n}-{name}"))
    }

    fn bytes(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 % 251) as u8).collect()
    }

    const SOON: Duration = Duration::from_millis(1);

    fn item(url: String, data: &[u8]) -> Item {
        Item {
            url,
            to: temp("file"),
            size: data.len() as u64,
            sha256: sha(data),
        }
    }

    #[test]
    fn downloads_and_goes_on_after_breaks() {
        let data = bytes(1_000_000);
        let (url, asked) = server(data.clone(), Mood::Breaks(300_000));
        let i = item(url, &data);
        let mut steps = Vec::new();
        fetch(&i, SOON, |s, n| {
            steps.push((s, n));
            true
        })
        .unwrap();
        assert_eq!(std::fs::read(&i.to).unwrap(), data);
        assert!(!part(&i.to).exists());
        let asked = asked.lock().unwrap().clone();
        assert!(asked.len() >= 4, "{asked:?}");
        assert_eq!(asked[0], "None");
        assert!(asked[1].starts_with("Some("), "{asked:?}");
        assert_eq!(steps.last(), Some(&(Step::Checking, 1_000_000)));
        // It is there: nothing is asked again.
        fetch(&i, SOON, |_, _| true).unwrap();
        let _ = std::fs::remove_file(&i.to);
    }

    #[test]
    fn stops_and_resumes() {
        let data = bytes(3_000_000);
        let (url, asked) = server(data.clone(), Mood::Good);
        let i = item(url, &data);
        let r = fetch(&i, SOON, |_, n| n < 500_000);
        assert_eq!(r, Err(Failure::Stopped));
        let there = have(&i);
        assert!((500_000..3_000_000).contains(&there), "{there}");
        fetch(&i, SOON, |_, _| true).unwrap();
        assert_eq!(std::fs::read(&i.to).unwrap(), data);
        assert_eq!(asked.lock().unwrap()[1], format!("Some({there})"));
        let _ = std::fs::remove_file(&i.to);
    }

    #[test]
    fn begins_again_when_the_server_cannot_go_on() {
        let data = bytes(400_000);
        let (url, _) = server(data.clone(), Mood::Forgetful);
        let i = item(url, &data);
        std::fs::write(part(&i.to), &data[..1000]).unwrap();
        fetch(&i, SOON, |_, _| true).unwrap();
        assert_eq!(std::fs::read(&i.to).unwrap(), data);
        let _ = std::fs::remove_file(&i.to);
    }

    #[test]
    fn throws_away_what_is_wrong() {
        let data = bytes(100_000);
        let (url, _) = server(data.clone(), Mood::Good);
        let mut i = item(url.clone(), &data);
        i.sha256 = sha(b"something else");
        let Err(Failure::Said(why)) = fetch(&i, SOON, |_, _| true) else {
            panic!("took a wrong file");
        };
        assert!(why.contains("thrown away"), "{why}");
        assert!(!i.to.exists() && !part(&i.to).exists());
        // Of another size.
        i.size += 1;
        assert!(matches!(
            fetch(&i, SOON, |_, _| true),
            Err(Failure::Said(_))
        ));
        assert!(!i.to.exists());
        let _ = std::fs::remove_file(part(&i.to));
        let (url, _) = server(data.clone(), Mood::Missing);
        let i = item(url, &data);
        assert!(matches!(
            fetch(&i, SOON, |_, _| true),
            Err(Failure::Said(_))
        ));
        let _ = std::fs::remove_file(part(&i.to));
    }

    #[test]
    fn ranges() {
        assert!(goes_on("bytes 5-9/10", 5, 10));
        assert!(goes_on("bytes 5-9/*", 5, 10));
        assert!(!goes_on("bytes 0-9/10", 5, 10));
        assert!(!goes_on("bytes 5-9/11", 5, 10));
        assert!(!goes_on("5", 5, 10));
    }
}
