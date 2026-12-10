//! A made-up `llama-server`, for checks without a model: it wants the key it was given, looks
//! at the sound when it is asked anything, suggests a fix and says a few words.
//!
//! ```text
//! cargo build -p crow-agent --example fake-server
//! # as the engine: copy it to <CROWSHELL_AGENT_DIR>\engine\llama-...\llama-server.exe
//! # as another PC: fake-server --port 8080, then connect to 127.0.0.1:8080
//! ```

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use crow_agent::json::Json;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let after = |k: &str| {
        let i = args.iter().position(|a| a == k)?;
        args.get(i + 1).cloned()
    };
    let port: u16 = after("--port").and_then(|p| p.parse().ok()).unwrap_or(8080);
    let key = std::env::var("LLAMA_API_KEY").ok();
    eprintln!("fake: {args:?}");
    if after("-m").is_some_and(|m| m.contains("broken")) {
        eprintln!("load: failed to open the model");
        std::process::exit(1);
    }
    let l = TcpListener::bind(("127.0.0.1", port)).expect("the port is taken");
    let began = Instant::now();
    for s in l.incoming().flatten() {
        let key = key.clone();
        std::thread::spawn(move || answer(s, key, began));
    }
}

fn say(s: &mut TcpStream, status: &str, body: &str) {
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
}

fn answer(mut s: TcpStream, key: Option<String>, began: Instant) {
    let mut got = Vec::new();
    let mut buf = [0u8; 8192];
    let (head, body) = loop {
        let n = s.read(&mut buf).unwrap_or(0);
        got.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&got).into_owned();
        if let Some((h, b)) = text.split_once("\r\n\r\n") {
            let want = h
                .lines()
                .find_map(|l| l.strip_prefix("Content-Length: "))
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            if b.len() >= want {
                break (h.to_string(), b.to_string());
            }
        }
        if n == 0 {
            return;
        }
    };
    let path = head.split(' ').nth(1).unwrap_or_default().to_string();
    if path == "/health" {
        // It loads for a second.
        return match began.elapsed() < Duration::from_secs(1) {
            true => say(&mut s, "503 Loading", "{}"),
            false => say(&mut s, "200 OK", r#"{"status":"ok"}"#),
        };
    }
    if let Some(k) = key
        && !head.contains(&format!("Authorization: Bearer {k}"))
    {
        return say(&mut s, "401 Unauthorized", "{}");
    }
    if path == "/v1/models" {
        return say(
            &mut s,
            "200 OK",
            r#"{"data":[{"id":"fake-7b","owned_by":"llamacpp"}]}"#,
        );
    }
    let Some(j) = Json::parse(&body) else {
        return say(&mut s, "404 Not Found", "");
    };
    if j.get("stream") != Some(&Json::Bool(true)) {
        std::thread::sleep(Duration::from_millis(500));
        return say(&mut s, "200 OK", r#"{"usage":{"completion_tokens":30}}"#);
    }
    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
    let mut event = |delta: &str| -> bool {
        std::thread::sleep(Duration::from_millis(40));
        let t = format!("data: {{\"choices\":[{{\"delta\":{delta}}}]}}\n\n");
        write!(s, "{:x}\r\n{t}\r\n", t.len()).is_ok()
    };
    let last = j.get("messages").and_then(|m| m.list().last().cloned());
    let looked = last.as_ref().and_then(|m| m.field("role")) == Some("tool");
    if j.get("tools").is_some() && !looked {
        event(
            r#"{"tool_calls":[{"index":0,"id":"a1","type":"function","function":{"name":"sound","arguments":""}}]}"#,
        );
        event(
            r#"{"tool_calls":[{"index":1,"id":"a2","type":"function","function":{"name":"open_page","arguments":"{\"page\":"}}]}"#,
        );
        event(r#"{"tool_calls":[{"index":1,"function":{"arguments":"\"sound\"}"}}]}"#);
    } else {
        for w in "Your sound **is muted**:\n\n- the device plays\n- `Audiosrv` runs\n\nOpen the \
                  page and turn it on."
            .split_inclusive(' ')
        {
            let delta = crow_agent::json::object([("content", w.into())]).to_string();
            if !event(&delta) {
                eprintln!("fake: it was broken off");
                return;
            }
        }
    }
    let _ = s.write_all(b"e\r\ndata: [DONE]\n\n\r\n0\r\n\r\n");
}
