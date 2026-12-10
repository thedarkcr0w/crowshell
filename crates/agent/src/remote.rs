//! Models on other PCs of the network: addresses as people type them, looking what answers
//! there, and finding servers. Blocks: worker threads only.
//!
//! Finding looks at this PC's own network only (its 254 neighbours at most, never public
//! addresses), only when the user clicks, and asks nothing but which models there are.

use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crow_win32::adapters;
use crow_win32::http::Url;

use crate::json::{Json, object};
use crate::net::{self, Failure, Place, Question};

/// Where servers usually listen: llama.cpp's llama-server (its new port, and the old one,
/// which is LocalAI's too), Ollama, LM Studio, vLLM, KoboldCpp, Jan.
pub const PORTS: [u16; 7] = [11434, 8080, 1234, 9931, 8000, 5001, 1337];

/// An address as it was typed, as "http://host:port"; without a port, one for each of the
/// usual ones (pure; unit tested).
pub fn addresses(typed: &str) -> Result<Vec<String>, String> {
    let wrong = || "Type an address such as 192.168.0.20:11434, or the name of a PC".to_string();
    let t = typed.trim().trim_end_matches('/');
    // What people copy from instructions.
    let t = t.strip_suffix("/v1").unwrap_or(t).trim_end_matches('/');
    let full = match t.contains("://") {
        true => t.to_string(),
        false => format!("http://{t}"),
    };
    let full = full.to_ascii_lowercase();
    let u = Url::parse(&full).ok_or_else(wrong)?;
    if u.path != "/" {
        return Err(wrong());
    }
    let scheme = if u.https { "https" } else { "http" };
    let after = full.split_once("://").map_or("", |p| p.1);
    let has_port = after
        .rsplit_once(':')
        .is_some_and(|(h, p)| p.parse::<u16>().is_ok() && (!h.contains(':') || h.ends_with(']')));
    Ok(match (has_port, u.https) {
        (true, _) => vec![format!("{scheme}://{}:{}", u.host, u.port)],
        (_, true) => vec![format!("https://{}:443", u.host)],
        _ => PORTS
            .iter()
            .map(|p| format!("http://{}:{p}", u.host))
            .collect(),
    })
}

/// What a server is called until the user calls it something else.
pub fn usual_name(address: &str) -> String {
    Url::parse(address).map_or_else(|| address.to_string(), |u| u.host)
}

/// What runs there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    LlamaCpp,
    Ollama,
    LmStudio,
    Vllm,
    KoboldCpp,
    Jan,
    LocalAi,
    Other,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::LlamaCpp => "llama.cpp",
            Kind::Ollama => "Ollama",
            Kind::LmStudio => "LM Studio",
            Kind::Vllm => "vLLM",
            Kind::KoboldCpp => "KoboldCpp",
            Kind::Jan => "Jan",
            Kind::LocalAi => "LocalAI",
            Kind::Other => "A model server",
        }
    }

    /// By whom a server says its models belong to, or else its port.
    fn of(owner: &str, port: u16) -> Self {
        match (owner, port) {
            ("llamacpp", _) => Kind::LlamaCpp,
            ("library", _) => Kind::Ollama,
            ("organization_owner", _) => Kind::LmStudio,
            ("vllm", _) => Kind::Vllm,
            ("koboldcpp", _) => Kind::KoboldCpp,
            ("localai", _) => Kind::LocalAi,
            (_, 11434) => Kind::Ollama,
            (_, 1234) => Kind::LmStudio,
            (_, 9931) => Kind::LlamaCpp,
            (_, 8000) => Kind::Vllm,
            (_, 5001) => Kind::KoboldCpp,
            (_, 1337) => Kind::Jan,
            _ => Kind::Other,
        }
    }
}

/// A server that answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// "http://host:port".
    pub address: String,
    pub kind: Kind,
    pub models: Vec<String>,
    /// It only talks to those who have a key.
    pub wants_key: bool,
}

impl Found {
    /// "Ollama with 3 models".
    pub fn words(&self) -> String {
        match (self.wants_key, self.models.len()) {
            (true, _) => format!("{}. It wants a key", self.kind.name()),
            (_, 0) => format!("{}, but there is no model on it yet", self.kind.name()),
            (_, 1) => format!("{} with {}", self.kind.name(), self.models[0]),
            (_, n) => format!("{} with {n} models", self.kind.name()),
        }
    }
}

/// Longest answer about models.
const MOST: usize = 2 << 20;

/// What is at a place, if it is a model's server.
pub fn identify(p: &Place, address: &str, stop: &AtomicBool) -> Result<Found, Failure> {
    let mut found = Found {
        address: address.into(),
        kind: Kind::of("", p.url.port),
        models: Vec::new(),
        wants_key: false,
    };
    let get = |path| net::read(p, &Question::get(path), stop, MOST);
    let no_server = || Failure::Said("what answers there is no model server".into());
    match get("/v1/models") {
        Err(Failure::Status(401 | 403, _)) => {
            found.wants_key = true;
            Ok(found)
        }
        Ok(t) => {
            let j = Json::parse(&t).ok_or_else(no_server)?;
            // An Ollama without models says null.
            let data = j.get("data").ok_or_else(no_server)?.list();
            found.models = data
                .iter()
                .filter_map(|m| m.field("id"))
                // Not for talking.
                .filter(|id| !id.contains("embed"))
                .map(|id| id.chars().filter(|c| !c.is_control()).take(120).collect())
                .take(60)
                .collect();
            let owner = data.first().and_then(|m| m.field("owned_by"));
            found.kind = Kind::of(owner.unwrap_or_default(), p.url.port);
            Ok(found)
        }
        Err(Failure::Status(..)) => {
            // An old Ollama.
            let t = get("/api/tags").map_err(|_| no_server())?;
            let j = Json::parse(&t).ok_or_else(no_server)?;
            let models = j.get("models").ok_or_else(no_server)?;
            found.kind = Kind::Ollama;
            found.models = models
                .list()
                .iter()
                .filter_map(|m| m.field("name").map(String::from))
                .collect();
            Ok(found)
        }
        Err(e) => Err(e),
    }
}

/// How fast a model there answers, in tokens a second: it is asked to count. `None` when it
/// doesn't say.
pub fn speed(p: &Place, model: &str, stop: &AtomicBool) -> Option<f32> {
    let ask = object([
        ("model", model.into()),
        (
            "messages",
            Json::List(vec![object([
                ("role", "user".into()),
                ("content", "Count from 1 to 30.".into()),
            ])]),
        ),
        ("max_tokens", Json::Number(64.0)),
        ("stream", false.into()),
    ])
    .to_string();
    let q = Question {
        method: "POST",
        path: "/v1/chat/completions",
        body: &ask,
        patience: Duration::from_secs(90), // it may have to load first
        connect: Duration::from_secs(3),
    };
    // The first time it may load the model: the second counts.
    net::read(p, &q, stop, MOST).ok()?;
    let began = Instant::now();
    let t = net::read(p, &q, stop, MOST).ok()?;
    let seconds = began.elapsed().as_secs_f32();
    let n = Json::parse(&t)?
        .get("usage")?
        .get("completion_tokens")?
        .number()?;
    (n >= 1.0).then_some(n as f32 / seconds.max(0.05))
}

/// The neighbours of an address in a network of so many bits (pure; unit tested): not more
/// than 253, and none where the address is not a private one.
fn neighbours(me: Ipv4Addr, bits: u8) -> Vec<Ipv4Addr> {
    if !me.is_private() || !(8..=30).contains(&bits) {
        return Vec::new();
    }
    let mask = u32::MAX << (32 - u32::from(bits.max(24)));
    let net = u32::from(me) & mask;
    (net + 1..net | !mask)
        .map(Ipv4Addr::from)
        .filter(|a| *a != me)
        .collect()
}

/// Where to look.
pub fn places() -> Vec<SocketAddr> {
    let mut hosts: Vec<Ipv4Addr> = Vec::new();
    let all = adapters::list();
    // Networks that programs make up inside this PC have no router.
    for a in all.iter().filter(|a| a.up && !a.gateways.is_empty()) {
        for (ip, bits, _) in &a.addresses {
            if let std::net::IpAddr::V4(ip) = ip {
                hosts.extend(neighbours(*ip, *bits));
            }
        }
    }
    hosts.sort_unstable();
    hosts.dedup();
    hosts.truncate(2 * 254);
    PORTS
        .iter()
        .flat_map(|p| hosts.iter().map(|h| SocketAddr::from((*h, *p))))
        .collect()
}

/// How many are tried at once.
const AT_ONCE: usize = 48;
/// A PC of the same network answers sooner.
const SOON: Duration = Duration::from_millis(300);

/// What finding says as it goes.
pub enum Step {
    /// So many of so many tried.
    At(usize, usize),
    Found(Found),
}

/// Looks for servers at these places, until told to stop.
pub fn find(at: &[SocketAddr], stop: &AtomicBool, on: &(dyn Fn(Step) + Sync)) {
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let saying = Mutex::new(());
    let say = |s: Step| {
        let _one = saying.lock();
        on(s);
    };
    std::thread::scope(|s| {
        for _ in 0..AT_ONCE.min(at.len()) {
            s.spawn(|| {
                loop {
                    let Some(a) = at.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        return;
                    };
                    if stop.load(Ordering::Relaxed) || !net::is_near(a.ip()) {
                        return;
                    }
                    if TcpStream::connect_timeout(a, SOON).is_ok() {
                        let address = format!("http://{a}");
                        if let Some(url) = Url::parse(&address) {
                            let p = Place {
                                url,
                                key: None,
                                far: false,
                            };
                            if let Ok(f) = identify(&p, &address, stop) {
                                say(Step::Found(f));
                            }
                        }
                    }
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if n % 25 == 0 || n == at.len() {
                        say(Step::At(n, at.len()));
                    }
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::tests::{answer, server};

    #[test]
    fn addresses_as_typed() {
        let one = |t| addresses(t).unwrap();
        assert_eq!(one("192.168.0.20:11434"), ["http://192.168.0.20:11434"]);
        assert_eq!(one(" http://Media-PC:8080/ "), ["http://media-pc:8080"]);
        assert_eq!(one("http://media-pc:8080/v1/"), ["http://media-pc:8080"]);
        assert_eq!(one("https://ai.example"), ["https://ai.example:443"]);
        assert_eq!(one("[fd00::7]:1234"), ["http://[fd00::7]:1234"]);
        let all = one("media-pc");
        assert_eq!(all.len(), PORTS.len());
        assert_eq!(all[0], "http://media-pc:11434");
        for bad in [
            "",
            "ftp://x",
            "a b",
            "http://x/y",
            "x:port",
            "http://u:p@h:1",
        ] {
            assert!(addresses(bad).is_err(), "{bad}");
        }
        assert_eq!(usual_name("http://media-pc:8080"), "media-pc");
    }

    #[test]
    fn only_neighbours() {
        let n = neighbours(Ipv4Addr::new(192, 168, 0, 20), 24);
        assert_eq!(n.len(), 253);
        assert_eq!(n[0], Ipv4Addr::new(192, 168, 0, 1));
        assert!(!n.contains(&Ipv4Addr::new(192, 168, 0, 20)));
        // A big network: only the part this PC is in.
        let n = neighbours(Ipv4Addr::new(10, 1, 2, 3), 8);
        assert_eq!(n.len(), 253);
        assert!(n.iter().all(|a| a.octets()[..3] == [10, 1, 2]));
        assert_eq!(neighbours(Ipv4Addr::new(192, 168, 0, 5), 30).len(), 1);
        // Public ones never.
        assert!(neighbours(Ipv4Addr::new(8, 8, 8, 8), 24).is_empty());
        assert!(neighbours(Ipv4Addr::new(100, 64, 0, 1), 24).is_empty());
    }

    fn look(p: &Place) -> Result<Found, Failure> {
        identify(p, "http://x:1", &AtomicBool::new(false))
    }

    #[test]
    fn says_what_answers() {
        let (p, _) = server(vec![
            answer(
                "200 OK",
                r#"{"object":"list","data":[{"id":"qwen3.5:9b","owned_by":"library"},
                    {"id":"nomic-embed-text","owned_by":"library"},{"id":"llama3.1"}]}"#,
            ),
            answer("401 Unauthorized", "{}"),
            answer("404 Not Found", ""),
            answer("200 OK", r#"{"models":[{"name":"llama3"}]}"#),
            answer("200 OK", "<html>My router</html>"),
            answer("200 OK", r#"{"data":null}"#),
        ]);
        let f = look(&p).unwrap();
        assert_eq!((f.kind, f.models.len()), (Kind::Ollama, 2));
        assert_eq!(f.words(), "Ollama with 2 models");
        let f = look(&p).unwrap();
        assert!(f.wants_key && f.words().contains("wants a key"));
        let f = look(&p).unwrap();
        assert_eq!((f.kind, f.models[0].as_str()), (Kind::Ollama, "llama3"));
        assert!(look(&p).is_err());
        assert!(look(&p).unwrap().words().contains("no model"));
    }

    #[test]
    fn finds_and_stops() {
        let models = answer("200 OK", r#"{"data":[{"id":"m","owned_by":"llamacpp"}]}"#);
        // Looking whether somebody is there is a connection of its own.
        let (p, _) = server(vec![vec![], models]);
        let at = SocketAddr::from(([127, 0, 0, 1], p.url.port));
        let found = Mutex::new(Vec::new());
        let stop = AtomicBool::new(false);
        find(&[at], &stop, &|s| {
            if let Step::Found(f) = s {
                found.lock().unwrap().push(f);
            }
        });
        let found = found.into_inner().unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, Kind::LlamaCpp);
        assert_eq!(found[0].address, format!("http://{at}"));
        // Nothing is asked outside, or once it should stop.
        stop.store(true, Ordering::Relaxed);
        find(&[at], &stop, &|_| panic!());
        let far = SocketAddr::from(([192, 0, 2, 1], 80));
        find(&[far], &AtomicBool::new(false), &|_| panic!());
    }

    #[test]
    fn measures_speed() {
        let a = answer("200 OK", r#"{"usage":{"completion_tokens":50}}"#);
        let (p, _) = server(vec![a.clone(), a]);
        let s = speed(&p, "m", &AtomicBool::new(false)).unwrap();
        assert!(s > 1.0);
        let (p, _) = server(vec![answer("200 OK", "{}"), answer("200 OK", "{}")]);
        assert_eq!(speed(&p, "m", &AtomicBool::new(false)), None);
    }
}
