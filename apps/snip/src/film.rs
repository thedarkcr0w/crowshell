//! A film of the screen: the pill that shows how long it is and ends it, and the card
//! afterwards.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Color, LayeredSurface, Rect, Renderer};
use crow_theme::{AMBER, MUTED, RED, TEXT};
use crow_win32::files::{self, Known};
use crow_win32::filming::{self, Filming};
use crow_win32::msg::WM_APP;
use crow_win32::{
    Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, dpi,
};

use crate::floating::{Face, Pane, Then, What};

/// The pill's window: there is one at a time. [`STOP`] posted to it ends the film.
pub const CLASS: &str = crow_config::snip::FILMING_CLASS;
pub const STOP: u32 = crow_config::snip::STOP;
const DONE: u32 = WM_APP + 2;

const T_TICK: usize = 1;
const T_GO: usize = 2;

const B_STOP: u16 = 1;
const B_PAUSE: u16 = 2;
const B_OPEN: u16 = 3;
const B_FOLDER: u16 = 4;
const B_CLOSE: u16 = 5;

enum State {
    /// It begins in so many seconds.
    Soon(u32),
    On(Filming),
    Saving,
    Done(String),
    Failed(String),
}

/// How it ended.
type Ended = Result<(), String>;

pub struct Film {
    what: filming::What,
    options: filming::Options,
    path: PathBuf,
    state: State,
    /// The last film's seconds.
    seconds: f64,
    note: Option<String>,
    result: (Sender<Ended>, Receiver<Ended>),
    /// The frame around the part that is filmed.
    pub frame: Option<Win>,
}

/// `Videos\Screen recordings\Recording 2026-12-10 153012.mp4`.
pub fn new_path() -> std::io::Result<PathBuf> {
    let videos = files::known_folder(Known::Videos)
        .ok_or_else(|| std::io::Error::other("there is no Videos folder"))?;
    let dir = Path::new(&videos).join("Screen recordings");
    std::fs::create_dir_all(&dir)?;
    let t = crow_win32::clock::now();
    let name = format!(
        "Recording {:04}-{:02}-{:02} {:02}{:02}{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    );
    Ok((1..)
        .map(|n| match n {
            1 => dir.join(format!("{name}.mp4")),
            n => dir.join(format!("{name} ({n}).mp4")),
        })
        .find(|p| !p.exists())
        .unwrap_or_default())
}

pub fn minutes(s: f64) -> String {
    let s = s as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl Film {
    pub fn new(what: filming::What, options: filming::Options, path: PathBuf, wait: u32) -> Self {
        Self {
            what,
            options,
            path,
            state: State::Soon(wait),
            seconds: 0.0,
            note: None,
            result: channel(),
            frame: None,
        }
    }

    pub fn failed(why: String) -> Self {
        let nothing = filming::What::Display(PxRect::default());
        let options = filming::Options {
            rate: 30,
            sound: false,
            microphone: false,
            pointer: true,
        };
        let mut f = Self::new(nothing, options, PathBuf::new(), 0);
        f.state = State::Failed(why);
        f
    }

    /// One that ended, for a picture of it.
    pub fn saved() -> Self {
        let mut f = Self::failed(String::new());
        f.state = State::Done(r"0:23  ·  14.2 MB  ·  Videos\Screen recordings".into());
        f
    }

    fn begin(&mut self, win: Win) {
        match Filming::start(self.what, self.options, &self.path) {
            Ok(f) => {
                self.state = State::On(f);
                win.set_timer(T_TICK, 500);
            }
            Err(e) => self.fail(win, e.to_string()),
        }
    }

    fn fail(&mut self, win: Win, why: String) {
        self.no_frame();
        win.kill_timer(T_TICK);
        // What is there of it can't be played.
        if !self.path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.path);
        }
        self.state = State::Failed(why);
        win.set_timer(T_GO, 12_000);
    }

    fn no_frame(&mut self) {
        if let Some(w) = self.frame.take() {
            w.close();
        }
    }

    /// Ends the film; the file is finished on a thread of its own.
    fn stop(&mut self, win: Win) {
        self.no_frame();
        match std::mem::replace(&mut self.state, State::Saving) {
            State::On(f) => {
                win.kill_timer(T_TICK);
                self.seconds = f.seconds();
                let tx = self.result.0.clone();
                std::thread::spawn(move || {
                    let r = f.stop().map_err(|e| e.message().trim().to_string());
                    let _ = tx.send(r);
                    win.post(DONE, 0, 0);
                });
            }
            State::Soon(_) => win.close(),
            other => self.state = other,
        }
    }

    fn done(&mut self, win: Win) {
        match self.result.1.try_recv() {
            Ok(Ok(())) => {
                let bytes = std::fs::metadata(&self.path).map_or(0, |m| m.len());
                let mut text = format!(
                    "{}  ·  {:.1} MB  ·  Videos\\Screen recordings",
                    minutes(self.seconds),
                    bytes as f64 / 1_048_576.0
                );
                if let Some(n) = &self.note {
                    text = n.clone();
                }
                self.state = State::Done(text);
                win.set_timer(T_GO, 10_000);
            }
            Ok(Err(e)) => self.fail(win, e),
            Err(_) => {}
        }
    }

    fn tick(&mut self, win: Win) -> Then {
        match &mut self.state {
            State::Soon(0 | 1) => self.begin(win),
            State::Soon(n) => *n -= 1,
            State::On(f) => {
                self.seconds = f.seconds();
                // Before its last words are read.
                let ended = f.ended();
                if let Some(n) = f.note() {
                    self.note = Some(n);
                }
                // The window is gone, or it went wrong: finishing says which.
                if ended {
                    self.stop(win);
                }
            }
            _ => return Then::Nothing,
        }
        Then::Draw
    }
}

impl Face for Film {
    fn size(&self) -> (f32, f32) {
        match self.state {
            State::Soon(_) | State::On(_) | State::Saving => (208.0, 46.0),
            State::Done(_) | State::Failed(_) => (400.0, 66.0),
        }
    }

    fn moves(&self) -> bool {
        true
    }

    fn draw(&mut self, p: &mut Pane<'_, '_>) {
        let (st, card) = (p.st, p.card);
        let stop = Rect::new(card.right() - 78.0, card.y + 7.0, 70.0, 32.0);
        let words = Rect::new(card.x + 38.0, card.y, 90.0, card.h);
        let (dx, dy) = (card.x + 22.0, card.y + card.h / 2.0);
        let stop_button = |p: &mut Pane<'_, '_>, label: &str| {
            let a = if p.hover == Some(B_STOP) { 1.0 } else { 0.8 };
            p.c.fill_round_rect(stop, 8.0, RED.with_alpha(a));
            p.text(label, &st.strong_c, stop, TEXT);
            p.hit(stop, B_STOP);
        };
        match &self.state {
            State::Soon(n) => {
                p.c.stroke_ellipse(dx, dy, 6.0, 6.0, RED, 2.0);
                p.text(&format!("Starts in {n}"), &st.body, words, TEXT);
                stop_button(p, "Cancel");
            }
            State::On(f) => {
                let paused = f.paused();
                let color = if paused { AMBER } else { RED };
                p.c.fill_ellipse(dx, dy, 6.0, 6.0, color);
                let r = Rect::new(words.x, words.y, 60.0, words.h);
                let color = if self.note.is_some() { AMBER } else { TEXT };
                p.text(&minutes(self.seconds), &st.strong, r, color);
                let r = Rect::new(stop.x - 40.0, stop.y, 34.0, 32.0);
                let g = if paused { '\u{E768}' } else { '\u{E769}' };
                p.icon(r, g, B_PAUSE);
                stop_button(p, "Stop");
            }
            State::Saving => p.text("Saving...", &st.body, words, MUTED),
            State::Done(text) => {
                p.hit(card, B_OPEN);
                let r = Rect::new(card.x + 16.0, card.y + 10.0, card.w - 110.0, 24.0);
                p.text("Recording saved", &st.strong, r, TEXT);
                let r = Rect::new(r.x, r.y + 24.0, card.w - 106.0, 20.0);
                p.text(text, &st.small, r, MUTED);
                let mut x = card.right() - 46.0;
                for (g, id) in [('\u{E711}', B_CLOSE), ('\u{E838}', B_FOLDER)] {
                    p.icon(Rect::new(x, card.y + 17.0, 34.0, 32.0), g, id);
                    x -= 40.0;
                }
            }
            State::Failed(why) => {
                let r = Rect::new(card.x + 16.0, card.y + 10.0, card.w - 70.0, 24.0);
                p.text("Nothing was recorded", &st.strong, r, TEXT);
                let r = Rect::new(r.x, r.y + 24.0, r.w, 20.0);
                p.text(why, &st.small, r, AMBER);
                let r = Rect::new(card.right() - 46.0, card.y + 17.0, 34.0, 32.0);
                p.icon(r, '\u{E711}', B_CLOSE);
            }
        }
    }

    fn on(&mut self, what: What, win: Win) -> Then {
        match what {
            What::Start => match self.state {
                State::Soon(0) => self.begin(win),
                State::Soon(_) => win.set_timer(T_TICK, 1000),
                _ => win.set_timer(T_GO, 12_000),
            },
            What::Timer(T_TICK) => return self.tick(win),
            What::Timer(T_GO) | What::Click(B_CLOSE) => return Then::Close,
            What::Over(true) => {
                win.kill_timer(T_GO);
                return Then::Nothing;
            }
            What::Over(false) => {
                if matches!(self.state, State::Done(_) | State::Failed(_)) {
                    win.set_timer(T_GO, 5000);
                }
                return Then::Nothing;
            }
            What::Click(B_STOP) | What::Posted(STOP) => self.stop(win),
            What::Click(B_PAUSE) => {
                if let State::On(f) = &self.state {
                    f.pause(!f.paused());
                }
            }
            What::Posted(DONE) => self.done(win),
            What::Click(B_OPEN) => {
                if let Err(e) = crow_win32::shell::open(&self.path.to_string_lossy()) {
                    eprintln!("recording: {e}");
                }
                return Then::Close;
            }
            What::Click(B_FOLDER) => {
                crate::show_in_files(&self.path);
                return Then::Close;
            }
            What::End => {
                // Windows waits for the file to be complete.
                match std::mem::replace(&mut self.state, State::Saving) {
                    State::On(f) => drop(f.stop()),
                    State::Saving => {
                        let long = std::time::Duration::from_secs(20);
                        let _ = self.result.1.recv_timeout(long);
                        self.state = State::Done(String::new());
                    }
                    other => self.state = other,
                }
                return Then::Nothing;
            }
            _ => return Then::Nothing,
        }
        Then::Draw
    }
}

/// The frame around a part of the screen that is filmed; not in the film itself.
pub struct Frame {
    window: Window,
    _class: WindowClass,
    _surface: LayeredSurface,
}

impl Frame {
    pub fn win(&self) -> Win {
        self.window.win()
    }
}

struct Nothing;

impl WindowHandler for Nothing {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        if m.id == crow_win32::msg::WM_PAINT {
            win.paint(|| ());
            return Some(0);
        }
        None
    }
}

pub fn frame(r: &Renderer, part: PxRect) -> crow_win32::Result<Frame> {
    const ROOM: i32 = 4;
    let class = WindowClass::register("CrowShell.Filming.Frame")?;
    let o = WindowOptions {
        title: "Recording".into(),
        kind: WindowKind::Overlay,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &o, Box::new(Nothing))?;
    let win = window.win();
    let around = PxRect {
        left: part.left - ROOM,
        top: part.top - ROOM,
        right: part.right + ROOM,
        bottom: part.bottom + ROOM,
    };
    let mut surface = LayeredSurface::new(win);
    surface.draw(r, around, dpi::BASE_DPI, |c| {
        let (w, h) = c.size();
        let line = Rect::new(2.0, 2.0, w - 4.0, h - 4.0);
        c.stroke_round_rect(line, 3.0, Color::rgba(0, 0, 0, 0.5), 4.0);
        c.stroke_round_rect(line, 3.0, RED, 2.0);
    })?;
    win.leave_out_of_captures();
    win.set_visible(true);
    Ok(Frame {
        window,
        _class: class,
        _surface: surface,
    })
}
