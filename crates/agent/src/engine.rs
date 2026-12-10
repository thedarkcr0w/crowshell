//! The program that runs a model on this PC: llama.cpp's `llama-server`, started for the
//! first question and ended when nobody asks any more. It has no window, only this PC can
//! talk to it (127.0.0.1, at a port that was free), and it wants a key made up for the
//! occasion. Blocks: worker threads only.
//!
//! <https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md>

use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crow_win32::child::{Child, secret};
use crow_win32::http::Url;
use crow_win32::hw::gpu::Nvml;

use crate::catalog::{self, Engine as Build, Model};
use crate::config::{self, Config};
use crate::hardware::Hardware;
use crate::install;
use crate::net::{self, Failure, Place, Question};

/// How long a large model may take to load from a slow drive.
const LONGEST: Duration = Duration::from_secs(300);

pub struct Engine {
    child: Child,
    pub place: Place,
    /// What it was started for.
    pub model: &'static Model,
    pub think: bool,
    /// How long a conversation it keeps in mind, tokens.
    context: u32,
}

/// What the program is started with (pure; unit tested).
fn arguments(model: &Path, port: u16, context: u32, on_card: bool, think: bool) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let mut add = |a: &[&str]| v.extend(a.iter().map(|s| s.to_string()));
    add(&["-m", &model.to_string_lossy()]);
    add(&["--host", "127.0.0.1", "--port", &port.to_string()]);
    add(&["-c", &context.to_string(), "-np", "1"]);
    // It may not look for anything on the internet, and offers nothing but the chat.
    add(&["--offline", "--no-ui", "--no-slots", "--jinja"]);
    // Earlier questions are kept in memory: not gigabytes of it.
    add(&["-cram", "512"]);
    match on_card {
        true => add(&["-ngl", "all"]),
        // As much of it as there is room for, and some left.
        false => add(&["--fit", "on", "--fit-target", "1536"]),
    }
    match think {
        true => add(&["--reasoning-budget", "2048"]),
        false => add(&["--reasoning", "off"]),
    }
    v
}

/// The last thing it said, when it ended before it was ready.
fn last_words(log: &Path, code: u32) -> String {
    let text = std::fs::read(log).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    if code == 0xC000_0135 {
        return "Microsoft's Visual C++ runtime is missing on this PC".into();
    }
    if text.contains("out of memory") || text.contains("failed to allocate") {
        return "there is not enough memory free. Close a game or another big program, or \
                use a smaller model"
            .into();
    }
    let said = text
        .lines()
        .rev()
        .find(|l| l.contains("error") || l.contains("failed"));
    match said {
        Some(l) => l.trim().chars().take(200).collect(),
        None => format!("it ended ({code:#x})"),
    }
}

/// What is free now of the memory of NVIDIA's largest card, bytes.
fn free_memory() -> Option<u64> {
    let n = Nvml::open()?;
    (0..n.cards().count())
        .filter_map(|i| n.read(i, false)?.memory)
        .max_by_key(|(_, all)| *all)
        .map(|(used, all)| all.saturating_sub(used))
}

impl Engine {
    /// Starts it with the model that is chosen, and waits until it is ready.
    pub fn start(c: &Config, stop: &AtomicBool) -> Result<Self, String> {
        let m = catalog::model(&c.model).ok_or("No model is installed yet")?;
        let path = install::installed(m, c).ok_or("The model is not there any more")?;
        let h = Hardware::read();
        let program = install::engine(Build::of(&h))
            .ok_or("The program that runs models is missing: install the model again")?;
        let fit = catalog::fit(m, &h)?;
        // What other programs have of the card now counts too: llama.cpp puts as much of the
        // model there as there is room for.
        let on_card = fit.on_card && free_memory().is_none_or(|b| fit.needs(m) <= b as f32 / 1e9);
        Self::with(&program, &path, m, (fit.context, on_card), c.think, stop)
    }

    fn with(
        program: &Path,
        path: &Path,
        model: &'static Model,
        (context, on_card): (u32, bool),
        think: bool,
        stop: &AtomicBool,
    ) -> Result<Self, String> {
        let odd = |e: std::io::Error| format!("It can't be started: {e}");
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").map_err(odd)?;
            l.local_addr().map_err(odd)?.port()
        };
        let key = secret();
        let args = arguments(path, port, context, on_card, think);
        let log = config::dir().join("engine.log");
        std::fs::create_dir_all(config::dir()).map_err(odd)?;
        // The key is not among the arguments, which others can read. What the user has set
        // for a llama.cpp of their own (LLAMA_ARG_HOST and the like) must not count here.
        let child = Child::start(program, &args, &[("LLAMA_API_KEY", &key)], "LLAMA_", &log)
            .map_err(odd)?;
        let mut e = Self {
            child,
            place: Place {
                url: Url {
                    https: false,
                    host: "127.0.0.1".into(),
                    port,
                    path: "/".into(),
                },
                key: Some(key),
                far: false,
            },
            model,
            think,
            context,
        };
        let began = Instant::now();
        let ready = Question {
            connect: Duration::from_millis(300),
            ..Question::get("/health")
        };
        loop {
            match net::read(&e.place, &ready, stop, 4096) {
                Ok(_) => return Ok(e),
                Err(Failure::Stopped) => return Err("Stopped".into()),
                // Not there yet, or still loading (503).
                Err(_) => {}
            }
            if let Some(code) = e.child.ended() {
                return Err(format!("It didn't start: {}", last_words(&log, code)));
            }
            if began.elapsed() > LONGEST {
                return Err("It took too long to start".into());
            }
            if stop.load(Ordering::Relaxed) {
                return Err("Stopped".into());
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    /// It still runs.
    pub fn alive(&mut self) -> bool {
        self.child.ended().is_none()
    }

    /// How much of a conversation fits besides its instructions, its tools and its answer,
    /// in characters.
    pub fn room(&self) -> usize {
        self.context.saturating_sub(4500).max(2000) as usize * 3
    }

    /// It is what the settings say.
    pub fn suits(&self, c: &Config) -> bool {
        self.model.id == c.model && self.think == c.think
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listens_only_here() {
        let a = arguments(Path::new("C:\\a b\\m.gguf"), 5000, 32_768, true, false);
        let after = |k: &str| {
            let i = a.iter().position(|x| x == k).unwrap();
            a[i + 1].as_str()
        };
        assert_eq!(after("--host"), "127.0.0.1");
        assert_eq!(after("-m"), "C:\\a b\\m.gguf");
        assert_eq!(after("-ngl"), "all");
        assert_eq!(after("--reasoning"), "off");
        assert!(a.iter().any(|x| x == "--offline"));
        // The key is nowhere to be seen, and it offers no tools of its own.
        assert!(!a.iter().any(|x| x.contains("key") || x.contains("tools")));
        let a = arguments(Path::new("m"), 1, 8192, false, true);
        assert!(!a.iter().any(|x| x == "-ngl"));
    }

    #[test]
    fn why_it_did_not_start() {
        let f = crate::download::tests::temp("log");
        std::fs::write(&f, "a\nload: failed to open m\nbye").unwrap();
        assert_eq!(last_words(&f, 1), "load: failed to open m");
        std::fs::write(&f, "CUDA error: out of memory").unwrap();
        assert!(last_words(&f, 1).contains("memory"));
        assert!(last_words(&f, 0xC000_0135).contains("Visual C++"));
        std::fs::write(&f, "").unwrap();
        assert_eq!(last_words(&f, 3), "it ended (0x3)");
        let _ = std::fs::remove_file(f);
    }
}
