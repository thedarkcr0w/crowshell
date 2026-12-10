//! Settings > Windows Update: the updates waiting, installing them with their progress, and
//! the update history, through the Windows Update Agent (`crow_win32::updates`).
//!
//! The history comes first (it is local and quick); the search for updates asks Windows Update
//! and can take a minute. Installing needs an administrator: this program runs itself elevated
//! for it (`--install-updates`) and tells how far it is in a file that this page reads.

use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use crow_win32::updates::{self, Done, Outcome, Past, Pending, Step};
use crow_win32::{Win, elevated, session};

use crate::page::{Armed, Group, Note, Row, Source, Tone, Worker, button, primary};

const HISTORY_MAX: i32 = 300;

const CHECK: usize = 1;
const INSTALL_ALL: usize = 2;
const RESTART: usize = 3;
/// Update `i`'s button.
const INSTALL: usize = 100;

enum Msg {
    History(Result<Vec<Past>, String>),
    Pending(Result<Vec<Pending>, String>),
    Progress(String),
    Installed(Option<Done>, Note),
}

pub struct UpdatePage {
    history: Option<Result<Vec<Past>, String>>,
    pending: Option<Result<Vec<Pending>, String>>,
    /// What is being installed, as it goes.
    progress: Option<String>,
    /// Windows has to restart for what was installed.
    restart: bool,
    armed: Armed,
    worker: Worker<Msg>,
}

/// The same update shows up many times (Defender's definitions several times a day, Store
/// app runtimes): keep the newest entry of each, versions aside.
fn collapse(history: Vec<Past>) -> Vec<Past> {
    let mut seen: Vec<String> = Vec::new();
    history
        .into_iter()
        .filter(|p| {
            let key = p
                .title
                .split(" (Version")
                .next()
                .unwrap_or(&p.title)
                .to_string();
            if seen.contains(&key) {
                return false;
            }
            seen.push(key);
            true
        })
        .collect()
}

fn size_text(b: u64) -> String {
    let mb = b as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{:.0} MB", mb.max(1.0))
    }
}

impl UpdatePage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            history: None,
            pending: None,
            progress: None,
            restart: false,
            armed: Armed::default(),
            worker: Worker::new(win),
        };
        // A snapshot does not wait for Windows Update.
        p.check(win.is_some());
        p
    }

    /// Reads the history, then searches for updates.
    fn check(&mut self, search: bool) {
        self.pending = None;
        self.worker.then(move |r| {
            let h = updates::history(HISTORY_MAX);
            r.send(Msg::History(h.map(collapse).map_err(|e| e.message())));
            if search {
                let p = updates::pending().map_err(|e| e.message());
                r.send(Msg::Pending(p));
            }
        });
    }

    fn list(&self) -> &[Pending] {
        match &self.pending {
            Some(Ok(v)) => v,
            _ => &[],
        }
    }

    fn install(&mut self, ids: Vec<String>) {
        if ids.is_empty() || self.progress.is_some() {
            return;
        }
        self.progress = Some("Waiting for Windows\u{2026}".into());
        self.worker.then(move |r| {
            if let Some(p) = progress_file() {
                let _ = std::fs::remove_file(p);
            }
            let (tx, rx) = channel();
            let args = format!("--install-updates {}", ids.join(","));
            let _ = std::thread::Builder::new()
                .name("settings-install".into())
                .spawn(move || {
                    let _com = crow_win32::com::init_sta();
                    let done = elevated::this().and_then(|p| elevated::run(&p, &args));
                    let _ = tx.send(done);
                });
            let mut last = String::new();
            let read = || progress_file().and_then(|p| std::fs::read_to_string(p).ok());
            let end = loop {
                match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(end) => break end,
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break Ok(31),
                }
                if let Some(now) = read().filter(|t| *t != last) {
                    last = now;
                    if let Some(text) = last.strip_prefix(STEP) {
                        r.send(Msg::Progress(text.to_string()));
                    }
                }
            };
            let done = read().as_deref().and_then(parse_done);
            r.send(match (end.and_then(elevated::error_of), done) {
                (Ok(()), Some(d)) => Msg::Installed(Some(d), Some(said(&d))),
                (Ok(()), None) => Msg::Installed(None, None),
                (Err(e), _) if elevated::cancelled(&e) => {
                    Msg::Installed(None, Some(("Nothing was installed".into(), false)))
                }
                (Err(e), d) => {
                    let text = format!("The updates were not installed: {}", e.message());
                    Msg::Installed(d, Some((text, true)))
                }
            });
            r.send(Msg::Pending(updates::pending().map_err(|e| e.message())));
            let h = updates::history(HISTORY_MAX);
            r.send(Msg::History(h.map(collapse).map_err(|e| e.message())));
        });
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::History(h) => self.history = Some(h),
                Msg::Pending(p) => self.pending = Some(p),
                Msg::Progress(t) => self.progress = Some(t),
                Msg::Installed(d, n) => {
                    self.progress = None;
                    self.restart |= d.is_some_and(|d| d.restart);
                    note = n;
                }
            }
        }
        note
    }

    fn top(&self) -> Row {
        let checking = self.pending.is_none() && self.worker.busy();
        if let Some(p) = &self.progress {
            let (title, sub) = p.split_once('\n').unwrap_or(("Installing updates", p));
            return Row::new('\u{E896}', title, sub)
                .tone(Tone::Warning)
                .detail("It goes on when Settings is closed. Leave the PC on");
        }
        if self.restart {
            let sub = "Windows finishes installing when it restarts";
            return Row::new('\u{E777}', "Restart to finish", sub)
                .tone(Tone::Warning)
                .with(vec![self.armed.button("Restart now", RESTART)]);
        }
        let again = button("Check again", CHECK);
        match &self.pending {
            None if checking => Row::new(
                '\u{E895}',
                "Checking for updates\u{2026}",
                "Asking Windows Update; this can take a minute",
            ),
            None => Row::new(
                '\u{E895}',
                "Windows Update",
                "Updates are looked for when the page opens",
            )
            .with(vec![button("Check", CHECK)]),
            Some(Err(e)) => Row::new('\u{E783}', "Couldn't check for updates", e.clone())
                .tone(Tone::Danger)
                .with(vec![again]),
            Some(Ok(v)) if v.is_empty() => {
                Row::new('\u{E930}', "You're up to date", "No updates are waiting")
                    .tone(Tone::Good)
                    .with(vec![again])
            }
            Some(Ok(v)) => {
                let s = if v.len() == 1 { "" } else { "s" };
                Row::new(
                    '\u{E7BA}',
                    format!("{} update{s} waiting", v.len()),
                    "Installing accepts Microsoft's terms for them",
                )
                .with(vec![again, primary("Install all", INSTALL_ALL)])
            }
        }
    }
}

fn said(d: &Done) -> (String, bool) {
    let n = |n: u32| match n {
        1 => "1 update".to_string(),
        n => format!("{n} updates"),
    };
    match (d.installed, d.failed) {
        (0, 0) => ("There was nothing left to install".into(), false),
        (i, 0) => (format!("{} installed", n(i)), false),
        (0, f) => (format!("{} could not be installed", n(f)), true),
        (i, f) => (
            format!("{} installed, {f} could not be installed", n(i)),
            true,
        ),
    }
}

impl Source for UpdatePage {
    fn woke(&mut self) -> Note {
        self.take()
    }

    // Asking Windows Update takes long: what it said is kept too.
    fn busy(&self) -> bool {
        self.progress.is_some() || self.pending.is_some() || self.worker.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let mut top = vec![self.top()];
        for (i, p) in self.list().iter().enumerate() {
            let mut sub: Vec<String> = p.kb.iter().cloned().collect();
            sub.extend(p.size.map(size_text));
            if p.downloaded {
                sub.push("downloaded".into());
            }
            let mut row = Row::new('\u{E896}', &p.title, sub.join(" \u{B7} "));
            if self.progress.is_none() {
                row = row.with(vec![button("Install", INSTALL + i)]);
            }
            top.push(row);
        }
        let history = match &self.history {
            None => vec![Row::new('\u{E81C}', "Reading\u{2026}", "")],
            Some(Err(e)) => vec![Row::new('\u{E783}', "It can't be read", e.clone())],
            Some(Ok(v)) if v.is_empty() => vec![Row::new('\u{E81C}', "Nothing yet", "")],
            Some(Ok(v)) => v.iter().map(history_row).collect(),
        };
        vec![Group::new("", top), Group::new("History", history)]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            CHECK => self.check(true),
            INSTALL_ALL => self.install(self.list().iter().map(|p| p.id.clone()).collect()),
            RESTART => {
                if self.armed.click(id, win) {
                    let e = session::restart().err()?;
                    return Some((format!("Can't restart: {}", e.message()), true));
                }
            }
            id => {
                let one = self.list().get(id.checked_sub(INSTALL)?)?.id.clone();
                self.install(vec![one]);
            }
        }
        None
    }
}

fn history_row(p: &Past) -> Row {
    let date = p
        .date
        .and_then(crow_win32::clock::from_file_time)
        .map(|t| String::from_utf16_lossy(&t.date_short()))
        .unwrap_or_default();
    let (glyph, result, tone) = match p.outcome {
        Outcome::Succeeded => ('\u{E73E}', "Installed", Tone::Plain),
        Outcome::Failed => ('\u{E711}', "Failed", Tone::Danger),
        Outcome::Cancelled => ('\u{E711}', "Cancelled", Tone::Plain),
        Outcome::Other => ('\u{E7BA}', "Finished with notes", Tone::Warning),
    };
    Row::new(glyph, &p.title, format!("{result} \u{B7} {date}")).tone(tone)
}

// --- Installing, elevated ---------------------------------------------------------------------

/// Before a step, and before how it ended, in the progress file.
const STEP: &str = "step ";
const DONE: &str = "done ";

fn progress_file() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join("update-progress"))
}

fn parse_done(text: &str) -> Option<Done> {
    let mut it = text.strip_prefix(DONE)?.split_whitespace();
    let mut next = || it.next()?.parse::<u32>().ok();
    Some(Done {
        installed: next()?,
        failed: next()?,
        restart: next()? != 0,
    })
}

fn done_text(d: &Done) -> String {
    format!("{DONE}{} {} {}", d.installed, d.failed, d.restart as u32)
}

fn step_text(s: &Step<'_>) -> String {
    match s {
        Step::Searching => format!("{STEP}Getting ready\nAsking Windows Update"),
        Step::Downloading(i, n, title) => format!("{STEP}Downloading {i} of {n}\n{title}"),
        Step::Installing(i, n, title) => format!("{STEP}Installing {i} of {n}\n{title}"),
    }
}

/// `--install-updates ID,ID`, run elevated: the exit code.
pub fn command(ids: &str) -> u32 {
    let ids: Vec<&str> = ids.split(',').collect();
    let hex = |c: char| c.is_ascii_hexdigit() || c == '-';
    if ids.iter().any(|i| i.len() != 36 || !i.chars().all(hex)) {
        return 87; // ERROR_INVALID_PARAMETER
    }
    let tell = |text: String| {
        if let Some(p) = progress_file() {
            let _ = std::fs::write(p, text);
        }
    };
    let _com = crow_win32::com::init_mta();
    let r = updates::install(&ids, |s| tell(step_text(&s)));
    if let Ok(d) = &r {
        tell(done_text(d));
    }
    elevated::code_of(&r.map(|_| ()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(t: &str) -> Past {
        Past {
            title: t.into(),
            date: None,
            outcome: Outcome::Succeeded,
        }
    }

    #[test]
    fn definition_updates_collapse_to_the_newest() {
        let h = vec![
            p(
                "Security Intelligence Update for Microsoft Defender Antivirus - KB2267602 (Version 1.2)",
            ),
            p("2026-12 Cumulative Update for Windows 11 (KB5040442)"),
            p("9NRZT3Q9R3DL-Microsoft.WindowsAppRuntime.2"),
            p("9NRZT3Q9R3DL-Microsoft.WindowsAppRuntime.2"),
            p(
                "Security Intelligence Update for Microsoft Defender Antivirus - KB2267602 (Version 1.1)",
            ),
        ];
        let c = collapse(h);
        assert_eq!(c.len(), 3);
        assert!(c[0].title.ends_with("1.2)"));
    }

    #[test]
    fn tells_how_far_it_is() {
        let d = Done {
            installed: 2,
            failed: 1,
            restart: true,
        };
        assert_eq!(parse_done(&done_text(&d)), Some(d));
        assert_eq!(parse_done("step x"), None);
        let s = step_text(&Step::Downloading(1, 3, "KB1"));
        assert_eq!(s.strip_prefix(STEP), Some("Downloading 1 of 3\nKB1"));
        // Only update ids are taken, before anything is searched.
        assert_eq!(command("not-an-id"), 87);
    }
}
