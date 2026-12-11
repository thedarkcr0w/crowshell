//! Settings > Gaming & graphics: which graphics card an app gets, Game Mode, how games are
//! shown, recording, and hardware-accelerated scheduling (`crow_win32::gaming`). Microsoft
//! explains what these do, but not the registry values behind them: they are the ones that
//! Windows' own pages write.

use std::path::Path;

use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::gaming::{self, AppChoice, Gpu, Scheduling, Switch};
use crow_win32::ownpage;
use crow_win32::{Win, session};

use crate::elevate;
use crate::owned;
use crate::page::{Armed, Group, Note, Row, Source, Tone, Worker, asks, button, choice};

const ADD: usize = 1;
const SCHEDULING: usize = 2;
const MOUSE: usize = 3;
const DISPLAY: usize = 4;
const POWER: usize = 5;
const RESTART: usize = 6;
/// Switch `i`.
const SWITCH: usize = 10;
/// App `i`: `APP + 10 * i` and what is chosen.
const APP: usize = 1000;
/// [`MORE_RECORDING`], then [`FILMS`].
const OWN: usize = 500;
const FULLSCREEN: usize = 5;
const FORGET: usize = 6;

struct Line {
    switch: Switch,
    glyph: char,
    title: &'static str,
    about: &'static str,
}

const fn line(switch: Switch, glyph: char, title: &'static str, about: &'static str) -> Line {
    Line {
        switch,
        glyph,
        title,
        about,
    }
}

const GAMES: [Line; 4] = [
    line(
        Switch::GameMode,
        '\u{E7FC}',
        "Game Mode",
        "While a game runs, updates wait and the background steps back",
    ),
    line(
        Switch::WindowedGames,
        '\u{E737}',
        "Better games in a window",
        "Less delay for older games that don't fill the screen; also lets them have Auto HDR",
    ),
    line(
        Switch::VariableRefresh,
        '\u{E895}',
        "Variable refresh rate for all games",
        "Also for those that don't ask for it. Needs a screen and card that can",
    ),
    line(
        Switch::AutoHdr,
        '\u{E706}',
        "Auto HDR",
        "Games made without HDR are shown in it, on an HDR screen",
    ),
];

const RECORDING: [Line; 3] = [
    line(
        Switch::Capture,
        '\u{E7C8}',
        "Clips and recordings",
        "Through Windows' Game Bar. Off costs a game nothing",
    ),
    line(
        Switch::Background,
        '\u{E81C}',
        "Record the last minutes all the time",
        "Costs speed in every game",
    ),
    line(
        Switch::ControllerButton,
        '\u{E7FC}',
        "The controller's button opens the Game Bar",
        "The big one in the middle",
    ),
];

/// How Windows' Game Bar records, and how Windows' apps play films.
const MORE_RECORDING: [owned::Switch; 4] = [
    owned::switch(
        ownpage::RECORD_FAST,
        '\u{E916}',
        "60 pictures a second",
        "Off: 30, and the files are smaller",
    ),
    owned::switch(
        ownpage::RECORD_POINTER,
        '\u{E962}',
        "Record the mouse pointer",
        "",
    ),
    owned::switch(
        ownpage::RECORD_SOUND,
        '\u{E767}',
        "Record the sound",
        "Of the game",
    ),
    owned::switch(
        ownpage::RECORD_VOICE,
        '\u{E720}',
        "Record your voice",
        "From the default microphone",
    ),
];
const FILMS: [owned::Switch; 2] = [
    owned::switch(
        ownpage::VIDEO_BETTER,
        '\u{E8B2}',
        "Better pictures in films",
        "The graphics card sharpens them, where an app lets Windows",
    ),
    owned::switch(
        ownpage::VIDEO_SMALL,
        '\u{E945}',
        "Smaller pictures from the internet",
        "Uses less data and battery",
    ),
];

enum Msg {
    /// A program was chosen, or not.
    Added(Option<String>),
    Scheduling(Result<(), Note>),
    Read(Vec<Scheduling>),
}

pub struct GamingPage {
    apps: Vec<AppChoice>,
    cards: Vec<Scheduling>,
    /// What scheduling was as the page opened.
    changed: bool,
    armed: Armed,
    worker: Worker<Msg>,
}

/// The name of a program, or of a packaged app.
fn app_name(app: &str) -> String {
    let file = Path::new(app);
    match file.is_absolute() {
        true => file
            .file_stem()
            .map_or_else(|| app.to_string(), |s| s.to_string_lossy().into_owned()),
        // "Maker.App_hash!Id"
        false => app.split('_').next().unwrap_or(app).to_string(),
    }
}

impl GamingPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            apps: gaming::apps(),
            cards: Vec::new(),
            changed: false,
            armed: Armed::default(),
            worker: Worker::new(win),
        };
        p.worker.run(|r| r.send(Msg::Read(gaming::scheduling())));
        p.take();
        p
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(v) => self.cards = v,
                Msg::Added(None) => {}
                Msg::Added(Some(app)) => {
                    // It has a line from now on.
                    note = done(gaming::set_gpu(&app, Gpu::Fast));
                    self.apps = gaming::apps();
                }
                Msg::Scheduling(Ok(())) => self.changed = true,
                Msg::Scheduling(Err(n)) => note = n,
            }
        }
        note
    }

    fn switch_rows(&self, lines: &[Line], first: usize) -> Vec<Row> {
        let row = |(i, l): (usize, &Line)| {
            let on = gaming::get(l.switch).unwrap_or(gaming::usual(l.switch));
            Row::new(l.glyph, l.title, l.about).switched(on, SWITCH + first + i)
        };
        lines.iter().enumerate().map(row).collect()
    }

    fn scheduling_rows(&self) -> Vec<Row> {
        let title = "Hardware-accelerated scheduling";
        let about = "The graphics card plans its own work; frame generation (DLSS 3) needs it";
        let chosen = gaming::scheduling_chosen();
        let able = self.cards.iter().any(|c| c.able);
        let now = self.cards.iter().any(|c| c.able && c.on);
        let row = match (able, self.cards.is_empty()) {
            (_, true) => Row::new('\u{E964}', title, "The graphics driver doesn't say"),
            (false, _) => Row::new('\u{E964}', title, "This graphics card or its driver can't"),
            (true, _) => {
                let names = self.cards.iter().filter(|c| c.able);
                let names: Vec<&str> = names.map(|c| c.card.as_str()).collect();
                let on = match self.changed {
                    true => chosen.unwrap_or(now),
                    false => now,
                };
                Row::new('\u{E964}', title, asks(about))
                    .detail(names.join(", "))
                    .switched(on, SCHEDULING)
            }
        };
        let mut rows = vec![row];
        if self.changed || chosen.is_some_and(|c| able && c != now) {
            rows.push(
                Row::new(
                    '\u{E777}',
                    "Restart to finish",
                    "Scheduling changes when Windows restarts",
                )
                .tone(Tone::Warning)
                .with(vec![self.armed.button("Restart now", RESTART)]),
            );
        }
        rows
    }

    fn app_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (i, a) in self.apps.iter().enumerate() {
            let id = APP + 10 * i;
            let file = Path::new(&a.app);
            let gone = file.is_absolute() && !file.is_file();
            let sub = match gone {
                true => format!("It is gone \u{B7} {}", a.app),
                false => a.app.clone(),
            };
            let mut buttons: Vec<_> = [
                (Gpu::Auto, "Windows decides"),
                (Gpu::Saving, "Saving"),
                (Gpu::Fast, "Fast"),
            ]
            .into_iter()
            .map(|(g, l)| choice(l, a.gpu == g, id + g as usize))
            .collect();
            if file.is_absolute() {
                let on = !a.fullscreen_optimizations;
                buttons.push(choice("Own fullscreen", on, id + FULLSCREEN));
            }
            buttons.push(button("Remove", id + FORGET));
            rows.push(
                Row::new('\u{ECAA}', app_name(&a.app), sub)
                    .icon((!gone && file.is_absolute()).then(|| a.app.clone()))
                    .with(buttons),
            );
        }
        rows.push(
            Row::new(
                '\u{E710}',
                "Add an app",
                "A game or program, to choose its graphics card",
            )
            .with(vec![button("Choose\u{2026}", ADD)]),
        );
        rows
    }
}

fn done(r: crow_win32::Result<()>) -> Note {
    r.err()
        .map(|e| (format!("Not changed: {}", e.message()), true))
}

impl Source for GamingPage {
    fn refresh(&mut self) {
        self.apps = gaming::apps();
        self.worker.run(|r| r.send(Msg::Read(gaming::scheduling())));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        let gpus = crow_win32::sysinfo::gpus();
        let cards: Vec<String> = gpus.into_iter().map(|g| g.name).collect();
        let about = match cards.len() {
            0 | 1 => "\"Saving\" and \"Fast\" mean the same on this PC, which has one graphics \
                      card. \"Own fullscreen\" keeps Windows from running a game that fills the \
                      screen in a window without borders."
                .to_string(),
            _ => format!(
                "This PC has {}. \"Own fullscreen\" keeps Windows from running a game that \
                 fills the screen in a window without borders.",
                cards.join(" and ")
            ),
        };
        let more = Row::new(
            '\u{E962}',
            "What else matters in games",
            "Mouse acceleration, the screen's refresh rate and HDR, the power plan",
        )
        .with(vec![
            button("Mouse", MOUSE),
            button("Display", DISPLAY),
            button("Power", POWER),
        ]);
        vec![
            Group::new("", self.switch_rows(&GAMES, 0)).about(
                "The same switches as in Windows' own pages about games. Games notice most of \
                 them when they start the next time.",
            ),
            Group::new("Graphics card", self.scheduling_rows()),
            Group::new("Apps", self.app_rows()).about(about),
            Group::new("Recording", {
                let mut rows = self.switch_rows(&RECORDING, GAMES.len());
                rows.extend(owned::rows(&MORE_RECORDING, OWN));
                rows
            })
            .about("The Game Bar is an app from the Store, which may need Explorer to open."),
            Group::new(
                "Films in Windows' apps",
                owned::rows(&FILMS, OWN + MORE_RECORDING.len()),
            ),
            Group::new("More", vec![more]),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            ADD => {
                let picker = Picker {
                    what: Pick::File,
                    title: "Choose a game or program".into(),
                    filters: vec![("Programs".into(), "*.exe".into())],
                    ..Default::default()
                };
                self.worker.then(move |r| {
                    let v = filesapp::pick(&picker).unwrap_or_default();
                    let one = v.first().map(|p| p.to_string_lossy().into_owned());
                    r.send(Msg::Added(one));
                });
            }
            SCHEDULING => {
                let now = match self.changed {
                    true => gaming::scheduling_chosen().unwrap_or(false),
                    false => self.cards.iter().any(|c| c.able && c.on),
                };
                self.worker.then(move |r| {
                    let to = if now { "off" } else { "on" };
                    let end = elevate::ask(&format!("scheduling {to}"), |_| ());
                    r.send(Msg::Scheduling(end));
                });
            }
            MOUSE => crate::go(win, crate::SEC_INPUT),
            DISPLAY => crate::go(win, crate::SEC_DISPLAY),
            POWER => crate::go(win, crate::SEC_POWER),
            RESTART => {
                if self.armed.click(id, win) {
                    let e = session::restart().err()?;
                    return Some((format!("Can't restart: {}", e.message()), true));
                }
            }
            OWN..APP => {
                let i = id - OWN;
                return owned::click(&MORE_RECORDING, i)
                    .or_else(|| owned::click(&FILMS, i - MORE_RECORDING.len()))?;
            }
            id if id >= APP => {
                let a = self.apps.get((id - APP) / 10)?.clone();
                let r = match (id - APP) % 10 {
                    0 => gaming::set_gpu(&a.app, Gpu::Auto),
                    1 => gaming::set_gpu(&a.app, Gpu::Saving),
                    2 => gaming::set_gpu(&a.app, Gpu::Fast),
                    FULLSCREEN => {
                        gaming::set_fullscreen_optimizations(&a.app, !a.fullscreen_optimizations)
                    }
                    _ => gaming::forget(&a.app),
                };
                self.apps = gaming::apps();
                return done(r);
            }
            id => {
                let l = GAMES
                    .iter()
                    .chain(&RECORDING)
                    .nth(id.checked_sub(SWITCH)?)?;
                let on = gaming::get(l.switch).unwrap_or(gaming::usual(l.switch));
                return done(gaming::set(l.switch, !on));
            }
        }
        None
    }
}

// --- As an administrator ---------------------------------------------------------------------

pub fn command(args: &[&str]) -> Result<(), String> {
    match args {
        [to @ ("on" | "off")] => gaming::set_scheduling(*to == "on").map_err(|e| e.message()),
        _ => Err("Settings doesn't know how to do that".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_have_names() {
        assert_eq!(app_name(r"C:\Games\A B\Game.exe"), "Game");
        assert_eq!(app_name("Maker.Game_hash!App"), "Maker.Game");
        assert!(GAMES.len() + RECORDING.len() < 100);
        assert!(command(&["maybe"]).is_err());
    }
}
