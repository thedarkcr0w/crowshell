//! CrowShell PC helper: one asks, a language model on this PC (or on another one at home)
//! looks at the PC and answers. Settings > Agents sets it up; `crow_agent` does the work.
//!
//! The model is loaded for the first question, and lets go of the memory when nobody asks
//! any more, when a game fills the screen, and when the window closes. What it suggests to
//! do is a card with a button; only a click on that does it.
//!
//! Enter asks, Esc stops, Ctrl+N begins anew.
//!
//! ```text
//! crowshell-agent                      # the window (an open one comes forward)
//! crowshell-agent --minimized          # what sign-in starts, when that is wanted
//! crowshell-agent --install <model>    # no window: downloads a model (crow_agent::install)
//! crowshell-agent --ask "..."          # no window: the answer, on the console
//! crowshell-agent --snapshot out.png [empty|off|none|busy]
//! ```
//!
//! Known gaps: what is typed is one line; answers are copied as a whole.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod history;
mod rich;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use crow_agent::actions::{self, Action};
use crow_agent::chat::{self, Ask, Message, Say, Who};
use crow_agent::config::Config;
use crow_agent::engine::Engine;
use crow_agent::install::{self, Progress};
use crow_agent::net::{Failure, Place};
use crow_agent::tools::May;
use crow_agent::{catalog, remote};
use crow_render::{Backend, Rect, Renderer};
use crow_theme::window::{CARD, SIDEBAR_TINT};
use crow_theme::{ACCENT, AMBER, FAINT, GREEN, MUTED, RED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, READY, SCRIM, Ui, utf16};
use crow_ui::menu::Entry;
use crow_win32::cursor::Cursor;
use crow_win32::http::Url;
use crow_win32::msg::*;
use crow_win32::signal::Signal;
use crow_win32::winevent::{self, CoverWatch, EVENT_SYSTEM_FOREGROUND, WinEventHook};
use crow_win32::{Hwnd, Win, console, dpi, hwnd, monitor};
use rich::{Looks, Rich};

const SIZE: (f32, f32) = (560.0, 720.0);
const TITLE_H: f32 = 46.0;
/// What is said is not wider than this.
const WIDEST: f32 = 720.0;
const PAD: f32 = 18.0;
const INPUT_H: f32 = 66.0;
const CARD_H: f32 = 78.0;

const FIELD: Id = (1, 0);
const SEND: Id = (2, 0);
const NEW: Id = (3, 0);
const HISTORY: Id = (4, 0);
const SETTINGS: Id = (5, 0);
/// The way out of not being ready.
const READY_UP: Id = (6, 0);
const STARTER: u16 = 7;
const RUN: u16 = 8;
const TEXT_AT: u16 = 9;
const BAR: Id = (10, 0);
const CLEAR: Id = (11, 0);
const KEEP: Id = (12, 0);

const M_COPY: usize = 1;
const M_CLEAR: usize = 2;
const M_OPEN: usize = 100;

/// The dots, while it thinks.
const T_DOTS: usize = 1;
const DOTS_MS: u32 = 400;
/// Nobody asks any more.
const T_IDLE: usize = 2;

/// Something else is in front, or it filled the screen.
const FRONT: u32 = WM_APP + 70;

const STARTERS: [(char, &str); 4] = [
    ('\u{E9D9}', "Why is my PC slow?"),
    ('\u{E767}', "My sound doesn't work"),
    ('\u{EDA2}', "What's using my disk?"),
    ('\u{E7BA}', "What crashed lately?"),
];

/// How far a card is.
enum State {
    Waits,
    Runs,
    Done(Result<String, String>),
}

/// What shows of the conversation.
enum Item {
    User(String, Option<Rich>),
    Helper(String, Option<Rich>),
    /// What it did meanwhile, or (bad) what went wrong.
    Small(String, bool),
    Card(Action, State),
}

/// What threads tell the window.
enum Word {
    Loading,
    Said(Say),
    Done(Vec<Message>, Result<(), String>),
    /// What a card came to: which conversation, which item.
    Ran(u32, usize, Result<String, String>),
}

struct Helper {
    looks: Looks,
    config: Config,
    /// Why it can't be asked, and what the button there says.
    blocked: Option<(String, &'static str)>,
    items: Vec<Item>,
    messages: Vec<Message>,
    /// Where this conversation is kept.
    file: PathBuf,
    field: Field,
    /// What it does now.
    busy: Option<String>,
    dots: usize,
    stop: Arc<AtomicBool>,
    engine: Arc<Mutex<Option<Engine>>>,
    /// The engine may be there.
    loaded: bool,
    /// There while it thinks, for Settings to see.
    thinking: Option<Signal>,
    /// Whether something fills the screen, while the model is loaded.
    watch: Option<(WinEventHook, Option<CoverWatch>)>,
    /// Which conversation this is.
    number: u32,
    scroll: f32,
    /// It shows the end, and follows it.
    follows: bool,
    /// How much there is to scroll, and what of it is seen.
    tall: (f32, f32),
    dragging: bool,
    /// The item a menu is for; the conversations it lists.
    about: Option<usize>,
    /// The part of the newest message that is seen: where the menu key opens its menu.
    newest_at: Option<Rect>,
    listed: Vec<PathBuf>,
    clearing: bool,
    words: (Sender<Word>, Receiver<Word>),
}

impl Helper {
    fn new(r: &Renderer) -> crow_win32::Result<Self> {
        let mut h = Self {
            looks: Looks::new(r)?,
            config: Config::default(),
            blocked: None,
            items: Vec::new(),
            messages: Vec::new(),
            file: history::new_path(&history::dir()),
            field: Field::default(),
            busy: None,
            dots: 0,
            stop: Arc::default(),
            engine: Arc::default(),
            loaded: false,
            thinking: None,
            watch: None,
            number: 0,
            scroll: 0.0,
            follows: true,
            tall: (0.0, 0.0),
            dragging: false,
            about: None,
            newest_at: None,
            listed: Vec::new(),
            clearing: false,
            words: channel(),
        };
        h.look();
        Ok(h)
    }

    /// Reads what Settings says.
    fn look(&mut self) {
        self.config = Config::load();
        let c = &self.config;
        let model = catalog::model(&c.model).and_then(|m| install::installed(m, c));
        self.blocked = if !c.on {
            Some(("The PC helper is off".into(), "Turn it on"))
        } else if c.server().is_some() || model.is_some() {
            None
        } else if let Some(p) = Progress::load() {
            Some((p.words(), "Show"))
        } else {
            let words = "It needs a model first. Settings knows which one suits this PC, and \
                         installs it with one click";
            Some((words.into(), "Set it up"))
        };
    }

    /// Who answers.
    fn who(&self) -> String {
        match (self.config.server(), catalog::model(&self.config.model)) {
            _ if self.blocked.is_some() => String::new(),
            (Some(s), _) => format!("on {}", s.name),
            (None, Some(m)) => m.name.to_string(),
            _ => String::new(),
        }
    }

    // --- Asking ---

    fn ask(&mut self, cx: &Cx<'_>, text: &str) {
        let text = text.trim();
        if text.is_empty() || self.busy.is_some() || self.blocked.is_some() {
            return;
        }
        self.items.push(Item::User(text.into(), None));
        self.messages.push(Message::new(Who::User, text));
        self.follows = true;
        self.busy = Some("Thinking".into());
        self.stop = Arc::default();
        let Some(win) = cx.win else { return };
        cx.stop(T_IDLE);
        cx.timer(T_DOTS, DOTS_MS);
        self.thinking = Signal::named(crow_agent::THINKING).ok();
        crow_agent::tell();
        let local = self.config.server().is_none();
        if local {
            self.loaded = true;
            self.watch_games(win);
        }
        let (config, messages) = (self.config.clone(), self.messages.clone());
        let (engine, stop) = (self.engine.clone(), self.stop.clone());
        let tx = self.words.0.clone();
        let spawned = std::thread::Builder::new()
            .name("agent".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta();
                let mut messages = messages;
                let tell = |w: Word| {
                    if tx.send(w).is_ok() {
                        win.post(READY, 0, 0);
                    }
                };
                let r = think(&config, &engine, &mut messages, &stop, &tell);
                tell(Word::Done(messages, r));
            });
        if let Err(e) = spawned {
            self.done(cx, Err(e.to_string()));
        }
    }

    fn done(&mut self, cx: &Cx<'_>, r: Result<(), String>) {
        self.busy = None;
        self.thinking = None;
        crow_agent::tell();
        cx.stop(T_DOTS);
        if let Err(e) = r {
            let stopped = self.stop.load(Ordering::Relaxed);
            let text = if stopped {
                "Stopped".into()
            } else {
                format!("It didn't work: {e}")
            };
            self.items.push(Item::Small(text, !stopped));
            // A question without an answer stays a question.
        }
        if cx.win.is_some() {
            history::save(&self.file, &self.messages);
        }
        if self.loaded && self.config.idle > 0 {
            cx.timer(T_IDLE, self.config.idle.saturating_mul(60_000));
        }
        // It was turned off meanwhile, or is to ask another model.
        self.suit();
    }

    /// Lets go of the model when it isn't the one to ask any more.
    fn suit(&mut self) {
        if self.busy.is_some() || !self.loaded {
            return;
        }
        let wanted = self.config.on
            && self.config.server().is_none()
            && self
                .engine
                .try_lock()
                .is_ok_and(|e| e.as_ref().is_some_and(|e| e.suits(&self.config)));
        if !wanted {
            self.unload();
        }
    }

    /// Lets go of the model's memory.
    fn unload(&mut self) {
        self.loaded = false;
        self.watch = None;
        let e = self.engine.clone();
        // It takes a moment to end.
        std::thread::spawn(move || {
            if let Ok(mut e) = e.try_lock() {
                e.take();
            }
        });
    }

    /// Looks out for what fills the screen, while the model is loaded.
    fn watch_games(&mut self, win: Win) {
        if self.watch.is_some() || !self.config.games {
            return;
        }
        winevent::set_notify(win, FRONT);
        let hook = WinEventHook::install(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND);
        self.watch = hook.ok().map(|h| (h, None));
    }

    /// Something else came to the front, or covers the screen now.
    fn front(&mut self, win: Win) {
        winevent::drain();
        let Some(h) = hwnd::foreground() else { return };
        if let Some((_, cover)) = &mut self.watch {
            // One watch at a time: the old one ends first.
            *cover = None;
            *cover = CoverWatch::start(h, win, FRONT).ok();
        }
        if self.config.games && self.busy.is_none() && monitor::fullscreen_monitor(h).is_some() {
            self.unload();
        }
    }

    fn begin(&mut self) {
        if self.busy.is_some() {
            return;
        }
        self.items.clear();
        self.messages.clear();
        self.file = history::new_path(&history::dir());
        self.number += 1;
        self.scroll = 0.0;
        self.follows = true;
    }

    /// Shows a conversation from before.
    fn open(&mut self, i: usize) {
        let Some(p) = self.listed.get(i).cloned() else {
            return;
        };
        let Some(m) = history::load(&p).filter(|_| self.busy.is_none()) else {
            return;
        };
        self.begin();
        self.file = p;
        self.messages = m;
        for m in &self.messages {
            let t = m.text.clone();
            match m.who {
                Who::User => self.items.push(Item::User(t, None)),
                Who::Helper if !t.trim().is_empty() => self.items.push(Item::Helper(t, None)),
                Who::Note => self.items.push(Item::Small(t, false)),
                _ => {}
            }
        }
    }

    fn run_card(&mut self, cx: &Cx<'_>, i: usize) {
        let Some(Item::Card(action, state)) = self.items.get_mut(i) else {
            return;
        };
        if matches!(state, State::Runs) {
            return;
        }
        let Some(win) = cx.win else { return };
        *state = State::Runs;
        let (action, number, tx) = (action.clone(), self.number, self.words.0.clone());
        let doing = crow_ui::doing::Doing::begin();
        let spawned = std::thread::Builder::new()
            .name("agent-card".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                let r = action.run();
                drop(doing);
                if tx.send(Word::Ran(number, i, r)).is_ok() {
                    win.post(READY, 0, 0);
                }
            });
        if let Err(e) = spawned
            && let Some(Item::Card(_, s)) = self.items.get_mut(i)
        {
            *s = State::Done(Err(e.to_string()));
        }
    }

    fn ran(&mut self, number: u32, i: usize, r: Result<String, String>) {
        if number != self.number {
            return;
        }
        let Some(Item::Card(a, s)) = self.items.get_mut(i) else {
            return;
        };
        if !matches!(a, Action::Open(_)) {
            let came = match &r {
                Ok(t) => t.clone(),
                Err(e) => format!("it didn't work: {e}"),
            };
            let note = format!("I clicked \u{201c}{}\u{201d}: {came}", a.title());
            // The model hears of it with the next question.
            self.messages.push(Message::new(Who::Note, note));
        }
        *s = State::Done(r);
    }

    fn heard(&mut self, cx: &Cx<'_>, w: Word) {
        match w {
            Word::Loading => {
                self.busy = Some("Starting. The first time takes a moment".into());
            }
            Word::Said(Say::Doing(what)) => {
                if what != "Thinking" {
                    self.items.push(Item::Small(what.into(), false));
                }
                self.busy = Some(what.into());
            }
            Word::Said(Say::Text(t)) => match self.items.last_mut() {
                Some(Item::Helper(all, _)) => all.push_str(&t),
                _ if t.trim().is_empty() => {}
                _ => {
                    self.items
                        .push(Item::Helper(t.trim_start().to_string(), None));
                }
            },
            Word::Said(Say::Unsay) => {
                if let Some(Item::Helper(..)) = self.items.last() {
                    self.items.pop();
                }
            }
            Word::Said(Say::Card(a)) => {
                let known = |i: &Item| matches!(i, Item::Card(x, State::Waits) if *x == a);
                if !self.items.iter().any(known) {
                    self.items.push(Item::Card(a, State::Waits));
                }
            }
            Word::Said(Say::OnlyTalks) => self.items.push(Item::Small(
                "This model can't look things up: it only talks".into(),
                false,
            )),
            Word::Done(m, r) => {
                // What the cards came to meanwhile.
                let notes: Vec<Message> = self
                    .messages
                    .iter()
                    .skip_while(|x| x.who != Who::Note)
                    .filter(|x| x.who == Who::Note && !m.contains(x))
                    .cloned()
                    .collect();
                self.messages = m;
                self.messages.extend(notes);
                self.done(cx, r);
            }
            Word::Ran(number, i, r) => self.ran(number, i, r),
        }
    }

    fn set_up(&mut self) {
        if !self.config.on {
            let mut c = Config::load();
            c.on = true;
            if let Err(e) = c.save() {
                self.items
                    .push(Item::Small(format!("It can't be saved: {e}"), true));
            }
            self.look();
            crow_agent::tell();
            if self.blocked.is_none() {
                return;
            }
        }
        self.settings();
    }

    fn settings(&mut self) {
        if let Err(e) = actions::open("crowshell-settings.exe", "agents") {
            self.items
                .push(Item::Small(format!("Settings can't be opened: {e}"), true));
        }
    }

    fn history_menu(&mut self, cx: &mut Cx<'_>) {
        let mut entries = vec![Entry::Header("Earlier".into())];
        let all = history::latest(&history::dir(), 12);
        self.listed.clear();
        for (p, title) in all {
            entries.push(Entry::Rich {
                id: M_OPEN + self.listed.len(),
                glyph: '\u{E8BD}',
                picture: None,
                label: title,
                checked: p == self.file,
                enabled: self.busy.is_none(),
            });
            self.listed.push(p);
        }
        if self.listed.is_empty() {
            entries = vec![Entry::Header("Nothing was asked yet".into())];
        } else {
            entries.push(Entry::Separator);
            entries.push(Entry::Item {
                id: M_CLEAR,
                glyph: '\u{E74D}',
                label: "Clear all\u{2026}".into(),
                danger: true,
            });
        }
        cx.menu(entries, (cx.size.0 - crow_ui::caption::WIDTH - 80.0, 40.0));
    }

    // --- Drawing ---

    fn draw_empty(&self, ui: &mut Ui<'_, '_>, view: Rect) {
        let st = ui.st;
        let w = (view.w - 2.0 * PAD).min(460.0);
        let x = view.x + (view.w - w) / 2.0;
        let mut y = view.y + ((view.h - 400.0) * 0.42).max(8.0);
        let at = Rect::new(x, y, w, 56.0);
        ui.glyph('\u{E99A}', &st.glyph_big, at, ACCENT);
        y += 60.0;
        ui.text(
            "What can I help with?",
            &st.strong_c,
            Rect::new(x, y, w, 26.0),
            TEXT,
        );
        y += 26.0;
        let where_ = match self.config.server() {
            Some(s) => format!("What you ask is sent to {}", s.name),
            None => "Everything stays on this PC".into(),
        };
        ui.text(&where_, &st.small_c, Rect::new(x, y, w, 20.0), MUTED);
        y += 36.0;
        if let Some((why, button)) = &self.blocked {
            let h = ui.r.measure_height(&utf16(why), &st.wrap, w - 40.0);
            let card = Rect::new(x, y, w, h + 88.0);
            ui.c.fill_round_rect(card, 12.0, CARD);
            let t = Rect::new(x + 20.0, y + 18.0, w - 40.0, h + 4.0);
            ui.text(why, &st.wrap, t, TEXT);
            let bw = ui.button_w(button).max(110.0);
            let b = Rect::new(x + w - bw - 18.0, card.bottom() - 50.0, bw, 34.0);
            ui.button(b, button, READY_UP, Kind::Primary);
            return;
        }
        for (i, (glyph, text)) in STARTERS.iter().enumerate() {
            let r = Rect::new(x, y, w, 48.0);
            if r.bottom() > view.bottom() {
                break; // no room for it in a low window
            }
            ui.plate(r, 12.0, (STARTER, i), Kind::Normal);
            let g = Rect::new(r.x + 14.0, r.y, 28.0, r.h);
            ui.glyph(*glyph, &st.glyph, g, MUTED);
            let t = Rect::new(r.x + 54.0, r.y, r.w - 70.0, r.h);
            ui.text(text, &st.body, t, TEXT);
            y += 56.0;
        }
    }

    fn draw_card(ui: &mut Ui<'_, '_>, i: usize, a: &Action, state: &State, r: Rect) {
        let st = ui.st;
        ui.c.fill_round_rect(r, 12.0, CARD);
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, ACCENT.with_alpha(0.35), 1.0);
        let label = a.button();
        let bw = ui.button_w(label).max(84.0);
        let b = Rect::new(r.right() - bw - 14.0, r.y + (r.h - 34.0) / 2.0, bw, 34.0);
        let kind = match state {
            State::Waits => Kind::Primary,
            State::Runs => Kind::Off,
            State::Done(_) => Kind::Normal,
        };
        ui.button(b, label, (RUN, i), kind);
        let g = Rect::new(r.x + 12.0, r.y, 32.0, r.h);
        let (glyph, color) = match (state, a) {
            (State::Done(Ok(_)), _) => ('\u{E73E}', GREEN),
            (State::Done(Err(_)), _) => ('\u{E783}', RED),
            (_, Action::Open(_)) => ('\u{E8A7}', MUTED),
            _ => ('\u{E90F}', MUTED),
        };
        ui.glyph(glyph, &st.glyph, g, color);
        let w = b.x - r.x - 64.0;
        let (sub, color) = match state {
            State::Waits => (a.what().to_string(), MUTED),
            State::Runs => ("\u{2026}".into(), MUTED),
            State::Done(Ok(t)) => (t.clone(), GREEN),
            State::Done(Err(e)) => (format!("It didn't work: {e}"), RED),
        };
        let h = ui.r.measure_height(&utf16(&sub), &st.wrap, w).min(36.0);
        let y = r.y + (r.h - 21.0 - h) / 2.0;
        ui.text(
            &a.title(),
            &st.strong,
            Rect::new(r.x + 54.0, y, w, 20.0),
            TEXT,
        );
        let t = Rect::new(r.x + 54.0, y + 21.0, w, h + 2.0);
        ui.text(&sub, &st.wrap, t, color);
    }

    fn draw_talk(&mut self, ui: &mut Ui<'_, '_>, view: Rect) {
        let w = (view.w - 2.0 * PAD).min(WIDEST);
        let x = view.x + (view.w - w) / 2.0;
        // How tall everything is, and then where.
        let mut all = 10.0;
        let (looks, r) = (&self.looks, ui.r);
        for item in &mut self.items {
            all += match item {
                Item::User(t, kept) => {
                    Rich::fresh(kept, t, w * 0.8 - 28.0, looks, r).height + 18.0 + 14.0
                }
                Item::Helper(t, kept) => Rich::fresh(kept, t, w, looks, r).height + 14.0,
                Item::Small(..) => 28.0,
                Item::Card(..) => CARD_H + 12.0,
            };
        }
        if self.busy.is_some() {
            all += 30.0;
        }
        all += 8.0;
        let most = (all - view.h).max(0.0);
        if self.follows {
            self.scroll = most;
        }
        self.scroll = self.scroll.clamp(0.0, most);
        self.tall = (all, view.h);
        let mut y = view.y + 10.0 - self.scroll;
        let st = ui.st;
        let (items, busy, dots) = (&self.items, &self.busy, self.dots);
        let mut newest = None;
        let mut text = |r: Rect| {
            if r.bottom() > view.y && r.y < view.bottom() {
                newest = Some(app::intersect(r, view));
            }
        };
        ui.clip(view, |ui| {
            for (i, item) in items.iter().enumerate() {
                let top = y;
                match item {
                    Item::User(_, Some(t)) => {
                        let bw = t.widest() + 28.0;
                        let b = Rect::new(x + w - bw, y, bw, t.height + 18.0);
                        ui.c.fill_round_rect(b, 14.0, ACCENT.with_alpha(0.32));
                        t.draw(ui, looks, b.x + 14.0, b.y + 8.0, view);
                        ui.hit(b, (TEXT_AT, i));
                        text(b);
                        y += t.height + 18.0 + 14.0;
                    }
                    Item::Helper(_, Some(t)) => {
                        t.draw(ui, looks, x, y, view);
                        ui.hit(Rect::new(x, y, w, t.height), (TEXT_AT, i));
                        text(Rect::new(x, y, w, t.height));
                        y += t.height + 14.0;
                    }
                    Item::Small(t, bad) => {
                        let g = Rect::new(x, y, 20.0, 20.0);
                        let (glyph, color) = match bad {
                            true => ('\u{E783}', AMBER),
                            false => ('\u{E721}', FAINT),
                        };
                        ui.glyph(glyph, &st.glyph_small, g, color);
                        let at = Rect::new(x + 24.0, y, w - 24.0, 20.0);
                        ui.text(t, &st.small, at, if *bad { AMBER } else { MUTED });
                        y += 28.0;
                    }
                    Item::Card(a, state) => {
                        Self::draw_card(ui, i, a, state, Rect::new(x, y, w, CARD_H));
                        y += CARD_H + 12.0;
                    }
                    _ => {}
                }
                debug_assert!(y >= top);
            }
            if let Some(b) = busy {
                for k in 0..3 {
                    let on = dots % 3 == k;
                    let color = ACCENT.with_alpha(if on { 1.0 } else { 0.35 });
                    ui.c.fill_ellipse(x + 5.0 + k as f32 * 11.0, y + 10.0, 3.5, 3.5, color);
                }
                let at = Rect::new(x + 42.0, y, w - 42.0, 20.0);
                ui.text(b, &st.small, at, MUTED);
            }
        });
        self.newest_at = newest;
        if most > 0.0 {
            ui.scrollbar(view, self.scroll / most, view.h / all, BAR);
        }
    }

    fn drag_bar(&mut self, y: f32) {
        let (all, seen) = self.tall;
        let most = (all - seen).max(0.0);
        let thumb = (seen * seen / all.max(1.0)).max(32.0);
        let part = ((y - TITLE_H - thumb / 2.0) / (seen - thumb).max(1.0)).clamp(0.0, 1.0);
        self.scroll = part * most;
        self.follows = part >= 0.999;
    }

    fn text_of(&self, i: usize) -> Option<&str> {
        match self.items.get(i)? {
            Item::User(t, _) | Item::Helper(t, _) => Some(t),
            _ => None,
        }
    }
}

/// Answers a question: on a thread of its own.
fn think(
    c: &Config,
    engine: &Mutex<Option<Engine>>,
    messages: &mut Vec<Message>,
    stop: &AtomicBool,
    tell: &dyn Fn(Word),
) -> Result<(), String> {
    let may = May {
        look: c.look,
        fixes: c.fixes,
    };
    let mut say = |s: Say| tell(Word::Said(s));
    let words = |e: Failure| match e {
        Failure::Stopped => "Stopped".to_string(),
        e => e.words(),
    };
    if let Some(s) = c.server() {
        let place = Place {
            url: Url::parse(&s.address).ok_or("the address of that PC is wrong")?,
            key: s.secret(),
            far: s.far,
        };
        let model = match s.model.is_empty() {
            false => s.model.clone(),
            true => remote::identify(&place, &s.address, stop)
                .map_err(words)?
                .models
                .first()
                .cloned()
                .ok_or("there is no model on that PC yet")?,
        };
        let a = Ask {
            place: &place,
            model: &model,
            may,
            // How much it remembers is not known: most do this much.
            room: 24_000,
        };
        return chat::talk(&a, messages, stop, &mut say).map_err(words);
    }
    // Nobody else asks it meanwhile.
    let mut e = engine
        .lock()
        .map_err(|_| "it got stuck: close this window")?;
    if !e.as_mut().is_some_and(|e| e.alive() && e.suits(c)) {
        tell(Word::Loading);
        *e = None; // the old one lets go of the memory first
        *e = Some(Engine::start(c, stop)?);
    }
    let e = e.as_ref().ok_or("it is not there")?;
    let a = Ask {
        place: &e.place,
        model: e.model.id,
        may,
        room: e.room(),
    };
    chat::talk(&a, messages, stop, &mut say).map_err(words)
}

/// Answers on the console. What it suggests is said, and not done.
fn ask_here(question: &str) -> Result<(), String> {
    use std::io::Write;
    let mut messages = vec![Message::new(Who::User, question)];
    let tell = |w: Word| match w {
        Word::Loading => println!("(starting)"),
        Word::Said(Say::Doing(what)) => println!("({what})"),
        Word::Said(Say::Text(t)) => {
            print!("{t}");
            let _ = std::io::stdout().flush();
        }
        Word::Said(Say::Card(a)) => println!("[{}: {}]", a.title(), a.what()),
        Word::Said(Say::OnlyTalks) => println!("(it only talks)"),
        _ => {}
    };
    let engine = Mutex::new(None);
    let stop = AtomicBool::new(false);
    let r = think(&Config::load(), &engine, &mut messages, &stop, &tell);
    println!();
    r
}

impl App for Helper {
    fn tabs(&self) -> bool {
        true
    }

    /// The menu of the newest message that is seen (Copy), where Tab is not at one.
    fn menu_at(&self) -> Option<(f32, f32)> {
        self.newest_at.map(|r| (r.x + 8.0, r.y + r.h / 2.0))
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        // The title bar.
        let g = Rect::new(12.0, 6.0, 28.0, 34.0);
        ui.glyph('\u{E99A}', &st.glyph, g, ACCENT);
        let t = Rect::new(44.0, 5.0, 120.0, 36.0);
        ui.text("PC helper", &st.heading, t, TEXT);
        let mut x = w - crow_ui::caption::WIDTH - 8.0;
        for (glyph, id) in [
            ('\u{E713}', SETTINGS),
            ('\u{E81C}', HISTORY),
            ('\u{E710}', NEW),
        ] {
            x -= 36.0;
            ui.icon(Rect::new(x, 7.0, 34.0, 32.0), glyph, id, Kind::Flat(false));
        }
        let tw = ui.width("PC helper", &st.heading);
        let t = Rect::new(52.0 + tw, 6.0, (x - 60.0 - tw).max(0.0), 36.0);
        let who = self.who();
        ui.text(&who, &st.small, t, MUTED);

        let view = Rect::new(0.0, TITLE_H, w, (h - TITLE_H - INPUT_H).max(0.0));
        self.newest_at = None;
        match self.items.is_empty() && self.busy.is_none() {
            true => self.draw_empty(ui, view),
            false => self.draw_talk(ui, view),
        }

        // What one types.
        let bar = Rect::new(0.0, h - INPUT_H, w, INPUT_H);
        ui.c.fill_rect(bar, SIDEBAR_TINT);
        let inner = (w - 2.0 * PAD).min(WIDEST);
        let x = (w - inner) / 2.0;
        let y = bar.y + 14.0;
        let can = self.blocked.is_none();
        let f = Rect::new(x, y, inner - 48.0, 38.0);
        let hint = match (&self.blocked, self.busy.is_some()) {
            (Some((why, _)), _) if !self.items.is_empty() => why.as_str(),
            (Some(_), _) => "",
            (_, true) => "Esc stops it",
            _ => "Ask something about this PC",
        };
        self.field.draw(ui, f, FIELD, can, hint);
        let b = Rect::new(x + inner - 40.0, y, 40.0, 38.0);
        let (glyph, kind) = match (self.busy.is_some(), self.field.text.trim().is_empty()) {
            (true, _) => ('\u{E71A}', Kind::Normal),
            (false, true) => ('\u{E724}', Kind::Off),
            (false, false) if !can => ('\u{E724}', Kind::Off),
            (false, false) => ('\u{E724}', Kind::Primary),
        };
        ui.icon(b, glyph, SEND, kind);

        if self.clearing {
            ui.ask(
                "Clear all conversations?",
                "What you asked and what it answered is forgotten. That can't be undone.",
                &[
                    ("Keep them", KEEP, Kind::Normal),
                    ("Clear", CLEAR, Kind::Danger),
                ],
            );
        }
    }

    fn cursor(&self, _: f32, _: f32, over: Option<Id>) -> Cursor {
        match over {
            Some(FIELD) => Cursor::Text,
            _ => Cursor::Arrow,
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Ready => {
                let all: Vec<Word> = self.words.1.try_iter().collect();
                for w in all {
                    self.heard(cx, w);
                }
            }
            Ev::Timer(T_DOTS) => self.dots += 1,
            Ev::Timer(T_IDLE) => {
                cx.stop(T_IDLE);
                if self.busy.is_none() {
                    self.unload();
                }
            }
            Ev::Focus(true) => {
                let was = self.blocked.take();
                self.look();
                self.suit();
                return was != self.blocked;
            }
            Ev::Posted(m) if m.id == crow_agent::changed() => {
                self.look();
                if !self.config.on {
                    self.stop.store(true, Ordering::Relaxed);
                }
                self.suit();
            }
            Ev::Posted(m) if m.id == FRONT => {
                if let Some(w) = cx.win {
                    self.front(w);
                }
                return false;
            }
            Ev::Click(CLEAR) => {
                history::clear(&history::dir());
                self.clearing = false;
                self.begin();
            }
            Ev::Click(KEEP | SCRIM) => self.clearing = false,
            _ if self.clearing => return false,
            Ev::Click(SEND) if self.busy.is_some() => {
                self.stop.store(true, Ordering::Relaxed);
                self.busy = Some("Stopping".into());
            }
            Ev::Click(SEND) => {
                let t = self.field.text.clone();
                self.field.clear();
                self.ask(cx, &t);
            }
            Ev::Click((STARTER, i)) => {
                if let Some((_, t)) = STARTERS.get(i) {
                    self.ask(cx, t);
                }
            }
            Ev::Click(READY_UP) => self.set_up(),
            Ev::Click(NEW) => self.begin(),
            Ev::Click(HISTORY) => self.history_menu(cx),
            Ev::Click(SETTINGS) => self.settings(),
            Ev::Click((RUN, i)) => self.run_card(cx, i),
            Ev::Down {
                x,
                y,
                id,
                button,
                clicks,
            } => match (id, button) {
                (Some(FIELD), Button::Left) => self.field.press(x, clicks, cx),
                (Some(BAR), Button::Left) => {
                    self.dragging = true;
                    self.drag_bar(y);
                }
                (Some((TEXT_AT, i)), Button::Right) => {
                    self.about = Some(i);
                    cx.menu(
                        vec![Entry::Item {
                            id: M_COPY,
                            glyph: '\u{E8C8}',
                            label: "Copy".into(),
                            danger: false,
                        }],
                        (x, y),
                    );
                }
                _ => return false,
            },
            Ev::Move { x, y } => {
                if self.dragging {
                    self.drag_bar(y);
                    return true;
                }
                return self.field.moved(x, cx);
            }
            Ev::Up { .. } => {
                self.dragging = false;
                self.field.release();
                return false;
            }
            Ev::Leave => {
                self.dragging = false;
                return false;
            }
            Ev::Picked(M_COPY) => {
                let t = self.about.and_then(|i| self.text_of(i));
                return t.is_some_and(|t| cx.copy(t));
            }
            Ev::Picked(M_CLEAR) => self.clearing = self.busy.is_none(),
            Ev::Picked(i) if i >= M_OPEN => self.open(i - M_OPEN),
            Ev::Wheel { notches, .. } => {
                let most = (self.tall.0 - self.tall.1).max(0.0);
                self.scroll = (self.scroll - crow_win32::wheel::by(notches, 64.0, self.tall.1))
                    .clamp(0.0, most);
                self.follows = self.scroll >= most - 1.0;
            }
            Ev::Key(vk) => match vk {
                k if k == VK_RETURN.0 => {
                    if self.busy.is_none() && self.blocked.is_none() {
                        let t = self.field.text.clone();
                        self.field.clear();
                        self.ask(cx, &t);
                    }
                }
                k if k == VK_ESCAPE.0 => {
                    if self.busy.is_none() {
                        return false;
                    }
                    self.stop.store(true, Ordering::Relaxed);
                    self.busy = Some("Stopping".into());
                }
                0x4E if cx.mods.ctrl => self.begin(), // N
                k => return self.field.key(k, cx),
            },
            Ev::Char(c) => {
                if self.blocked.is_some() {
                    return false;
                }
                self.field.char(c, cx.win);
            }
            Ev::Close | Ev::End => {
                self.stop.store(true, Ordering::Relaxed);
                self.watch = None;
                // The engine ends with this process in any case.
                if let Ok(mut e) = self.engine.try_lock() {
                    e.take();
                }
                return false;
            }
            _ => return false,
        }
        true
    }
}

/// A made-up conversation.
fn made_up(h: &mut Helper, what: &str) {
    h.config.model = "qwen3.8-27b".into();
    h.config.on = true;
    h.blocked = None;
    match what {
        "empty" => return,
        "off" => {
            h.blocked = Some(("The PC helper is off".into(), "Turn it on"));
            return;
        }
        "none" => {
            h.config = Config {
                on: true,
                ..Config::default()
            };
            h.blocked = Some((
                "It needs a model first. Settings knows which one suits this PC, and installs \
                 it with one click"
                    .into(),
                "Set it up",
            ));
            return;
        }
        _ => {}
    }
    h.items = vec![
        Item::User("My sound doesn't work".into(), None),
        Item::Small("Looking at the sound".into(), false),
        Item::Helper(
            "Your sound plays on **System (GoXLR)**, and that one is **muted**. Everything \
             else looks right:\n\n- Windows' sound service runs\n- The other devices are at \
             100 %\n\nTurning it on again should do:"
                .into(),
            None,
        ),
        Item::Card(Action::Unmute, State::Waits),
        Item::Helper(
            "If you want it elsewhere, choose another device in Settings:".into(),
            None,
        ),
    ];
    if let Some(a) = Action::open("sound") {
        h.items
            .push(Item::Card(a, State::Done(Ok("It is open".into()))));
    }
    h.items.push(Item::User(
        "Thanks! And what is this svchost.exe that is always there?".into(),
        None,
    ));
    match what {
        "busy" => h.busy = Some("Looking at what is busy".into()),
        _ => h.items.push(Item::Helper(
            "A part of Windows: it runs its *services*, several at a time. `svchost.exe` is \
             fine as long as it is in `C:\\Windows\\System32`."
                .into(),
            None,
        )),
    }
}

fn main() -> ExitCode {
    console::attach_parent();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == install::ARGUMENT) {
        let _com = crow_win32::com::init_mta();
        let r = install::run(args.get(1).map_or("", String::as_str));
        crow_agent::tell();
        return match r {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if args.len() == 2 && args[0] == "--ask" {
        let _com = crow_win32::com::init_mta();
        return match ask_here(&args[1]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let shot = app::snapshot_arg(&mut args);
    let minimized = args.first().is_some_and(|a| a == "--minimized");
    let checking = std::env::var_os("CROWSHELL_TEST_MONITOR").is_some();
    if shot.is_none() && !checking {
        if minimized && !Config::load().on {
            return ExitCode::SUCCESS;
        }
        // One window: an open one comes forward.
        if let Some(open) = Hwnd::find_by_class(crow_agent::WINDOW) {
            if !minimized {
                open.activate();
            }
            return ExitCode::SUCCESS;
        }
    }
    let go = || -> crow_win32::Result<()> {
        let r = Renderer::new()?;
        let mut h = Helper::new(&r)?;
        if let Some(out) = shot {
            made_up(&mut h, args.first().map_or("", String::as_str));
            return app::snapshot(&out, SIZE, &r, &mut h, |_| ());
        }
        let o = app::Options {
            class: crow_agent::WINDOW,
            title: "PC helper".into(),
            size: SIZE,
            min: (380.0, 420.0),
            caption: TITLE_H,
            backend: Backend::Software,
        };
        match minimized {
            true => app::run_minimized(o, r, h),
            false => app::run(o, r, h),
        }
    };
    let end = go();
    // A service that is being restarted starts again.
    while crow_ui::doing::any() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    match end {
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
    fn the_menu_key_copies_the_newest_message() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut h = Helper::new(&r).unwrap();
        let out = std::env::temp_dir().join(format!("crow-agent-menu-{}.png", std::process::id()));
        let mut asked = Vec::new();
        app::snapshot(&out.to_string_lossy(), SIZE, &r, &mut h, |d| {
            // Nothing was said: there is no message to copy.
            asked.push(d.menu_key().map(|m| m.len()));
            made_up(d.app, "");
            let _ = d.draw();
            asked.push(d.menu_key().map(|m| m.len()));
        })
        .unwrap();
        let _ = std::fs::remove_file(&out);
        assert_eq!(asked, [None, Some(1)]);
        // The menu is about the last answer.
        let last = h.items.len() - 1;
        assert_eq!(h.about, Some(last));
        assert!(h.text_of(last).is_some_and(|t| t.contains("svchost")));
    }
}
