//! The PC helper: a language model that runs on this PC (or on another one at home) and
//! answers questions about this PC. Settings > Agents sets it up, `apps/agent` is the window
//! one talks to it in; both are made of this.
//!
//! - [`catalog`]: the models we know, and which of them suits a PC ([`hardware`]).
//! - [`install`]: downloading a model and the program that runs it ([`download`], [`zip`]), in
//!   a process of its own (`crowshell-agent --install <model>`) that goes on when Settings
//!   closes, and from where it was after a restart.
//! - [`engine`]: that program, llama.cpp's `llama-server`, while somebody asks: a child
//!   without a window that only this PC can talk to, with a key made up for the occasion.
//! - [`remote`]: models on other PCs of the network, which are found, tested and used.
//! - [`chat`]: the conversation, over the OpenAI-style API they all have ([`net`]).
//! - [`tools`]: what the model may look up (it only reads), and [`actions`]: the fixed list of
//!   things it may suggest, each of which waits for a click of the user's.
//!
//! What a model says is never acted upon by itself, and what tools find (names of programs
//! and windows, texts of events) is marked as data for it. Nothing runs while nobody asks.

#![forbid(unsafe_code)]

pub mod actions;
pub mod catalog;
pub mod chat;
pub mod config;
pub mod download;
pub mod engine;
pub mod hardware;
pub mod install;
pub mod json;
pub mod net;
pub mod remote;
pub mod tools;
pub mod zip;

/// The program one talks to the helper with, next to the others.
pub const PROGRAM: &str = "crowshell-agent.exe";

/// Its window's class.
pub const WINDOW: &str = "CrowShell.Agent";

/// There while the helper thinks (a named event).
pub const THINKING: &str = r"Local\CrowShell.Agent.Thinking";

/// The message that says what the user chose here changed, or what the helper does: posted
/// to the windows of Settings and of the helper.
pub fn changed() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ID.get_or_init(|| crow_win32::msg::register("CrowShell.Agent.Changed"))
}

/// Tells them.
pub fn tell() {
    for class in [WINDOW, "CrowShell.Settings"] {
        if let Some(h) = crow_win32::Hwnd::find_by_class(class) {
            h.post(changed(), 0, 0);
        }
    }
}

/// A size for people: "5.7 GB".
pub fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    match b {
        b if b >= 999.5e9 => format!("{:.1} TB", b / 1e12),
        b if b >= 99.5e9 => format!("{:.0} GB", b / 1e9),
        b if b >= 1e9 => format!("{:.1} GB", b / 1e9),
        b => format!("{:.0} MB", b / 1e6),
    }
}

/// How long, for people: "2 min", "1 h 5 min".
pub fn time_text(seconds: u64) -> String {
    match seconds {
        s if s < 60 => format!("{} s", s.max(1)),
        s if s < 3600 => format!("{} min", s.div_ceil(60)),
        s => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        assert_eq!(size_text(16_564_259_744), "16.6 GB");
        assert_eq!(size_text(426_314_199), "426 MB");
        assert_eq!(time_text(0), "1 s");
        assert_eq!(time_text(61), "2 min");
        assert_eq!(time_text(3900), "1 h 5 min");
    }
}
