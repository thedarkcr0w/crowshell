//! Asking websites over HTTPS, through Windows' own client: what the PC helper downloads, and
//! helpers on other PCs that are asked over https. Plain http is refused, except to this PC
//! itself (tests). Windows checks the certificates, uses the proxy that is set, and follows
//! redirects, but never from https to http. Blocks: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winhttp/nf-winhttp-winhttpopen>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winhttp/nf-winhttp-winhttpopenrequest>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winhttp/nf-winhttp-winhttpquerydataavailable>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winhttp/nf-winhttp-winhttpreaddata>
//! - <https://learn.microsoft.com/en-us/windows/win32/winhttp/option-flags>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winhttp/nf-winhttp-winhttpqueryheaders>
//!   (`WINHTTP_QUERY_CUSTOM`: a header by its name)

use std::time::Duration;

use windows::Win32::Foundation::{ERROR_CANCELLED, ERROR_INVALID_PARAMETER};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_CONTENT_RANGE, WINHTTP_QUERY_CUSTOM,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::core::PCWSTR;

/// The parts of an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub https: bool,
    pub host: String,
    pub port: u16,
    /// With the query; begins with a slash.
    pub path: String,
}

impl Url {
    /// "https://host:port/path" (pure; unit tested).
    pub fn parse(s: &str) -> Option<Self> {
        let (https, rest) = match s.split_once("://")? {
            ("https", r) => (true, r),
            ("http", r) => (false, r),
            _ => return None,
        };
        let at = rest.find('/').unwrap_or(rest.len());
        let (host, path) = rest.split_at(at);
        let usual = if https { 443 } else { 80 };
        let (host, port) = match host.rsplit_once(':') {
            // An IPv6 address has colons of its own, and brackets around it.
            Some((h, p)) if !h.contains(':') || h.ends_with(']') => (h, p.parse().ok()?),
            _ => (host, usual),
        };
        let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
        let fine = match bare {
            Some(v6) => v6.parse::<std::net::Ipv6Addr>().is_ok(),
            None => host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-._".contains(c)),
        };
        if host.is_empty() || !fine || path.contains(|c: char| c.is_control() || c == ' ') {
            return None;
        }
        Some(Self {
            https,
            host: host.to_string(),
            port,
            path: if path.is_empty() { "/" } else { path }.to_string(),
        })
    }

    /// It is this PC itself.
    pub fn is_this_pc(&self) -> bool {
        matches!(self.host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
    }
}

/// What a server answered with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    pub length: Option<u64>,
    /// "bytes 100-199/200".
    pub range: Option<String>,
    /// How many questions the server still takes (`X-RateLimit-Remaining`, as GitHub says).
    pub limit_left: Option<u64>,
    /// When it takes more again, seconds since 1970 (`X-RateLimit-Reset`).
    pub limit_reset: Option<u64>,
    /// Seconds to wait before asking again (`Retry-After`, when it is a number).
    pub retry_after: Option<u64>,
}

/// A question to a server.
pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a Url,
    /// "Name: value" each.
    pub headers: &'a [String],
    pub body: &'a [u8],
    /// Longest silence.
    pub patience: Duration,
}

struct Handle(*mut core::ffi::c_void);

impl Handle {
    fn new(h: *mut core::ffi::c_void) -> crate::Result<Self> {
        match h.is_null() {
            true => Err(crate::Error::from_thread()),
            false => Ok(Self(h)),
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a WinHTTP handle of ours, closed once; what hangs on it was closed before
        // (the owners drop them in that order).
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// The text of a header; `name` for [`WINHTTP_QUERY_CUSTOM`].
fn header(request: &Handle, which: u32, name: Option<&str>) -> Option<String> {
    let mut buf = [0u16; 128];
    let mut len = size_of_val(&buf) as u32;
    let name = name.map(crate::wide);
    let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
    // SAFETY: a request that was answered; `buf` holds `len` bytes; the name, when there is
    // one, is NUL-terminated and outlives the call; no index is needed.
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            which,
            name,
            Some(buf.as_mut_ptr().cast()),
            &mut len,
            core::ptr::null_mut(),
        )
    }
    .ok()?;
    let n = (len as usize / 2).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// Asks; `on` hears what the server begins its answer with (and no data yet), and then the
/// data as it comes. It says `false` to stop, which fails with [`stopped`].
pub fn request(r: &Request<'_>, on: impl FnMut(&Head, &[u8]) -> bool) -> crate::Result<()> {
    request_as("CrowShell", r, on)
}

/// [`request`], with `agent` as the `User-Agent` (a program's name, never anything of the
/// user's).
pub fn request_as(
    agent: &str,
    r: &Request<'_>,
    mut on: impl FnMut(&Head, &[u8]) -> bool,
) -> crate::Result<()> {
    if !r.url.https && !r.url.is_this_pc() {
        return Err(ERROR_INVALID_PARAMETER.to_hresult().into());
    }
    let ms = i32::try_from(r.patience.as_millis()).unwrap_or(i32::MAX);
    let agent = crate::wide(agent);
    // SAFETY: plain creation with a NUL-terminated name; the handle is checked and owned.
    let session = Handle::new(unsafe {
        WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    })?;
    // SAFETY: a live session.
    unsafe { WinHttpSetTimeouts(session.0, 15_000, 15_000, ms, ms)? };
    let host = crate::wide(&r.url.host);
    // SAFETY: a live session and a NUL-terminated name.
    let connection =
        Handle::new(unsafe { WinHttpConnect(session.0, PCWSTR(host.as_ptr()), r.url.port, 0) })?;
    let (verb, path) = (crate::wide(r.method), crate::wide(&r.url.path));
    let flags = match r.url.https {
        true => WINHTTP_FLAG_SECURE,
        false => WINHTTP_OPEN_REQUEST_FLAGS(0),
    };
    // SAFETY: a live connection and NUL-terminated texts; no list of accepted types.
    let request = Handle::new(unsafe {
        WinHttpOpenRequest(
            connection.0,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            core::ptr::null(),
            flags,
        )
    })?;
    let headers: Vec<u16> = r.headers.join("\r\n").encode_utf16().collect();
    let body = (!r.body.is_empty()).then_some(r.body.as_ptr().cast());
    let n = r.body.len() as u32;
    // SAFETY: a live request; the headers and the body outlive the call, and the receiving
    // below, which still sends the body after a redirect.
    unsafe {
        let h = (!headers.is_empty()).then_some(&headers[..]);
        WinHttpSendRequest(request.0, h, body, n, n, 0)?;
        WinHttpReceiveResponse(request.0, core::ptr::null_mut())?;
    }
    let number =
        |which, name| header(&request, which, name).and_then(|t| t.trim().parse::<u64>().ok());
    let named = |name| number(WINHTTP_QUERY_CUSTOM, Some(name));
    let answer = Head {
        status: number(WINHTTP_QUERY_STATUS_CODE, None).unwrap_or(0) as u16,
        length: number(WINHTTP_QUERY_CONTENT_LENGTH, None),
        range: header(&request, WINHTTP_QUERY_CONTENT_RANGE, None),
        limit_left: named("X-RateLimit-Remaining"),
        limit_reset: named("X-RateLimit-Reset"),
        retry_after: named("Retry-After"),
    };
    let halt = || Err(ERROR_CANCELLED.to_hresult().into());
    if !on(&answer, &[]) {
        return halt();
    }
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let (mut there, mut got) = (0u32, 0u32);
        // SAFETY: an answered request; out-pointers to locals; `buf` holds what is asked for.
        unsafe {
            WinHttpQueryDataAvailable(request.0, &mut there)?;
            if there == 0 {
                return Ok(());
            }
            let n = there.min(buf.len() as u32);
            WinHttpReadData(request.0, buf.as_mut_ptr().cast(), n, &mut got)?;
        }
        if got == 0 {
            return Ok(());
        }
        if !on(&answer, &buf[..got as usize]) {
            return halt();
        }
    }
}

/// It failed because it was told to stop.
pub fn stopped(e: &crate::Error) -> bool {
    e.code() == ERROR_CANCELLED.to_hresult()
}

/// What went wrong, in words.
/// <https://learn.microsoft.com/en-us/windows/win32/winhttp/error-messages>
pub fn words(e: &crate::Error) -> String {
    match e.code().0 as u32 & 0xFFFF {
        12002 => "it took too long to answer".into(),
        12007 => "its name isn't known: is this PC online?".into(),
        12029..=12031 => "the connection broke off".into(),
        12037 | 12038 | 12045 | 12057 | 12175 => "its certificate is not right".into(),
        n => match e.message() {
            m if m.trim().is_empty() => format!("error {n}"),
            m => m,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let u = Url::parse("https://huggingface.co/a/b?c=1").unwrap();
        assert_eq!((u.https, u.port), (true, 443));
        assert_eq!(
            (u.host.as_str(), u.path.as_str()),
            ("huggingface.co", "/a/b?c=1")
        );
        let u = Url::parse("http://127.0.0.1:8080").unwrap();
        assert_eq!((u.port, u.path.as_str()), (8080, "/"));
        assert!(u.is_this_pc());
        let u = Url::parse("http://[::1]:80/x").unwrap();
        assert_eq!(u.host, "[::1]");
        assert_eq!(Url::parse("http://[fe80::1]/x").unwrap().port, 80);
        for bad in [
            "ftp://x/",
            "x",
            "http:///a",
            "https://a b/",
            "https://u@h/",
            "http://h:x/",
            "http://h/a\r\nb",
        ] {
            assert_eq!(Url::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_https_leaves_the_pc() {
        let url = Url::parse("http://192.0.2.1/").unwrap();
        let r = Request {
            method: "GET",
            url: &url,
            headers: &[],
            body: &[],
            patience: Duration::from_secs(1),
        };
        assert!(request(&r, |_, _| true).is_err());
    }

    /// A made-up server on this PC that says GitHub's limit is reached.
    #[test]
    fn hears_the_limits_and_says_who_asks() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/x", l.local_addr().unwrap().port());
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut head = Vec::new();
            let mut b = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                head.push(b[0]);
            }
            let _ = s.write_all(
                b"HTTP/1.1 403 Forbidden\r\nX-RateLimit-Remaining: 0\r\n\
                  X-RateLimit-Reset: 1765800000\r\nRetry-After: 60\r\n\
                  Content-Length: 2\r\nConnection: close\r\n\r\n{}",
            );
            String::from_utf8_lossy(&head).into_owned()
        });
        let url = Url::parse(&url).unwrap();
        let r = Request {
            method: "GET",
            url: &url,
            headers: &["Accept: application/json".into()],
            body: &[],
            patience: Duration::from_secs(5),
        };
        let (mut head, mut body) = (Head::default(), Vec::new());
        request_as("CrowShell-Updater", &r, |h, data| {
            head = h.clone();
            body.extend_from_slice(data);
            true
        })
        .unwrap();
        assert_eq!(head.status, 403);
        assert_eq!(head.limit_left, Some(0));
        assert_eq!(head.limit_reset, Some(1_765_800_000));
        assert_eq!(head.retry_after, Some(60));
        assert_eq!(body, b"{}");
        let asked = server.join().unwrap();
        assert!(
            asked.contains("User-Agent: CrowShell-Updater\r\n"),
            "{asked}"
        );
        assert!(asked.contains("Accept: application/json"), "{asked}");
    }
}
