//! Settings > Screen saver: CrowShell's own (`crowshell-saver`), Windows' or none; after how
//! long, the password when coming back, how CrowShell's look, and a preview.

use std::path::PathBuf;
use std::process::Command;

use crow_config::saver::{STYLES, Saver};
use crow_win32::Win;
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::screensaver::{self, State};

use crate::page::{
    Act, Button, Form, Group, Note, Row, Source, Typed, Worker, button, choice, primary,
};
use crate::tiles::{Tile, Tiled, cache};

const PREVIEW: usize = 1;
const SETUP: usize = 2;
const SECURE: usize = 3;
const DESKTOP: usize = 4;
const CLOCK: usize = 5;
const WORDS: usize = 6;
const FOLDER: usize = 7;
const SHUFFLE: usize = 8;
const FIELD: usize = 9;
const POWER: usize = 10;
const WAIT: usize = 100;
const SPEED: usize = 200;
const AMOUNT: usize = 300;
const FRAMES: usize = 400;
const PHOTO: usize = 500;
const OTHER: usize = 600;

/// Minutes.
const WAITS: [u32; 7] = [1, 3, 5, 10, 15, 30, 60];
const PHOTOS: [u32; 4] = [5, 8, 15, 30];
/// Of each kind: the rows' buttons and what they set.
const SPEEDS: [(&str, u8); 3] = [("Slow", 20), ("Normal", 50), ("Fast", 80)];
const AMOUNTS: [(&str, u8); 3] = [("Few", 15), ("Some", 50), ("Many", 90)];
const LIGHTS: [(&str, u8); 3] = [("Faint", 15), ("Normal", 50), ("Strong", 90)];
const RATES: [(&str, u32); 3] = [("30", 30), ("60", 60), ("120", 120)];

/// The version of the pictures of the styles: another one when they look different.
const PICTURES: u32 = 1;

enum Found {
    /// A picture was drawn.
    Drawn,
    Folder(String),
    Failed(String),
}

pub struct SaverPage {
    state: State,
    saver: Saver,
    /// Windows' own and others: name and file.
    others: Vec<(String, String)>,
    words: Form<1>,
    worker: Worker<Found>,
}

/// CrowShell's program, under the name screen savers have where it is installed.
fn program() -> Option<PathBuf> {
    filesapp::companion("crowshell-saver.scr")
        .or_else(|| filesapp::companion("crowshell-saver.exe"))
}

fn picture(style: &str) -> Option<PathBuf> {
    Some(cache()?.join(format!("saver-{style}-{PICTURES}.jpg")))
}

fn failed(e: &crow_win32::Error) -> Note {
    Some((format!("Can't change it: {}", e.message()), true))
}

impl SaverPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            state: State::default(),
            saver: Saver::default(),
            others: screensaver::installed(),
            words: Form::default(),
            worker: Worker::new(win),
        };
        p.refresh();
        p.worker.run(|r| {
            let (Some(exe), Some(dir)) = (program(), cache()) else {
                return;
            };
            let _ = std::fs::create_dir_all(dir);
            for (style, _) in STYLES {
                let Some(file) = picture(style).filter(|f| !f.is_file()) else {
                    continue;
                };
                let mut c = Command::new(&exe);
                c.arg("--snapshot").arg(file);
                c.args([style, "480", "270", "14"]);
                if quiet(&mut c) {
                    r.send(Found::Drawn);
                }
            }
        });
        p
    }

    /// CrowShell's is the one chosen.
    fn ours(&self) -> bool {
        let file = self.state.file.as_deref().unwrap_or_default();
        file.to_lowercase().contains("crowshell-saver") || {
            // Its short name.
            let short = program().map(|p| screensaver::short(&p));
            short.is_some_and(|s| s.eq_ignore_ascii_case(file))
        }
    }

    fn save(&mut self, change: impl FnOnce(&mut Saver)) -> Note {
        self.saver = Saver::load();
        change(&mut self.saver);
        self.saver
            .save()
            .err()
            .map(|e| (format!("Can't save it: {e}"), true))
    }

    /// Starts the one chosen now.
    fn preview(&self) -> Note {
        let Some(file) = self.state.file.as_deref() else {
            return Some(("Choose one first.".into(), true));
        };
        let r = match self.ours() {
            true => {
                let exe = program()?;
                Command::new(exe).arg("/s").spawn().map(drop)
            }
            false => Command::new(file).arg("/s").spawn().map(drop),
        };
        r.err().map(|e| (format!("Can't start it: {e}"), true))
    }

    fn choose(&mut self, file: Option<&str>) -> Note {
        let r = screensaver::choose(file);
        self.refresh();
        r.err().and_then(|e| failed(&e))
    }

    /// The rows of how CrowShell's look.
    fn look(&self) -> Vec<Row> {
        let s = &self.saver;
        let of = |list: [(&str, u8); 3], now: u8, id: usize| -> Vec<Button> {
            let nearest = |v: u8| list.iter().all(|o| o.1.abs_diff(now) >= v.abs_diff(now));
            list.iter()
                .enumerate()
                .map(|(i, (l, v))| choice(*l, nearest(*v), id + i))
                .collect()
        };
        let mut rows = Vec::new();
        let speed =
            || Row::new('\u{EC4A}', "Speed", "How fast it moves").with(of(SPEEDS, s.speed, SPEED));
        let amount = |title: &str, sub: &str, list| {
            Row::new('\u{E9E9}', title, sub).with(of(list, s.amount, AMOUNT))
        };
        match s.style.as_str() {
            "aurora" => rows.extend([speed(), amount("Light", "How strong it is", LIGHTS)]),
            "bubbles" => rows.extend([
                Row::new(
                    '\u{E7F4}',
                    "Over the desktop",
                    "They float over what is on the screen, instead of in the dark",
                )
                .switched(s.desktop, DESKTOP),
                speed(),
                amount("Bubbles", "How many", AMOUNTS),
            ]),
            "text" => {
                let sub = match s.clock {
                    true => "The time, with seconds",
                    false => "Your own words",
                };
                let kinds = vec![
                    choice("Time", s.clock, CLOCK),
                    choice("Words", !s.clock, WORDS),
                ];
                let mut row = Row::new('\u{E8D2}', "Text", sub).with(kinds);
                if !s.clock {
                    row = row.field(self.words.field(0, &s.text, FIELD, 240.0));
                }
                rows.extend([row, speed()]);
            }
            "photos" => {
                let folder = match s.folder.is_empty() {
                    true => "Your Pictures",
                    false => &s.folder,
                };
                let often = PHOTOS.iter().enumerate();
                let often =
                    often.map(|(i, n)| choice(format!("{n} s"), s.photo_seconds == *n, PHOTO + i));
                rows.extend([
                    Row::new('\u{E8B7}', "Pictures", folder)
                        .with(vec![button("Choose a folder\u{2026}", FOLDER)]),
                    Row::new('\u{E916}', "Each picture stays", "").with(often.collect()),
                    Row::new('\u{E8B1}', "In no order", "").switched(s.shuffle, SHUFFLE),
                ]);
            }
            "blank" => {}
            style => {
                let what = match style {
                    "ribbons" => "Ribbons",
                    "pipes" => "Pipes",
                    "starfield" => "Stars",
                    _ => "Shapes",
                };
                rows.extend([speed(), amount(what, "How many", AMOUNTS)]);
            }
        }
        if !["blank", "photos"].contains(&s.style.as_str()) {
            let rates = RATES.iter().enumerate();
            let rates = rates.map(|(i, (l, n))| choice(*l, s.frames == *n, FRAMES + i));
            rows.push(
                Row::new(
                    '\u{E7F8}',
                    "Pictures each second",
                    "At most: fewer need less power",
                )
                .with(rates.collect()),
            );
        }
        rows
    }
}

/// Runs something without a window; whether it did what it should.
fn quiet(c: &mut Command) -> bool {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    c.creation_flags(NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success())
}

impl Source for SaverPage {
    fn refresh(&mut self) {
        self.state = screensaver::read();
        self.saver = Saver::load();
    }

    fn woke(&mut self) -> Note {
        let mut note = None;
        for f in self.worker.take() {
            match f {
                Found::Drawn => {}
                Found::Folder(f) => note = self.save(|s| s.folder = f),
                Found::Failed(e) => note = Some((e, true)),
            }
        }
        note
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        let s = &self.state;
        let mut out = Vec::new();
        if let Some(file) = &s.file {
            let mut buttons = Vec::new();
            if !self.ours() {
                buttons.push(button("Settings\u{2026}", SETUP));
            }
            buttons.push(primary("Preview", PREVIEW));
            let minutes = s.seconds.div_ceil(60).max(1);
            let name = match self.ours() {
                true => STYLES
                    .iter()
                    .find(|(id, _)| *id == self.saver.style)
                    .map_or("", |(_, n)| n)
                    .to_string(),
                false => {
                    let known = self.others.iter();
                    known
                        .filter(|(_, f)| f.eq_ignore_ascii_case(file))
                        .map(|(n, _)| n.clone())
                        .next()
                        .unwrap_or_else(|| file.clone())
                }
            };
            let sub = match (s.active, minutes) {
                (false, _) => "Windows does not start it now".into(),
                (_, 1) => "After a minute without mouse or keyboard".to_string(),
                (_, n) => format!("After {n} minutes without mouse or keyboard"),
            };
            let waits = WAITS.iter().enumerate();
            let waits = waits.map(|(i, n)| choice(n.to_string(), minutes == *n, WAIT + i));
            let rows = vec![
                Row::new('\u{E7F4}', name, sub).with(buttons),
                Row::new('\u{E916}', "Start after", "Minutes").with(waits.collect()),
                Row::new(
                    '\u{E72E}',
                    "Ask for my password",
                    "When I come back, as after locking the PC",
                )
                .switched(s.secure, SECURE),
            ];
            out.push(Group::new("Screen saver", rows));
            let look = self.look();
            if self.ours() && !look.is_empty() {
                out.push(Group::new("How it looks", look));
            }
        }
        if !self.others.is_empty() {
            let one = |(i, (name, file)): (usize, &(String, String))| {
                let on = s
                    .file
                    .as_ref()
                    .is_some_and(|f| f.eq_ignore_ascii_case(file));
                choice(name.as_str(), on, OTHER + i)
            };
            let buttons = self.others.iter().enumerate().take(8).map(one).collect();
            let row = Row::new('\u{E782}', "Windows\u{2019} own", "");
            out.push(Group::new("", vec![row.with(buttons)]));
        }
        let power = Row::new(
            '\u{E945}',
            "Turn the display off",
            "Saves more than any screen saver: after how long is in Power",
        );
        out.push(Group::new(
            "",
            vec![power.with(vec![button("Power", POWER)])],
        ));
        out
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        self.words.focus = None;
        match id {
            PREVIEW => self.preview(),
            SETUP => {
                let f = self.state.file.clone()?;
                let r = Command::new(f).arg("/c").spawn();
                r.err().map(|e| (format!("Can't open it: {e}"), true))
            }
            SECURE => {
                let r = screensaver::set_secure(!self.state.secure);
                self.refresh();
                r.err().and_then(|e| failed(&e))
            }
            POWER => Act::Go(crate::SEC_POWER).run(win),
            DESKTOP => self.save(|s| s.desktop = !s.desktop),
            CLOCK => self.save(|s| s.clock = true),
            WORDS => self.save(|s| s.clock = false),
            SHUFFLE => self.save(|s| s.shuffle = !s.shuffle),
            FIELD => {
                self.words.focus = Some(0);
                if self.words.get(0).is_empty() {
                    let text = self.saver.text.clone();
                    self.words.pasted(&text);
                }
                None
            }
            FOLDER => {
                let picker = Picker {
                    what: Pick::Folder,
                    title: "Pictures for the screen saver".into(),
                    start: Some(self.saver.folder.clone().into()),
                    ..Default::default()
                };
                self.worker.then(move |r| match filesapp::pick(&picker) {
                    Ok(f) => {
                        if let Some(f) = f.first() {
                            r.send(Found::Folder(f.to_string_lossy().into_owned()));
                        }
                    }
                    Err(e) => r.send(Found::Failed(format!("Can't choose a folder: {e}"))),
                });
                None
            }
            id if id >= OTHER => {
                let file = self.others.get(id - OTHER)?.1.clone();
                self.choose(Some(&file))
            }
            id if id >= PHOTO => {
                let n = *PHOTOS.get(id - PHOTO)?;
                self.save(|s| s.photo_seconds = n)
            }
            id if id >= FRAMES => {
                let n = RATES.get(id - FRAMES)?.1;
                self.save(|s| s.frames = n)
            }
            id if id >= AMOUNT => {
                let n = AMOUNTS.get(id - AMOUNT)?.1;
                self.save(|s| s.amount = n)
            }
            id if id >= SPEED => {
                let n = SPEEDS.get(id - SPEED)?.1;
                self.save(|s| s.speed = n)
            }
            id if id >= WAIT => {
                let minutes = *WAITS.get(id - WAIT)?;
                let r = screensaver::set_seconds(minutes * 60);
                self.refresh();
                r.err().and_then(|e| failed(&e))
            }
            _ => None,
        }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.words.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => {
                let t = self.words.get(0).trim().to_string();
                Some(match t.is_empty() {
                    true => None,
                    false => self.save(|s| s.text = t),
                })
            }
            Typed::Done | Typed::Left => {
                self.words.focus = None;
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.words.pasted(text);
        let t = self.words.get(0).trim().to_string();
        let _ = self.save(|s| s.text = t);
    }
}

impl Tiled for SaverPage {
    fn tiles(&mut self) -> Vec<Tile> {
        let ours = self.ours();
        let mut out = vec![Tile {
            label: "None".into(),
            glyph: '\u{E711}',
            on: self.state.file.is_none(),
            ..Default::default()
        }];
        out.extend(STYLES.iter().map(|(style, name)| Tile {
            label: name.to_string(),
            picture: picture(style),
            glyph: '\u{E7F4}',
            on: ours && self.saver.style == *style,
            ..Default::default()
        }));
        out
    }

    fn chosen(&mut self, i: usize, _: Win) -> Note {
        let Some(i) = i.checked_sub(1) else {
            return self.choose(None);
        };
        let style = STYLES.get(i)?.0;
        let Some(p) = program() else {
            return Some(("crowshell-saver.exe is not next to Settings.".into(), true));
        };
        let note = self.save(|s| s.style = style.to_string());
        self.choose(Some(&screensaver::short(&p))).or(note)
    }
}
