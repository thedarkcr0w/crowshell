//! Asking a model's server over HTTP: one on this PC, or on another one of the network. What
//! comes is passed on as it comes; a question can be broken off at any time. Over https it
//! is Windows that asks (`crow_win32::http`). Blocks: worker threads only.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crow_win32::http::{self, Url};

/// A server, and what is needed to talk with it.
#[derive(Clone, Debug)]
pub struct Place {
    pub url: Url,
    pub key: Option<String>,
    /// It may be anywhere on the internet: the user said so.
    pub far: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Stopped,
    /// It answered with this number, and said something.
    Status(u16, String),
    /// In words.
    Said(String),
}

impl Failure {
    pub fn words(&self) -> String {
        match self {
            Failure::Stopped => "Stopped".into(),
            Failure::Status(401 | 403, _) => "it wants a key, or another one".into(),
            Failure::Status(404, _) => "it doesn't know how to chat".into(),
            Failure::Status(n, said) => match said.trim() {
                "" => format!("it says {n}"),
                t => format!("it says: {t}"),
            },
            Failure::Said(t) => t.clone(),
        }
    }
}

pub struct Question<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub body: &'a str,
    /// Longest silence.
    pub patience: Duration,
    /// Longest wait for the connection.
    pub connect: Duration,
}

impl<'a> Question<'a> {
    pub fn get(path: &'a str) -> Self {
        Self {
            method: "GET",
            path,
            body: "",
            patience: Duration::from_secs(5),
            connect: Duration::from_secs(3),
        }
    }
}

/// Whether an address is one of a home or office network, or this PC (pure; unit tested).
pub fn is_near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_private() || a.is_link_local() || a.is_loopback(),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => is_near(v4.into()),
            None => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
        },
    }
}

/// The addresses of a server.
pub fn resolve(u: &Url) -> Result<Vec<SocketAddr>, Failure> {
    let host = u.host.trim_start_matches('[').trim_end_matches(']');
    match (host, u.port).to_socket_addrs() {
        Ok(v) => Ok(v.collect()),
        Err(_) => Err(Failure::Said(format!(
            "no PC called {host} is known on this network"
        ))),
    }
}

/// All of its addresses are near.
pub fn all_near(u: &Url) -> Result<bool, Failure> {
    let v = resolve(u)?;
    Ok(!v.is_empty() && v.iter().all(|a| is_near(a.ip())))
}

/// Error texts are not read further than this.
const MOST_SAID: usize = 4096;

/// Asks, and passes on what is answered as it comes. `on` returns `false` to stop.
pub fn ask(
    p: &Place,
    q: &Question<'_>,
    stop: &AtomicBool,
    on: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<(), Failure> {
    let addresses = resolve(&p.url)?;
    // Looked at every time: a name may lead elsewhere tomorrow.
    if !p.far && !addresses.iter().all(|a| is_near(a.ip())) {
        return Err(Failure::Said("it is not on this network".into()));
    }
    let path = format!("{}{}", p.url.path.trim_end_matches('/'), q.path);
    match p.url.https {
        true => ask_windows(p, q, &path, stop, on),
        false => ask_plainly(p, q, &path, &addresses, stop, on),
    }
}

/// The same, all at once.
pub fn read(
    p: &Place,
    q: &Question<'_>,
    stop: &AtomicBool,
    most: usize,
) -> Result<String, Failure> {
    let mut all = Vec::new();
    let r = ask(p, q, stop, &mut |b| {
        all.extend_from_slice(b);
        all.len() <= most
    });
    match r {
        // Cut off: nothing to be read in it.
        Err(Failure::Stopped) if all.len() > most => {
            Err(Failure::Said("it says far too much".into()))
        }
        Err(e) => Err(e),
        Ok(()) => Ok(String::from_utf8_lossy(&all).into_owned()),
    }
}

fn ask_windows(
    p: &Place,
    q: &Question<'_>,
    path: &str,
    stop: &AtomicBool,
    on: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<(), Failure> {
    let mut headers = vec!["Content-Type: application/json".to_string()];
    if let Some(k) = &p.key {
        headers.push(format!("Authorization: Bearer {k}"));
    }
    let url = Url {
        path: path.into(),
        ..p.url.clone()
    };
    let mut status = 0;
    let mut said = Vec::new();
    let r = http::request(
        &http::Request {
            method: q.method,
            url: &url,
            headers: &headers,
            body: q.body.as_bytes(),
            patience: q.patience,
        },
        |h, b| {
            status = h.status;
            if b.is_empty() {
                return !stop.load(Ordering::Relaxed);
            }
            if !(200..300).contains(&status) {
                said.extend_from_slice(b);
                return said.len() < MOST_SAID;
            }
            !stop.load(Ordering::Relaxed) && on(b)
        },
    );
    match r {
        _ if status >= 300 => Err(Failure::Status(status, error_text(&said))),
        Ok(()) => Ok(()),
        Err(e) if http::stopped(&e) => Err(Failure::Stopped),
        Err(e) => Err(Failure::Said(http::words(&e))),
    }
}

/// What an error is about: servers say it in JSON.
fn error_text(said: &[u8]) -> String {
    let t = String::from_utf8_lossy(said);
    let t = t.trim();
    let inner = crate::json::Json::parse(t).and_then(|j| {
        let e = j.get("error")?.clone();
        let text = e.text().or_else(|| e.field("message"));
        text.map(String::from)
    });
    inner
        .unwrap_or_else(|| t.to_string())
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect()
}

fn ask_plainly(
    p: &Place,
    q: &Question<'_>,
    path: &str,
    addresses: &[SocketAddr],
    stop: &AtomicBool,
    on: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<(), Failure> {
    let said = |t: &str| Failure::Said(t.into());
    let mut why = said("it doesn't answer");
    let mut socket = None;
    for a in addresses {
        if stop.load(Ordering::Relaxed) {
            return Err(Failure::Stopped);
        }
        match TcpStream::connect_timeout(a, q.connect) {
            Ok(s) => {
                socket = Some(s);
                break;
            }
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
                why = said("that PC is there, but nothing answers at this port");
            }
            Err(_) => {}
        }
    }
    let mut s = socket.ok_or(why)?;
    let broke = |_| said("the connection broke off");
    s.set_nodelay(true).map_err(broke)?;
    s.set_write_timeout(Some(Duration::from_secs(10)))
        .map_err(broke)?;
    // Short, to notice that it should stop.
    s.set_read_timeout(Some(Duration::from_millis(100)))
        .map_err(broke)?;
    let mut head = format!(
        "{} {path} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\nAccept: */*\r\n",
        q.method, p.url.host, p.url.port
    );
    if let Some(k) = &p.key {
        head.push_str(&format!("Authorization: Bearer {k}\r\n"));
    }
    if !q.body.is_empty() {
        head.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            q.body.len()
        ));
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes()).map_err(broke)?;
    s.write_all(q.body.as_bytes()).map_err(broke)?;

    let mut answer = Answer::default();
    let mut error = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut last = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(Failure::Stopped);
        }
        let n = match s.read(&mut buf) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if last.elapsed() > q.patience {
                    return Err(said("it took too long to answer"));
                }
                continue;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(said("the connection broke off")),
        };
        last = Instant::now();
        if n == 0 {
            // The end, unless it said how much was to come.
            return match (answer.status, answer.whole()) {
                (None, _) => Err(said("what answers there is no web server")),
                (Some(_), false) => Err(said("the connection broke off")),
                (Some(200..300), true) => Ok(()),
                (Some(n), true) => Err(Failure::Status(n, error_text(&error))),
            };
        }
        let body = answer
            .feed(&buf[..n])
            .map_err(|()| said("what answers there is no web server"))?;
        let good = matches!(answer.status, Some(200..300));
        if !body.is_empty() {
            if good && !on(&body) {
                return Err(Failure::Stopped);
            }
            if !good && error.len() < MOST_SAID {
                error.extend_from_slice(&body);
            }
        }
        if answer.done {
            return match answer.status {
                Some(200..300) => Ok(()),
                n => Err(Failure::Status(n.unwrap_or(0), error_text(&error))),
            };
        }
    }
}

/// An answer as it comes: its status, and its body without the wrapping.
#[derive(Default)]
struct Answer {
    status: Option<u16>,
    /// What came and is not understood yet.
    rest: Vec<u8>,
    /// How much is to come.
    left: Option<u64>,
    chunks: bool,
    /// Between the end of a piece's data and the line break after it.
    after_piece: bool,
    done: bool,
}

const HEAD_MOST: usize = 64 * 1024;

impl Answer {
    /// Nothing is missing, if the connection ends now.
    fn whole(&self) -> bool {
        self.done || (!self.chunks && self.left.is_none())
    }

    fn line(&mut self) -> Option<String> {
        let at = self.rest.windows(2).position(|w| w == b"\r\n")?;
        let l = String::from_utf8_lossy(&self.rest[..at]).into_owned();
        self.rest.drain(..at + 2);
        Some(l)
    }

    fn head(&mut self) -> Result<bool, ()> {
        let Some(end) = self.rest.windows(4).position(|w| w == b"\r\n\r\n") else {
            return match self.rest.len() > HEAD_MOST {
                true => Err(()),
                false => Ok(false),
            };
        };
        let head = String::from_utf8_lossy(&self.rest[..end]).into_owned();
        self.rest.drain(..end + 4);
        let mut lines = head.lines();
        let first = lines.next().ok_or(())?;
        let status = first
            .strip_prefix("HTTP/1.")
            .and_then(|l| l.split(' ').nth(1))
            .and_then(|n| n.parse().ok())
            .ok_or(())?;
        for l in lines {
            let Some((k, v)) = l.split_once(':') else {
                continue;
            };
            match (k.trim().to_ascii_lowercase().as_str(), v.trim()) {
                ("transfer-encoding", v) if v.eq_ignore_ascii_case("chunked") => {
                    self.chunks = true;
                }
                ("content-length", v) => self.left = v.parse().ok(),
                _ => {}
            }
        }
        self.status = Some(status);
        if self.chunks {
            self.left = Some(0);
        }
        self.done = !self.chunks && self.left == Some(0);
        Ok(true)
    }

    /// Takes what came; returns what of the body is in it.
    fn feed(&mut self, data: &[u8]) -> Result<Vec<u8>, ()> {
        self.rest.extend_from_slice(data);
        if self.status.is_none() && !self.head()? {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        while !self.done && !self.rest.is_empty() {
            let Some(left) = self.left else {
                out.append(&mut self.rest);
                break;
            };
            if left > 0 {
                let n = (self.rest.len() as u64).min(left) as usize;
                out.extend(self.rest.drain(..n));
                self.left = Some(left - n as u64);
                self.after_piece = self.chunks;
                self.done = !self.chunks && left == n as u64;
                continue;
            }
            // A piece begins with how long it is, in hexadecimal.
            let Some(l) = self.line() else {
                break;
            };
            if std::mem::take(&mut self.after_piece) && l.is_empty() {
                continue;
            }
            let size = l.split(';').next().unwrap_or_default().trim();
            let size = u64::from_str_radix(size, 16).map_err(|_| ())?;
            self.left = Some(size);
            self.done = size == 0;
        }
        Ok(out)
    }
}

/// The events in what a server streams ("data: ..." lines).
#[derive(Default)]
pub struct Events {
    rest: Vec<u8>,
}

/// A line longer than this is nonsense.
const LINE_MOST: usize = 4 << 20;

impl Events {
    /// Takes what came; returns the events that are whole.
    pub fn feed(&mut self, data: &[u8]) -> Vec<String> {
        self.rest.extend_from_slice(data);
        let mut out = Vec::new();
        while let Some(at) = self.rest.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.rest.drain(..=at).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\r', '\n']);
            if let Some(d) = line.strip_prefix("data:") {
                out.push(d.trim_start().to_string());
            }
        }
        if self.rest.len() > LINE_MOST {
            self.rest.clear();
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A server on this PC that answers one question after the other with these, in pieces;
    /// what it was asked is noted.
    pub fn server(answers: Vec<Vec<String>>) -> (Place, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let notes = asked.clone();
        std::thread::spawn(move || {
            for pieces in answers {
                let Ok((mut s, _)) = l.accept() else { return };
                let mut got = Vec::new();
                let mut b = [0u8; 4096];
                loop {
                    let n = s.read(&mut b).unwrap_or(0);
                    got.extend_from_slice(&b[..n]);
                    let t = String::from_utf8_lossy(&got).into_owned();
                    let Some((head, body)) = t.split_once("\r\n\r\n") else {
                        if n == 0 {
                            break;
                        }
                        continue;
                    };
                    let want = head
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .map_or(0, |n| n.parse::<usize>().unwrap());
                    if body.len() >= want || n == 0 {
                        break;
                    }
                }
                notes
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&got).into_owned());
                for p in pieces {
                    let _ = s.write_all(p.as_bytes());
                    let _ = s.flush();
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        });
        let place = Place {
            url: Url::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
            key: Some("secret".into()),
            far: false,
        };
        (place, asked)
    }

    /// A whole answer.
    pub fn answer(status: &str, body: &str) -> Vec<String> {
        vec![format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )]
    }

    #[test]
    fn asks_and_reads() {
        let (p, asked) = server(vec![answer("200 OK", "hello"), answer("404 Nope", "{}")]);
        let stop = AtomicBool::new(false);
        let q = Question {
            method: "POST",
            body: "{\"é\":1}",
            ..Question::get("/v1/x")
        };
        assert_eq!(read(&p, &q, &stop, 100).unwrap(), "hello");
        assert_eq!(
            read(&p, &Question::get("/y"), &stop, 100),
            Err(Failure::Status(404, "{}".into()))
        );
        let asked = asked.lock().unwrap();
        assert!(asked[0].starts_with("POST /v1/x HTTP/1.1\r\n"));
        assert!(asked[0].contains("Authorization: Bearer secret\r\n"));
        assert!(asked[0].contains("Content-Length: 8\r\n"));
        assert!(asked[0].ends_with("{\"é\":1}"));
        assert!(asked[1].starts_with("GET /y "));
    }

    #[test]
    fn reads_pieces() {
        let pieces = [
            "HTTP/1.1 200 OK\r\nTransfer-Enc",
            "oding: chunked\r\n\r\n5\r\nhe",
            "llo\r",
            "\n6;x=y\r\n world\r\n0\r\n\r\n",
        ];
        let (p, _) = server(vec![pieces.map(String::from).to_vec()]);
        let stop = AtomicBool::new(false);
        let r = read(&p, &Question::get("/"), &stop, 100).unwrap();
        assert_eq!(r, "hello world");
        // One byte after the other.
        let mut a = Answer::default();
        let mut out = Vec::new();
        for b in pieces.concat().bytes() {
            out.extend(a.feed(&[b]).unwrap());
        }
        assert_eq!(out, b"hello world");
        assert!(a.done);
    }

    #[test]
    fn notices_what_is_wrong() {
        let stop = AtomicBool::new(false);
        let get = |p: &Place| read(p, &Question::get("/"), &stop, 100);
        let (p, _) = server(vec![
            vec!["SSH-2.0-OpenSSH\r\n\r\n".into()],
            vec!["HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhalf".into()],
            answer("500 Oh", r#"{"error":{"message":"out of memory"}}"#),
            answer("200 OK", &"x".repeat(1000)),
        ]);
        assert!(matches!(get(&p), Err(Failure::Said(_))));
        assert!(matches!(get(&p), Err(Failure::Said(_))));
        assert_eq!(
            get(&p).unwrap_err().words(),
            "it says: out of memory".to_string()
        );
        assert!(matches!(get(&p), Err(Failure::Said(_))));
        // It was told to stop, and one that is not near.
        stop.store(true, Ordering::Relaxed);
        let (p, _) = server(vec![answer("200 OK", "x")]);
        assert_eq!(get(&p), Err(Failure::Stopped));
        let far = Place {
            url: Url::parse("http://192.0.2.7:80").unwrap(),
            key: None,
            far: false,
        };
        assert_eq!(
            get(&far),
            Err(Failure::Said("it is not on this network".into()))
        );
    }

    #[test]
    fn near() {
        let near = |s: &str| is_near(s.parse().unwrap());
        for a in [
            "192.168.0.20",
            "10.1.2.3",
            "172.16.0.1",
            "169.254.3.4",
            "127.0.0.1",
            "::1",
            "fe80::1",
            "fd00::7",
            "::ffff:192.168.1.1",
        ] {
            assert!(near(a), "{a}");
        }
        for a in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "2001:db8::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(!near(a), "{a}");
        }
    }

    #[test]
    fn events() {
        let mut e = Events::default();
        assert!(e.feed(b": hi\r\n\r\ndata: {\"a\":\"\xc3").is_empty());
        assert_eq!(e.feed(b"\xa9\"}\r\n\r\nda"), ["{\"a\":\"é\"}"]);
        assert_eq!(e.feed(b"ta:x\nevent: y\ndata: [DONE]\n"), ["x", "[DONE]"]);
    }
}
