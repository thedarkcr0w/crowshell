//! Asking programs on this PC over HTTP. Only ever connects to 127.0.0.1.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

/// Longest answer read.
const LIMIT: u64 = 4 << 20;

/// Connects to a port on this PC, without the two seconds Windows tries a closed one for.
pub fn connect(port: u16) -> std::io::Result<TcpStream> {
    let at = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let s = TcpStream::connect_timeout(&at, Duration::from_millis(300))?;
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    Ok(s)
}

/// Sends a request and returns the answer's body, when it succeeded.
pub fn request(port: u16, method: &str, path: &str, body: &str) -> Result<String, String> {
    let mut s = connect(port).map_err(|e| e.to_string())?;
    s.write_all(text(port, method, path, body).as_bytes())
        .map_err(|e| e.to_string())?;
    let mut all = Vec::new();
    s.take(LIMIT)
        .read_to_end(&mut all)
        .map_err(|e| e.to_string())?;
    answer(&String::from_utf8_lossy(&all))
}

/// Version 1.0, so the answer ends with the connection and is never sent in chunks.
fn text(port: u16, method: &str, path: &str, body: &str) -> String {
    format!(
        "{method} {path} HTTP/1.0\r\nHost: localhost:{port}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn answer(all: &str) -> Result<String, String> {
    let (head, body) = all.split_once("\r\n\r\n").ok_or("no answer")?;
    let status = head.lines().next().unwrap_or_default();
    match status.split(' ').nth(1) {
        Some(code) if code.starts_with('2') => Ok(body.to_string()),
        _ => Err(format!("it answered: {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_text() {
        let t = text(14564, "POST", "/api/command", "{\"é\":1}");
        assert!(t.starts_with("POST /api/command HTTP/1.0\r\nHost: localhost:14564\r\n"));
        assert!(t.contains("Content-Length: 8\r\n"));
        assert!(t.ends_with("\r\n\r\n{\"é\":1}"));
    }

    #[test]
    fn answers() {
        assert_eq!(
            answer("HTTP/1.1 200 OK\r\nX: y\r\n\r\nhello").unwrap(),
            "hello"
        );
        assert!(answer("HTTP/1.1 404 Not Found\r\n\r\nhello").is_err());
        assert!(answer("junk").is_err());
    }
}
