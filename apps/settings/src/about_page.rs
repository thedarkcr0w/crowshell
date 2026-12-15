//! Settings > About: what CrowShell is, updating it from its GitHub releases (`updater`), who
//! makes it, where to say that something is wrong or to support it, and whose it is.
//!
//! GitHub is asked only when "Check for updates" is clicked, or once a day when the user turned
//! that on (and then by the dock: `crowshell-settings --check-updates`).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crow_config::Settings;
use crow_config::update::{self, Update};
use crow_win32::{Win, clock, shell};

use crate::page::{Armed, Group, Note, Row, Source, Tone, Worker, button, primary};
use crate::updater::{self, GitHub, Problem, Release, Said};

const AUTHOR: &str = "https://github.com/thedarkcr0w";
const CODE: &str = "https://github.com/thedarkcr0w/crowshell";
const ISSUES: &str = "https://github.com/thedarkcr0w/crowshell/issues";
const KO_FI: &str = "https://ko-fi.com/darkcr0w";
const LICENSE: &str = "https://creativecommons.org/licenses/by-nc-sa/4.0/";
/// What the buttons open, by their ids.
const PAGES: [&str; 5] = [AUTHOR, CODE, ISSUES, KO_FI, LICENSE];
const COPYRIGHT: &str = "Copyright © 2026 thedarkcr0w";

// The ids of the rest, after those of `PAGES`.
const CHECK: usize = 10;
const INSTALL: usize = 11;
const CANCEL: usize = 12;
const ANYWAY: usize = 13;
const DAILY: usize = 14;
const PRE: usize = 15;
const RELEASE: usize = 16;

/// What was found when GitHub was asked.
#[allow(clippy::large_enum_variant)] // there is one
enum Check {
    Never,
    Asking,
    Done(Result<Option<Release>, Problem>),
}

/// Downloading and installing.
enum Job {
    None,
    /// Bytes there, of how many, at how many a second.
    Getting(u64, u64, f64),
    Verifying,
    Unpacking,
    /// install.ps1 runs: its log.
    Installing(PathBuf),
    Failed(String),
}

pub struct AboutPage {
    prefs: Update,
    check: Check,
    job: Job,
    /// Set to stop the download.
    stop: Arc<AtomicBool>,
    armed: Armed,
    worker: Worker<Said>,
}

/// A button for one of [`PAGES`].
fn page(label: &str, page: &str) -> Vec<crate::page::Button> {
    let id = PAGES.iter().position(|p| *p == page).unwrap_or_default();
    vec![button(label, id)]
}

fn day((y, m, d): (u16, u16, u16)) -> String {
    String::from_utf16_lossy(&clock::date(y, m, d).date_short())
}

/// The folder this copy runs from is install.ps1's (else the update goes there all the same).
fn installed_here() -> bool {
    let (Ok(exe), Some(local)) = (std::env::current_exe(), std::env::var_os("LOCALAPPDATA")) else {
        return true;
    };
    let dir = PathBuf::from(local).join("Programs").join("CrowShell");
    exe.parent().is_some_and(|p| p.eq(&dir))
}

impl AboutPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            prefs: Update::load(),
            check: Check::Never,
            job: Job::None,
            stop: updater::stopper(),
            armed: Armed::default(),
            worker: Worker::new(win),
        };
        // The dock said a newer one is out (the user wants the daily check): its notes and
        // the button to install it are wanted at once. A snapshot asks nobody.
        let newer = update::found().is_some_and(|f| f > updater::installed());
        if win.is_some() && p.prefs.daily && newer {
            p.ask();
        }
        p
    }

    /// Asks GitHub, on the worker.
    fn ask(&mut self) {
        if matches!(self.check, Check::Asking) || self.busy_installing() {
            return;
        }
        self.check = Check::Asking;
        let pre = self.prefs.prereleases;
        self.worker.run(move |r| {
            let now = update::now();
            let found = updater::check(&GitHub, pre, now);
            updater::remember(&found, now);
            r.send(Said::Checked(Box::new(found)));
        });
    }

    fn busy_installing(&self) -> bool {
        matches!(
            self.job,
            Job::Getting(..) | Job::Verifying | Job::Unpacking | Job::Installing(_)
        )
    }

    fn found(&self) -> Option<&Release> {
        match &self.check {
            Check::Done(Ok(Some(r))) => Some(r),
            _ => None,
        }
    }

    fn install(&mut self, anyway: bool) {
        let Some(r) = self.found().cloned() else {
            return;
        };
        if self.busy_installing() {
            return;
        }
        self.stop = updater::stopper();
        let stop = self.stop.clone();
        let total = r.package.as_ref().map_or(0, |p| p.size);
        self.job = Job::Getting(0, total, 0.0);
        self.worker.then(move |reply| {
            updater::get_and_install(&GitHub, &r, anyway, &stop, &|s| reply.send(s));
        });
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for s in self.worker.take() {
            match s {
                Said::Checked(found) => self.check = Check::Done(*found),
                Said::Getting(n, of, speed) => self.job = Job::Getting(n, of, speed),
                Said::Verifying => self.job = Job::Verifying,
                Said::Unpacking => self.job = Job::Unpacking,
                Said::Installing(log) => self.job = Job::Installing(log),
                Said::Failed(why) => self.job = Job::Failed(why),
                Said::Stopped => {
                    self.job = Job::None;
                    note = Some(("The download stopped".into(), false));
                }
            }
        }
        note
    }

    /// Where it goes, said under the row that installs.
    fn whereto() -> String {
        match installed_here() {
            true => format!("Installs to {}", updater::INSTALL_DIR),
            false => format!(
                "This copy runs from elsewhere; updates go to {}",
                updater::INSTALL_DIR
            ),
        }
    }

    /// The row that says how it stands.
    fn status(&self) -> Row {
        let have = updater::installed();
        let name = |r: &Release| match r.prerelease {
            true => format!("CrowShell {} (pre-release)", r.version),
            false => format!("CrowShell {}", r.version),
        };
        let of = self.found().map(name).unwrap_or_else(|| "CrowShell".into());
        match &self.job {
            Job::Getting(n, total, speed) => {
                return Row::new(
                    '\u{E896}',
                    format!("Downloading {of}\u{2026}"),
                    updater::progress(*n, *total, *speed),
                )
                .with(vec![button("Cancel", CANCEL)]);
            }
            Job::Verifying => {
                return Row::new(
                    '\u{E896}',
                    "Checking the download\u{2026}",
                    "Its SHA-256 has to be the one GitHub gives",
                );
            }
            Job::Unpacking => return Row::new('\u{E896}', "Unpacking\u{2026}", of),
            Job::Installing(log) => {
                return Row::new(
                    '\u{E896}',
                    "Installing\u{2026} CrowShell restarts by itself",
                    "The dock goes away for a moment and comes back as the new version",
                )
                .tone(Tone::Warning)
                .detail(format!("What it does is written to {}", log.display()));
            }
            Job::Failed(why) => {
                return Row::new('\u{E783}', "The update wasn't installed", why.clone())
                    .tone(Tone::Danger)
                    .with(vec![
                        button("Check again", CHECK),
                        button("Try again", INSTALL),
                    ]);
            }
            Job::None => {}
        }
        let again = || button("Check again", CHECK);
        match &self.check {
            Check::Never => {
                let sub = match self.prefs.daily {
                    true => format!("You have CrowShell {have}. GitHub is asked once a day"),
                    false => {
                        format!("You have CrowShell {have}. GitHub is asked only when you click")
                    }
                };
                let row = Row::new('\u{E895}', "Check for updates", sub)
                    .with(vec![button("Check for updates", CHECK)]);
                match self.prefs.last_check {
                    0 => row,
                    t => row.detail(format!("Last checked {}", when(t))),
                }
            }
            Check::Asking => Row::new('\u{E895}', "Checking for updates\u{2026}", "Asking GitHub"),
            Check::Done(Err(Problem::NoReleases)) => Row::new(
                '\u{E946}',
                "No release to update from",
                Problem::NoReleases.words(0),
            )
            .with(vec![again()]),
            Check::Done(Err(p)) => Row::new(
                '\u{E783}',
                "Couldn't check for updates",
                p.words(update::now()),
            )
            .tone(Tone::Danger)
            .with(vec![again()]),
            Check::Done(Ok(None)) => Row::new(
                '\u{E930}',
                "You're up to date",
                format!("You have CrowShell {have}. GitHub has no release of it to update to yet"),
            )
            .tone(Tone::Good)
            .with(vec![again()]),
            Check::Done(Ok(Some(r))) => {
                let date = r.date.map(|d| format!("Released {}", day(d)));
                if r.version <= have {
                    let on = r.date.map(|d| format!(" ({})", day(d))).unwrap_or_default();
                    let sub = match r.version == have {
                        true => format!("You have CrowShell {have}, the newest release{on}"),
                        false => format!(
                            "You have CrowShell {have}; the newest release is {}{on}",
                            r.version
                        ),
                    };
                    let mut buttons = vec![again()];
                    if r.installable() {
                        buttons.push(self.armed.button("Install anyway", ANYWAY));
                    }
                    return Row::new('\u{E930}', "You're up to date", sub)
                        .tone(Tone::Good)
                        .with(buttons);
                }
                let wanted = format!("CrowShell-{}.zip", r.version);
                match (&r.package, r.checkable()) {
                    (None, _) => Row::new(
                        '\u{E7BA}',
                        format!("{} is out", name(r)),
                        format!("It has no {wanted} to install from: its page on GitHub has what there is"),
                    )
                    .tone(Tone::Warning)
                    .with(vec![again(), button("Release page", RELEASE)]),
                    (Some(_), false) => Row::new(
                        '\u{E7BA}',
                        format!("{} is out", name(r)),
                        "It has no SHA-256 to check the download with, so it isn't installed from here",
                    )
                    .tone(Tone::Warning)
                    .with(vec![again(), button("Release page", RELEASE)]),
                    (Some(p), true) => {
                        let mut sub = date.into_iter().collect::<Vec<_>>();
                        sub.push(updater::size(p.size));
                        sub.push(format!("you have {have}"));
                        Row::new('\u{E896}', format!("{} is available", name(r)), sub.join(" \u{B7} "))
                            .detail(Self::whereto())
                            .with(vec![again(), primary("Download and install", INSTALL)])
                    }
                }
            }
        }
    }

    fn update_group(&self) -> Group {
        let daily = match self.prefs.daily {
            true => {
                "The dock asks GitHub at most once a day and says so when there is a newer version"
            }
            false => "Off: CrowShell goes on the internet only when you click Check for updates",
        };
        let rows = vec![
            self.status(),
            Row::new('\u{E823}', "Check once a day", daily).switched(self.prefs.daily, DAILY),
            Row::new(
                '\u{E9D5}',
                "Pre-releases",
                "Also offer versions that are still being tried out",
            )
            .switched(self.prefs.prereleases, PRE),
        ];
        Group::new("Updates", rows).about(
            "From CrowShell's releases on GitHub. The download is checked before it is \
             installed, and your settings stay as they are.",
        )
    }

    /// What is new in the release found.
    fn notes(&self) -> Option<Group> {
        let r = self.found()?;
        let date = r.date.map(day).unwrap_or_default();
        let row =
            Row::new('\u{E8A5}', r.title.clone(), date).with(vec![button("Release page", RELEASE)]);
        let notes = match r.notes.is_empty() {
            true => "The release says nothing of what is new.".to_string(),
            false => r.notes.clone(),
        };
        Some(Group::new(format!("What's new in {}", r.version), vec![row]).about(notes))
    }

    /// Made-up states for snapshots (`CROWSHELL_SNAPSHOT_UPDATE`): nothing is asked or changed.
    pub fn demo(&mut self, state: &str) {
        use updater::Asset;
        let have = updater::installed();
        let newer = update::Version {
            minor: have.minor + 1,
            patch: 0,
            pre: Vec::new(),
            ..have.clone()
        };
        let package = |v: &update::Version| Asset {
            name: format!("CrowShell-{v}.zip"),
            url: format!("{}/download/v{v}/CrowShell-{v}.zip", updater::RELEASES),
            size: 14_820_000,
            digest: Some("0".repeat(64)),
        };
        let release = |v: update::Version| Release {
            tag: format!("v{v}"),
            title: format!("CrowShell {v}"),
            date: Some((2026, 12, 15)),
            notes: updater::plain(
                "## What's new\n- **Updates** from GitHub, in Settings > About\n- Files opens \
                 folders faster\n\n## Fixed\n- The dock's clock after sleep",
            ),
            page: format!("{}/tag/v{v}", updater::RELEASES),
            prerelease: false,
            package: Some(package(&v)),
            checksums: None,
            version: v,
        };
        self.prefs.last_check = update::now().saturating_sub(3 * 3600);
        let ok = |r| Check::Done(Ok(Some(r)));
        match state {
            "checking" => self.check = Check::Asking,
            "newer" => self.check = ok(release(newer.clone())),
            "current" => self.check = ok(release(have.clone())),
            "none" => self.check = Check::Done(Ok(None)),
            "private" => self.check = Check::Done(Err(Problem::NoReleases)),
            "limited" => {
                self.check = Check::Done(Err(Problem::Limited(Some(update::now() + 1500))))
            }
            "offline" => {
                let why = "its name isn't known: is this PC online?".into();
                self.check = Check::Done(Err(Problem::Offline(why)));
            }
            "noasset" | "nosum" => {
                let mut r = release(newer.clone());
                match (state, r.package.as_mut()) {
                    ("noasset", _) => r.package = None,
                    (_, Some(p)) => p.digest = None,
                    _ => {}
                }
                self.check = ok(r);
            }
            "downloading" => {
                self.check = ok(release(newer.clone()));
                self.job = Job::Getting(6_230_000, 14_820_000, 2_410_000.0);
            }
            "installing" => {
                self.check = ok(release(newer.clone()));
                let log = update::folder()
                    .unwrap_or_default()
                    .join(format!("install-{newer}.log"));
                self.job = Job::Installing(log);
            }
            "failed" => {
                self.check = ok(release(newer.clone()));
                let why = "The download is not what GitHub says it is, and was thrown away";
                self.job = Job::Failed(why.into());
            }
            "daily" => self.prefs.daily = true,
            _ => self.prefs.last_check = 0,
        }
    }
}

/// "15/12/2026 14:32".
fn when(t: u64) -> String {
    clock::from_unix(t).map_or_else(String::new, |l| {
        let date = String::from_utf16_lossy(&l.date_short());
        format!("{date} {}", String::from_utf16_lossy(&l.time_short()))
    })
}

impl Source for AboutPage {
    fn refresh(&mut self) {
        self.prefs = Update::load();
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    // What GitHub said is kept while other pages are looked at.
    fn busy(&self) -> bool {
        self.worker.busy() || self.busy_installing() || matches!(self.check, Check::Done(_))
    }

    fn window(&mut self, win: Win) {
        self.worker.set_window(win);
    }

    fn groups(&mut self) -> Vec<Group> {
        let file = Settings::path().map(|p| p.display().to_string());
        let build = if cfg!(debug_assertions) {
            "Debug"
        } else {
            "Release"
        };
        let mut groups = vec![
            Group::new(
                "",
                vec![
                    Row::new(
                        '\u{E946}',
                        format!("CrowShell {}", crow_config::CROWSHELL_VERSION),
                        "A native Rust desktop for Windows 11: dock, launcher, Files, Tasks, \
                         Settings",
                    )
                    .detail("No web runtime: every surface is Win32 + Direct2D")
                    .with(page("Source code", CODE)),
                    Row::new(
                        '\u{E8A5}',
                        "Settings file",
                        file.unwrap_or_else(|| "Unavailable".into()),
                    )
                    .detail(format!("{build} build")),
                ],
            ),
            self.update_group(),
        ];
        groups.extend(self.notes());
        groups.extend([
            Group::new(
                "Made by",
                vec![
                    Row::new('\u{E77B}', "thedarkcr0w", "Vladimir Čotrić")
                        .with(page("GitHub", AUTHOR)),
                    Row::new(
                        '\u{EBE8}',
                        "Report an issue",
                        "Something broken or missing? Say so on CrowShell's GitHub page",
                    )
                    .with(page("Report an issue", ISSUES)),
                    Row::new('\u{EB51}', "Support CrowShell", "ko-fi.com/darkcr0w")
                        .with(page("Ko-fi", KO_FI)),
                ],
            ),
            Group::new(
                "Copyright",
                vec![
                    Row::new(
                        '\u{E72E}',
                        COPYRIGHT,
                        "All rights reserved subject to the CC BY-NC-SA 4.0 license",
                    )
                    .with(page("License", LICENSE)),
                ],
            ),
        ]);
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            CHECK => {
                if matches!(self.job, Job::Failed(_)) {
                    self.job = Job::None;
                }
                self.ask();
            }
            INSTALL => self.install(false),
            ANYWAY => {
                if self.armed.click(id, win) {
                    self.install(true);
                }
            }
            CANCEL => self.stop.store(true, Ordering::Relaxed),
            DAILY | PRE => {
                let changed = Update::change(|u| match id {
                    DAILY => u.daily = !u.daily,
                    _ => u.prereleases = !u.prereleases,
                });
                match changed {
                    Ok(u) => self.prefs = u,
                    Err(e) => return Some((format!("It can't be saved: {e}"), true)),
                }
                // What counts changed: what was found is looked for again.
                if id == PRE && matches!(self.check, Check::Done(_)) {
                    self.ask();
                }
            }
            RELEASE => {
                let to = self
                    .found()
                    .map_or(updater::RELEASES.to_string(), |r| r.page.clone());
                let e = shell::open(&to).err()?;
                return Some((format!("Can't open it: {}", e.message()), true));
            }
            id => {
                let e = shell::open(PAGES.get(id)?).err()?;
                return Some((format!("Can't open it: {}", e.message()), true));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_button_opens_its_page() {
        let mut about = AboutPage::new(None);
        let groups = about.groups();
        let rows = groups.iter().flat_map(|g| &g.rows);
        let ids: Vec<usize> = rows.flat_map(|r| &r.buttons).map(|b| b.id).collect();
        let pages: Vec<&str> = ids.iter().filter_map(|i| PAGES.get(*i).copied()).collect();
        assert_eq!(pages, [CODE, AUTHOR, ISSUES, KO_FI, LICENSE]);
    }

    #[test]
    fn says_how_it_stands_in_each_state() {
        for (state, title) in [
            ("idle", "Check for updates"),
            ("checking", "Checking for updates\u{2026}"),
            ("current", "You're up to date"),
            ("none", "You're up to date"),
            ("private", "No release to update from"),
            ("limited", "Couldn't check for updates"),
            ("offline", "Couldn't check for updates"),
            ("downloading", "Downloading CrowShell"),
            (
                "installing",
                "Installing\u{2026} CrowShell restarts by itself",
            ),
            ("failed", "The update wasn't installed"),
        ] {
            let mut p = AboutPage::new(None);
            p.demo(state);
            let row = p.status();
            assert!(row.title.starts_with(title), "{state}: {}", row.title);
        }
        let mut p = AboutPage::new(None);
        p.demo("newer");
        let row = p.status();
        assert!(row.title.ends_with("is available"), "{}", row.title);
        assert!(row.buttons.iter().any(|b| b.id == INSTALL));
        assert!(p.notes().is_some());
        // Without the package or its SHA-256, nothing to install.
        for state in ["noasset", "nosum"] {
            let mut p = AboutPage::new(None);
            p.demo(state);
            let row = p.status();
            assert!(row.title.ends_with("is out"), "{state}: {}", row.title);
            assert!(!row.buttons.iter().any(|b| b.id == INSTALL));
        }
        // Up to date: only "Install anyway", which takes a second click.
        let mut p = AboutPage::new(None);
        p.demo("current");
        let row = p.status();
        assert!(row.buttons.iter().any(|b| b.id == ANYWAY));
        assert!(!row.buttons.iter().any(|b| b.id == INSTALL));
    }
}
