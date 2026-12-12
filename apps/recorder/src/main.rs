//! CrowShell Recorder: records the microphone into WAV files in Documents\Sound recordings.
//!
//! Space or R starts and ends a recording, P pauses it; Enter plays the one that is selected
//! and lets it wait, Left and Right go back and on in it, Esc ends it (`play.rs`); Del puts it
//! into the Recycle Bin. The microphone in the title bar is a menu of those there are.
//!
//! ```text
//! crowshell-recorder
//! crowshell-recorder --snapshot out.png
//! ```
//!
//! Known gap: no trimming.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod play;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::SystemTime;

use crow_render::{Align, Backend, Color, Rect, Renderer, TextStyle, WEIGHT_SEMIBOLD};
use crow_theme::window::SELECTED;
use crow_theme::{ACCENT, AMBER, FAINT, FONT_DISPLAY, MUTED, RED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, Ui};
use crow_ui::menu::Entry;
use crow_win32::files::{self, FileOp, Known};
use crow_win32::msg::*;
use crow_win32::record::{self, Recorder};
use crow_win32::{clock, console, dpi, sound};

use play::Playing;

const CLASS: &str = "CrowShell.Recorder";
const SIZE: (f32, f32) = (440.0, 600.0);
const TITLE_H: f32 = 44.0;

const GO: Id = (1, 0);
const PAUSE: Id = (2, 0);
const ROW: u16 = 3;
const PLAY: u16 = 4;
const FOLDER: Id = (5, 0);
const NAME: Id = (6, 0);
/// The line below what plays: where in it.
const SEEK: Id = (7, 0);
const MICROPHONE: Id = (8, 0);
/// How far the arrow keys go, in seconds.
const STEP: f32 = 5.0;

const M_PLAY: usize = 1;
const M_RENAME: usize = 2;
const M_SHOW: usize = 3;
const M_DELETE: usize = 4;
/// Windows' default microphone, and from the next on those there are.
const M_MICROPHONE: usize = 10;

/// The level and the time, while something is recorded or played.
const T_TICK: usize = 1;
const TICK_MS: u32 = 50;

struct Sound {
    path: PathBuf,
    name: String,
    seconds: f32,
    when: Option<SystemTime>,
}

struct Window {
    time: TextStyle,
    dir: PathBuf,
    sounds: Vec<Sound>,
    selected: Option<usize>,
    /// Where the selected recording was drawn, when it was seen whole: the menu key opens
    /// its menu.
    selected_at: Option<Rect>,
    scroll: f32,
    recording: Option<(Recorder, PathBuf)>,
    /// How loud it was lately, the newest last.
    levels: Vec<f32>,
    playing: Option<Playing>,
    /// The line below what plays, where it was drawn, and whether it is dragged.
    line: Option<Rect>,
    seeking: bool,
    /// The microphone that is recorded, empty for the default one; and those there are, once
    /// they were asked for: ids and names.
    microphone: String,
    microphones: Vec<(String, String)>,
    renaming: Option<(usize, Field)>,
    note: Option<String>,
    done: (Sender<Done>, Receiver<Done>),
}

enum Done {
    Deleted,
    /// The microphones there are.
    Heard(Vec<(String, String)>),
}

fn minutes(s: f32) -> String {
    let s = s as u32;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// When it was recorded, in the user's own way of writing it.
fn when(t: SystemTime) -> Option<String> {
    let since = t.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    // Windows counts tenths of microseconds from the year 1601.
    let ft = since.as_nanos() as u64 / 100 + 116_444_736_000_000_000;
    let t = clock::from_file_time(ft)?;
    Some(format!(
        "{} {}",
        String::from_utf16_lossy(&t.date_short()),
        String::from_utf16_lossy(&t.time_short())
    ))
}

impl Window {
    fn new(r: &Renderer, dir: PathBuf) -> crow_win32::Result<Self> {
        let mut a = Self {
            time: r.text_style(FONT_DISPLAY, 42.0, WEIGHT_SEMIBOLD, Align::Center)?,
            dir,
            sounds: Vec::new(),
            selected: None,
            selected_at: None,
            scroll: 0.0,
            recording: None,
            levels: Vec::new(),
            playing: None,
            line: None,
            seeking: false,
            microphone: String::new(),
            microphones: Vec::new(),
            renaming: None,
            note: None,
            done: channel(),
        };
        a.read();
        Ok(a)
    }

    /// Reads what there is, the newest first.
    fn read(&mut self) {
        let kept = self
            .selected
            .and_then(|i| self.sounds.get(i))
            .map(|s| s.path.clone());
        self.sounds.clear();
        for e in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let path = e.path();
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
                || self.recording.as_ref().is_some_and(|r| r.1 == path)
            {
                continue;
            }
            if let Some(seconds) = record::seconds(&path) {
                self.sounds.push(Sound {
                    name: path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    seconds,
                    when: e.metadata().ok().and_then(|m| m.modified().ok()),
                    path,
                });
            }
        }
        self.sounds.sort_by_key(|s| std::cmp::Reverse(s.when));
        self.selected = kept.and_then(|p| self.sounds.iter().position(|s| s.path == p));
    }

    fn toggle(&mut self, cx: &Cx<'_>) {
        if self.recording.is_some() {
            return self.finish();
        }
        self.quiet();
        self.note = None;
        if let Err(e) = std::fs::create_dir_all(&self.dir) {
            self.note = Some(format!("{}: {e}", self.dir.display()));
            return;
        }
        let path = (1..)
            .map(|n| self.dir.join(format!("Recording {n}.wav")))
            .find(|p| !p.exists())
            .unwrap_or_default();
        match Recorder::start(&path, &self.microphone) {
            Ok(r) => {
                self.recording = Some((r, path));
                self.levels.clear();
                cx.timer(T_TICK, TICK_MS);
            }
            Err(e) => self.note = Some(format!("Can't record: {e}")),
        }
    }

    fn finish(&mut self) {
        let Some((r, path)) = self.recording.take() else {
            return;
        };
        let empty = r.seconds() < 0.1;
        match r.stop() {
            Ok(()) => {}
            Err(e) => {
                let denied = crow_win32::elevation::denied(&e);
                self.note = Some(if denied {
                    "Windows does not let desktop apps use the microphone (Settings, Privacy)."
                        .into()
                } else if !empty {
                    format!("The recording ended early: {}", e.message().trim())
                } else {
                    format!("No sound came in: {}", e.message().trim())
                });
            }
        }
        if empty {
            let _ = std::fs::remove_file(&path);
        }
        self.read();
        self.selected = self.sounds.iter().position(|s| s.path == path);
    }

    fn quiet(&mut self) {
        self.seeking = false;
        self.playing = None;
    }

    fn play(&mut self, cx: &Cx<'_>, i: usize) {
        let Some(s) = self.sounds.get(i) else { return };
        if let Some(p) = self.playing.as_mut().filter(|p| p.path == s.path) {
            p.pause(!p.paused());
            if !p.paused() {
                cx.timer(T_TICK, TICK_MS);
            }
            return;
        }
        if self.recording.is_some() || cx.win.is_none() {
            return;
        }
        let (path, seconds) = (s.path.clone(), s.seconds);
        self.quiet();
        self.note = None;
        match Playing::start(&path, seconds) {
            Ok(p) => {
                self.playing = Some(p);
                cx.timer(T_TICK, TICK_MS);
            }
            Err(e) => self.note = Some(format!("Can't play: {e}")),
        }
    }

    /// Goes to where the pointer is on the line.
    fn seek_to(&mut self, x: f32) {
        if let (Some(p), Some(l)) = (&mut self.playing, self.line) {
            p.seek((x - l.x) / l.w.max(1.0) * p.seconds);
        }
    }

    /// Asks which microphones there are, for the menu.
    fn ask_microphones(&self, cx: &Cx<'_>) {
        cx.work(&self.done.0, || {
            let all = sound::devices().unwrap_or_default();
            let mine = all.into_iter().filter(|d| !d.output);
            Some(Done::Heard(mine.map(|d| (d.id, d.name)).collect()))
        });
    }

    fn microphone_menu(&self) -> Vec<Entry> {
        let item = |id, label: &str, checked| Entry::Rich {
            id,
            glyph: '\u{E720}',
            picture: None,
            label: label.into(),
            checked,
            enabled: true,
        };
        let there = self.microphones.iter().any(|m| m.0 == self.microphone);
        // The default one comes first.
        let default = match self.microphones.first() {
            Some((_, name)) => format!("Windows' default: {name}"),
            None => "No microphone is there".into(),
        };
        let mut v = vec![item(M_MICROPHONE, &default, !there)];
        for (i, (id, name)) in self.microphones.iter().enumerate() {
            v.push(item(M_MICROPHONE + 1 + i, name, *id == self.microphone));
        }
        v
    }

    fn choose_microphone(&mut self, n: usize) {
        let id = n.checked_sub(1).and_then(|i| self.microphones.get(i));
        self.microphone = id.map(|m| m.0.clone()).unwrap_or_default();
        // Read again first: another CrowShell program may have saved since.
        let mut s = crow_config::Settings::load();
        s.recorder_microphone = self.microphone.clone();
        self.note = s.save().err().map(|e| format!("Can't save settings: {e}"));
    }

    fn delete(&mut self, cx: &Cx<'_>, i: usize) {
        let Some(s) = self.sounds.get(i) else { return };
        let path = s.path.clone();
        if self.playing.as_ref().is_some_and(|p| p.path == path) {
            self.quiet();
        }
        let owner = cx.win.map(|w| w.hwnd());
        cx.work(&self.done.0, move || {
            let one = [path];
            if crow_win32::filesapp::recycle(&one).is_err() {
                let _ = files::perform(owner, FileOp::Recycle, &one, None);
            }
            Some(Done::Deleted)
        });
    }

    fn rename(&mut self) {
        let Some((i, f)) = self.renaming.take() else {
            return;
        };
        let name = f.text.trim();
        let bad = |c: char| c.is_control() || "<>:\"/\\|?*".contains(c);
        let Some(s) = self.sounds.get(i) else { return };
        if name.is_empty() || name == s.name {
            return;
        }
        if name.contains(bad) {
            self.note = Some("A name can't have < > : \" / \\ | ? *".into());
            return;
        }
        let (from, to) = (s.path.clone(), s.path.with_file_name(format!("{name}.wav")));
        if self.playing.as_ref().is_some_and(|p| p.path == from) {
            self.quiet();
        }
        // "song" can become "Song": that is the same file.
        let itself = to.as_os_str().eq_ignore_ascii_case(from.as_os_str());
        if to.exists() && !itself {
            self.note = Some("There is one of that name already".into());
        } else if let Err(e) = std::fs::rename(&from, &to) {
            self.note = Some(format!("Not renamed: {e}"));
        }
        self.read();
        self.selected = self.sounds.iter().position(|s| s.path == to);
    }

    fn command(&mut self, cx: &Cx<'_>, c: usize) {
        let Some(i) = self.selected else { return };
        match c {
            c if c >= M_MICROPHONE => {}
            M_PLAY => self.play(cx, i),
            M_RENAME => {
                if let Some(s) = self.sounds.get(i) {
                    self.renaming = Some((i, Field::with(&s.name)));
                }
            }
            M_SHOW => self.show_folder(),
            M_DELETE => self.delete(cx, i),
            _ => {}
        }
    }

    fn show_folder(&mut self) {
        let _ = std::fs::create_dir_all(&self.dir);
        let files = std::env::current_exe()
            .unwrap_or_default()
            .with_file_name("crowshell-files.exe");
        let arg = format!("\"{}\"", self.dir.display());
        if let Err(e) = crow_win32::shell::run(&files.to_string_lossy(), &arg) {
            self.note = Some(format!("Can't open Files: {}", e.message()));
        }
    }

    // --- Drawing ---

    fn draw_meter(&self, ui: &mut Ui<'_, '_>, r: Rect) {
        let white = |a| Color::rgba(255, 255, 255, a);
        ui.c.fill_round_rect(r, 12.0, Color::rgba(0, 0, 0, 0.2));
        let on = self.recording.is_some();
        let (step, mid) = (5.0, r.y + r.h / 2.0);
        let n = ((r.w - 24.0) / step) as usize;
        for i in 0..n {
            let k = self.levels.len() as isize - n as isize + i as isize;
            let v = usize::try_from(k)
                .ok()
                .and_then(|k| self.levels.get(k))
                .copied()
                .unwrap_or(0.0);
            // Quiet sounds show too.
            let h = (v.sqrt() * (r.h - 20.0)).max(2.0);
            let x = r.x + 12.0 + i as f32 * step;
            let bar = Rect::new(x, mid - h / 2.0, 3.0, h);
            let color = if on && v > 0.0 {
                RED.with_alpha(0.9)
            } else {
                white(0.14)
            };
            ui.c.fill_round_rect(bar, 1.5, color);
        }
    }

    fn draw_list(&mut self, ui: &mut Ui<'_, '_>, list: Rect) {
        const H: f32 = 56.0;
        let st = ui.st;
        self.selected_at = None;
        if self.sounds.is_empty() {
            let r = Rect::new(list.x, list.y + 30.0, list.w, 30.0);
            ui.text("Nothing recorded yet", &st.body_c, r, FAINT);
            return;
        }
        let most = (self.sounds.len() as f32 * H - list.h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, most);
        let mut y = list.y - self.scroll;
        let Self {
            sounds,
            selected,
            selected_at,
            playing,
            renaming,
            line,
            ..
        } = self;
        *line = None;
        ui.clip(list, |ui| {
            for (i, s) in sounds.iter().enumerate() {
                let r = Rect::new(list.x, y, list.w, H - 4.0);
                y += H;
                if r.bottom() < list.y || r.y > list.bottom() {
                    continue;
                }
                ui.plate(r, 10.0, (ROW, i), Kind::Flat(false));
                if *selected == Some(i) {
                    ui.c.fill_round_rect(r, 10.0, SELECTED);
                    let whole = r.y >= list.y && r.bottom() <= list.bottom();
                    *selected_at = (whole && renaming.is_none()).then_some(r);
                }
                let on = playing.as_ref().filter(|p| p.path == s.path);
                let b = Rect::new(r.x + 8.0, r.y + 9.0, 34.0, 34.0);
                let runs = on.is_some_and(|p| !p.paused());
                let g = if runs { '\u{E769}' } else { '\u{E768}' };
                ui.icon(b, g, (PLAY, i), Kind::Flat(on.is_some()));
                let name = Rect::new(r.x + 52.0, r.y + 6.0, r.w - 130.0, 22.0);
                match renaming {
                    Some((k, f)) if *k == i => {
                        let at = Rect::new(name.x - 8.0, r.y + 8.0, name.w, 34.0);
                        f.draw(ui, at, NAME, true, "");
                    }
                    _ => {
                        ui.text(&s.name, &st.body, name, TEXT);
                        let t = Rect::new(name.x, r.y + 27.0, name.w, 18.0);
                        let text = s.when.and_then(when).unwrap_or_default();
                        ui.text(&text, &st.small, t, MUTED);
                    }
                }
                let t = Rect::new(r.right() - 76.0, r.y, 62.0, r.h);
                let text = match on {
                    Some(p) => minutes(p.at()),
                    None => minutes(s.seconds.round()),
                };
                let color = if on.is_some() { ACCENT } else { MUTED };
                ui.text(&text, &st.body_r, t, color);
                if let Some(p) = on {
                    let part = (p.at() / p.seconds.max(0.1)).clamp(0.0, 1.0);
                    let l = Rect::new(r.x + 10.0, r.bottom() - 3.0, r.w - 20.0, 2.0);
                    let done = Rect::new(l.x, l.y, l.w * part, l.h);
                    let hot = ui.hot(SEEK) || ui.held(SEEK);
                    if hot {
                        ui.c.fill_round_rect(l, 1.0, Color::rgba(255, 255, 255, 0.14));
                    }
                    ui.c.fill_round_rect(done, 1.0, ACCENT);
                    if hot {
                        ui.c.fill_ellipse(done.right(), l.y + 1.0, 5.0, 5.0, ACCENT);
                    }
                    ui.hit(Rect::new(l.x, l.y - 7.0, l.w, 12.0), SEEK);
                    *line = Some(l);
                }
            }
        });
    }
}

impl App for Window {
    fn tabs(&self) -> bool {
        true
    }

    /// The selected recording's menu, beside its button.
    fn menu_at(&self) -> Option<(f32, f32)> {
        self.selected_at.map(|r| (r.x + 70.0, r.y + r.h / 2.0))
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let t = Rect::new(18.0, 4.0, 160.0, 36.0);
        ui.text("Recorder", &st.heading, t, TEXT);
        let f = Rect::new(w - crow_ui::caption::WIDTH - 42.0, 6.0, 34.0, 32.0);
        ui.icon(f, '\u{E838}', FOLDER, Kind::Flat(false));
        let m = Rect::new(f.x - 38.0, f.y, f.w, f.h);
        ui.icon(m, '\u{E720}', MICROPHONE, Kind::Flat(false));
        let on = self.recording.as_ref().map(|r| (&r.0, r.0.paused()));
        let secs = on.map_or(0.0, |(r, _)| r.seconds());
        let r = Rect::new(0.0, TITLE_H + 8.0, w, 56.0);
        ui.text(&minutes(secs), &self.time, r, TEXT);
        self.draw_meter(ui, Rect::new(20.0, TITLE_H + 72.0, w - 40.0, 76.0));
        // The button: a disc while it can record, a square while it does.
        let (cx, cy) = (w / 2.0, TITLE_H + 196.0);
        let k = if ui.hot(GO) { 31.0 } else { 29.0 };
        let white = Color::rgba(255, 255, 255, 0.9);
        ui.c.stroke_ellipse(cx, cy, 36.0, 36.0, white, 3.0);
        if on.is_some() {
            let q = Rect::new(cx - 13.0, cy - 13.0, 26.0, 26.0);
            ui.c.fill_round_rect(q, 5.0, RED);
        } else {
            ui.c.fill_ellipse(cx, cy, k, k, RED);
        }
        ui.hit(Rect::new(cx - 38.0, cy - 38.0, 76.0, 76.0), GO);
        if let Some((_, paused)) = on {
            let p = Rect::new(cx + 58.0, cy - 20.0, 40.0, 40.0);
            let g = if paused { '\u{E768}' } else { '\u{E769}' };
            ui.icon(p, g, PAUSE, Kind::Normal);
            if paused {
                let r = Rect::new(cx - 170.0, cy - 14.0, 110.0, 28.0);
                ui.text("Paused", &st.body_r, r, AMBER);
            }
        }
        let top = TITLE_H + 250.0;
        let mut list = Rect::new(14.0, top, w - 28.0, h - top - 10.0);
        if let Some(n) = &self.note {
            let r = Rect::new(16.0, top, w - 32.0, 26.0);
            ui.text(n, &st.small_c, r, AMBER);
            list.y += 28.0;
            list.h -= 28.0;
        }
        self.draw_list(ui, list);
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Timer(T_TICK) => {
                let ended = match &self.recording {
                    Some((r, _)) => {
                        if !r.paused() {
                            self.levels.push(r.peak());
                            let n = self.levels.len();
                            if n > 400 {
                                self.levels.drain(..n - 400);
                            }
                        }
                        r.ended()
                    }
                    None => false,
                };
                if ended {
                    self.finish();
                }
                if let Some(p) = self.playing.as_ref().filter(|p| p.ended()) {
                    if p.failed() {
                        self.note = Some("Windows can't play it".into());
                    }
                    self.quiet();
                }
                let runs = self.playing.as_ref().is_some_and(|p| !p.paused());
                if self.recording.is_none() && !runs {
                    cx.stop(T_TICK);
                }
            }
            Ev::Ready => {
                while let Ok(d) = self.done.1.try_recv() {
                    match d {
                        Done::Deleted => self.read(),
                        Done::Heard(all) => {
                            self.microphones = all;
                            let x = cx.size.0 - crow_ui::caption::WIDTH - 80.0;
                            cx.menu(self.microphone_menu(), (x, 40.0));
                        }
                    }
                }
            }
            Ev::Click(GO) => self.toggle(cx),
            Ev::Click(PAUSE) => {
                if let Some((r, _)) = &self.recording {
                    r.pause(!r.paused());
                }
            }
            Ev::Click(FOLDER) => self.show_folder(),
            Ev::Click(MICROPHONE) => self.ask_microphones(cx),
            Ev::Click((PLAY, i)) => {
                self.selected = Some(i);
                self.play(cx, i);
            }
            Ev::Down {
                x,
                y,
                id,
                button,
                clicks,
            } => {
                if id == Some(NAME) {
                    if let Some((_, f)) = &mut self.renaming {
                        f.press(x, clicks, cx);
                    }
                    return true;
                }
                self.rename();
                match (id, button) {
                    (Some(SEEK), Button::Left) => {
                        self.seeking = true;
                        self.seek_to(x);
                    }
                    (Some((ROW, i)), Button::Right) => {
                        self.selected = Some(i);
                        let item = |id, glyph, label: &str, danger| Entry::Item {
                            id,
                            glyph,
                            label: label.into(),
                            danger,
                        };
                        cx.menu(
                            vec![
                                item(M_PLAY, '\u{E768}', "Play\tEnter", false),
                                item(M_RENAME, '\u{E8AC}', "Rename\tF2", false),
                                item(M_SHOW, '\u{E838}', "Show in Files", false),
                                Entry::Separator,
                                item(M_DELETE, '\u{E74D}', "Delete (to Recycle Bin)", true),
                            ],
                            (x, y),
                        );
                    }
                    (Some((ROW, i)), Button::Left) => {
                        self.selected = Some(i);
                        if clicks == 2 {
                            self.play(cx, i);
                        }
                    }
                    _ => return false,
                }
            }
            Ev::Move { x, .. } if self.seeking => self.seek_to(x),
            Ev::Move { x, .. } => {
                return match &mut self.renaming {
                    Some((_, f)) => f.moved(x, cx),
                    None => false,
                };
            }
            Ev::Leave => {
                self.seeking = false;
                return false;
            }
            Ev::Up { .. } => {
                if std::mem::take(&mut self.seeking) {
                    return true;
                }
                if let Some((_, f)) = &mut self.renaming {
                    f.release();
                }
                return false;
            }
            Ev::Picked(c) if c >= M_MICROPHONE => self.choose_microphone(c - M_MICROPHONE),
            Ev::Picked(c) => self.command(cx, c),
            Ev::Wheel { notches, .. } => {
                self.scroll -= crow_win32::wheel::by(notches, 56.0, cx.size.1 - 200.0);
            }
            Ev::Char(c) => {
                let Some((_, f)) = &mut self.renaming else {
                    return false;
                };
                f.char(c, cx.win);
            }
            Ev::Key(vk) => {
                if let Some((_, f)) = &mut self.renaming {
                    match vk {
                        k if k == VK_RETURN.0 => self.rename(),
                        k if k == VK_ESCAPE.0 => self.renaming = None,
                        k => return f.key(k, cx),
                    }
                    return true;
                }
                if cx.mods.alt || cx.mods.ctrl {
                    return false;
                }
                let n = self.sounds.len();
                let i = self.selected.unwrap_or(0);
                match vk {
                    0x20 | 0x52 => self.toggle(cx), // Space, R
                    0x50 => {
                        if let Some((r, _)) = &self.recording {
                            r.pause(!r.paused());
                        }
                    }
                    0x71 => self.command(cx, M_RENAME),
                    0x2E => self.command(cx, M_DELETE),
                    k if k == VK_RETURN.0 => self.command(cx, M_PLAY),
                    k if k == VK_ESCAPE.0 => self.quiet(),
                    k if k == VK_F5.0 => self.read(),
                    0x25 | 0x27 if self.playing.is_some() => {
                        if let Some(p) = &mut self.playing {
                            p.seek(p.at() + if vk == 0x25 { -STEP } else { STEP });
                        }
                    }
                    k if k == VK_DOWN.0 && n > 0 => {
                        self.selected = Some(match self.selected {
                            None => 0,
                            Some(_) => (i + 1).min(n - 1),
                        });
                    }
                    k if k == VK_UP.0 && n > 0 => self.selected = Some(i.saturating_sub(1)),
                    _ => return false,
                }
            }
            Ev::Focus(true) => self.read(),
            Ev::Close => {
                // What was recorded so far is kept.
                self.finish();
                self.quiet();
                return false;
            }
            Ev::End => {
                self.finish();
                return false;
            }
            _ => return false,
        }
        true
    }
}

fn folder() -> PathBuf {
    let documents = files::known_folder(Known::Documents).unwrap_or_default();
    Path::new(&documents).join("Sound recordings")
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = app::snapshot_arg(&mut args);
    let go = || -> crow_win32::Result<()> {
        let r = Renderer::new()?;
        if let Some(out) = shot {
            let mut a = Window::new(&r, PathBuf::from("nowhere"))?;
            a.levels = (0..90)
                .map(|i| ((i as f32 * 0.37).sin() * (i as f32 * 0.11).cos()).powi(2) * 0.5)
                .collect();
            for (name, seconds) in [("Guitar idea", 83.0), ("Recording 2", 12.4)] {
                a.sounds.push(Sound {
                    path: PathBuf::from(name),
                    name: name.into(),
                    seconds,
                    when: Some(SystemTime::now()),
                });
            }
            a.selected = Some(0);
            if std::env::var_os("CROWSHELL_SNAPSHOT_DEMO").is_some() {
                a.playing = Some(Playing::shown(Path::new("Guitar idea"), 83.0, 31.0));
            }
            return app::snapshot(&out, SIZE, &r, &mut a, |_| ());
        }
        let mut a = Window::new(&r, folder())?;
        a.microphone = crow_config::Settings::load().recorder_microphone;
        let o = app::Options {
            class: CLASS,
            title: "Recorder".into(),
            size: SIZE,
            min: (360.0, 440.0),
            caption: TITLE_H,
            backend: Backend::Software,
        };
        app::run(o, r, a)
    };
    match go() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_renames() {
        let dir = std::env::temp_dir().join(format!("crow-recorder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A second of silence, as another program would write it.
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0");
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&16000u32.to_le_bytes());
        v.extend_from_slice(&[2, 0, 16, 0]);
        v.extend_from_slice(b"data\0\0\0\0");
        v.resize(44 + 16000, 0);
        std::fs::write(dir.join("a.wav"), &v).unwrap();
        std::fs::write(dir.join("b.txt"), b"no").unwrap();
        std::fs::write(dir.join("c.wav"), b"no").unwrap();
        let mut a = Window::new(&Renderer::new().unwrap(), dir.clone()).unwrap();
        assert_eq!(a.sounds.len(), 1);
        assert_eq!(a.sounds[0].seconds, 1.0);
        a.renaming = Some((0, Field::with("what: not?")));
        a.rename();
        assert!(a.note.take().is_some());
        a.renaming = Some((0, Field::with("song")));
        a.rename();
        assert_eq!(a.sounds[0].name, "song");
        assert_eq!(a.selected, Some(0));
        a.renaming = Some((0, Field::with("Song")));
        a.rename();
        assert_eq!(
            (a.sounds[0].name.as_str(), a.note.as_deref()),
            ("Song", None)
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(minutes(61.9), "1:01");
        assert_eq!(minutes(3661.0), "1:01:01");
    }

    #[test]
    fn the_menu_key_opens_the_selected_ones_menu() {
        let _com = crow_win32::com::init_sta();
        let dir = std::env::temp_dir().join(format!("crow-recorder-menu-{}", std::process::id()));
        let r = Renderer::new().unwrap();
        let mut a = Window::new(&r, dir.clone()).unwrap();
        for name in ["one", "two"] {
            a.sounds.push(Sound {
                path: dir.join(name),
                name: name.into(),
                seconds: 3.0,
                when: None,
            });
        }
        let out = dir.with_extension("png").to_string_lossy().into_owned();
        let mut asked = Vec::new();
        app::snapshot(&out, SIZE, &r, &mut a, |d| {
            asked.push(d.menu_key().map(|m| m.len()));
            d.app.selected = Some(1);
            let _ = d.draw();
            asked.push(d.menu_key().map(|m| m.len()));
        })
        .unwrap();
        let _ = std::fs::remove_file(&out);
        assert_eq!(asked[0], None);
        assert!(asked[1].is_some_and(|n| n >= 3), "{asked:?}");
        assert_eq!(a.selected, Some(1));
    }
}
