//! CrowShell Games: what came with Windows XP and 7. Solitaire (Klondike), FreeCell, Spider,
//! Minesweeper, Hearts and a pinball table, in one window. A game that is not finished is
//! there again the next time.
//!
//! Cards: drag them, or click twice for the best place; the right button sends home all that
//! can go. Ctrl+Z takes back, H hints, Space turns over, F2 or Ctrl+N deals, Esc goes back.
//! Minesweeper: left opens, right flags; on a number the right button (or the middle one, or
//! both) opens what is around it when its mines are flagged. Arrows, Space and F work too.
//! Pinball: the arrow keys (or the mouse's buttons) are the flippers, Space shoots.
//!
//! ```text
//! crowshell-games [solitaire|freecell|spider|minesweeper|hearts|pinball]
//! crowshell-games --snapshot out.png [game] [demo|won|lost]
//! ```

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod cards;
mod hearts;
mod mines;
mod pinball;
mod rules;
mod table;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use crow_render::{Backend, Color, Rect, Renderer};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, MUTED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind as Plate, Ui};
use crow_ui::menu::Entry;
use crow_win32::cursor::Cursor;
use crow_win32::msg::*;
use crow_win32::{console, dpi};

use cards::{Card, Pictures};
use hearts::Hearts;
use mines::{LEVELS, Mines, Phase};
use pinball::Pinball;
use rules::{Kind, Rules};
use table::{Party, Table};

const CLASS: &str = "CrowShell.Games";
const SIZE: (f32, f32) = (1040.0, 720.0);
const TITLE_H: f32 = 46.0;

const HOME: Id = (1, 0);
const TILE: u16 = 2;
const DO: u16 = 3;
pub const PLAY: Id = (4, 0);
const NUMBER: Id = (5, 0);
const ASK: u16 = 6;

/// While something moves.
pub const T_FRAME: usize = 1;
/// The clock of a game.
const T_CLOCK: usize = 2;
const T_SAY: usize = 3;

const C_NEW: usize = 1;
const C_AGAIN: usize = 2;
const C_UNDO: usize = 3;
const C_HINT: usize = 4;
const C_FINISH: usize = 5;
const C_OPTIONS: usize = 6;
const C_NUMBER: usize = 7;
const C_HOME: usize = 8;
const C_DRAW: usize = 10;
const C_SUITS: usize = 20;
const C_LEVEL: usize = 30;
const C_GOOD: usize = 40;

/// Something that counts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum News {
    Played,
    /// And in how many seconds.
    Won(u32),
    /// Won with so many points, of which fewer are better.
    Fewest(u32),
    /// Over, with so many points.
    Score(u32),
}

/// So many of the best scores at pinball are kept.
const SCORES: usize = 5;

/// How long a game has been going on; stands still while one is elsewhere.
#[derive(Clone, Copy, Default, Debug)]
pub struct Clock {
    before: Duration,
    since: Option<Instant>,
}

impl Clock {
    pub fn at(secs: u32) -> Self {
        Self {
            before: Duration::from_secs(secs.into()),
            since: None,
        }
    }

    pub fn start(&mut self, cx: &Cx<'_>) {
        if self.since.is_none() {
            self.since = Some(Instant::now());
            cx.timer(T_CLOCK, 1000);
        }
    }

    pub fn stop(&mut self, cx: &Cx<'_>) {
        if let Some(t) = self.since.take() {
            self.before += t.elapsed();
        }
        cx.stop(T_CLOCK);
    }

    pub fn secs(&self) -> u32 {
        let all = self.before + self.since.map(|t| t.elapsed()).unwrap_or_default();
        all.as_secs() as u32
    }
}

fn time(secs: u32) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Game {
    Solitaire,
    FreeCell,
    Spider,
    Minesweeper,
    Hearts,
    Pinball,
}

impl Game {
    const ALL: [(Self, &'static str, &'static str); 6] = [
        (Self::Solitaire, "Solitaire", "klondike"),
        (Self::FreeCell, "FreeCell", "freecell"),
        (Self::Spider, "Spider", "spider"),
        (Self::Minesweeper, "Minesweeper", "mines"),
        (Self::Hearts, "Hearts", "hearts"),
        (Self::Pinball, "Pinball", "pinball"),
    ];

    fn name(self) -> &'static str {
        Self::ALL[self as usize].1
    }

    fn key(self) -> &'static str {
        Self::ALL[self as usize].2
    }

    fn by_name(s: &str) -> Option<Self> {
        let find =
            |g: &&(Self, &str, &str)| g.1.eq_ignore_ascii_case(s) || g.2.eq_ignore_ascii_case(s);
        Some(Self::ALL.iter().find(find)?.0)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Stats {
    played: u32,
    won: u32,
    /// Seconds (at Hearts and pinball: points); 0 for none yet.
    best: u32,
}

enum Scene {
    Home,
    Cards(Game, Box<Table>),
    Mines(Box<Mines>),
    Hearts(Box<Hearts>),
    Pinball(Box<Pinball>),
}

struct Games {
    scene: Scene,
    start: Option<Game>,
    /// Games that were not finished, as text.
    kept: BTreeMap<&'static str, String>,
    stats: BTreeMap<String, Stats>,
    draw: u8,
    suits: u8,
    level: usize,
    /// How well the others play at Hearts.
    good: bool,
    /// The best at pinball, the most first.
    scores: Vec<u32>,
    /// The deal's number is being typed.
    number: Option<Field>,
    say: Option<String>,
    file: Option<PathBuf>,
    pics: Pictures,
    scale: f32,
    closed: bool,
}

impl Games {
    fn new(start: Option<Game>, file: Option<PathBuf>) -> Self {
        Self {
            scene: Scene::Home,
            start,
            kept: BTreeMap::new(),
            stats: BTreeMap::new(),
            draw: 1,
            suits: 1,
            level: 0,
            good: true,
            scores: Vec::new(),
            number: None,
            say: None,
            file,
            pics: Pictures::default(),
            scale: 1.0,
            closed: false,
        }
    }

    // --- What is kept ---

    fn load(&mut self, s: &str) {
        for line in s.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            if let Some(g) = k.strip_prefix("game.") {
                if let Some(g) = Game::by_name(g) {
                    self.kept.insert(g.key(), v.to_string());
                }
            } else if let Some(g) = k.strip_prefix("stats.") {
                let mut n = v.split(' ').map(|n| n.parse().unwrap_or(0));
                let mut n = || n.next().unwrap_or(0);
                let s = Stats {
                    played: n(),
                    won: n(),
                    best: n(),
                };
                self.stats.insert(g.to_string(), s);
            } else if k == "scores" {
                self.scores = v.split(' ').filter_map(|n| n.parse().ok()).collect();
                self.scores.sort_unstable_by(|a, b| b.cmp(a));
                self.scores.truncate(SCORES);
            } else {
                let n: usize = v.parse().unwrap_or(0);
                match k {
                    "draw" if n == 3 => self.draw = 3,
                    "suits" if matches!(n, 1 | 2 | 4) => self.suits = n as u8,
                    "level" => self.level = n.min(2),
                    "easy" => self.good = n != 1,
                    _ => {}
                }
            }
        }
    }

    fn to_text(&self) -> String {
        let mut s = format!(
            "draw={}\nsuits={}\nlevel={}\n",
            self.draw, self.suits, self.level
        );
        if !self.good {
            s.push_str("easy=1\n");
        }
        if !self.scores.is_empty() {
            let v: Vec<String> = self.scores.iter().map(u32::to_string).collect();
            s.push_str(&format!("scores={}\n", v.join(" ")));
        }
        for (g, st) in &self.stats {
            s.push_str(&format!("stats.{g}={} {} {}\n", st.played, st.won, st.best));
        }
        for (g, t) in &self.kept {
            s.push_str(&format!("game.{g}={t}\n"));
        }
        s
    }

    /// Puts the game that is being played away, to go on with later.
    fn put_away(&mut self) {
        let (key, text) = match &self.scene {
            Scene::Home => return,
            Scene::Cards(g, t) => (g.key(), t.started().then(|| t.to_text())),
            Scene::Mines(m) => ("mines", m.started().then(|| m.to_text())),
            Scene::Hearts(h) => ("hearts", h.started().then(|| h.to_text())),
            Scene::Pinball(p) => ("pinball", p.started().then(|| p.to_text())),
        };
        match text {
            Some(t) => {
                self.kept.insert(key, t);
            }
            None => {
                self.kept.remove(key);
            }
        }
    }

    fn save(&mut self) {
        self.put_away();
        let Some(p) = &self.file else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = p.with_extension("new");
        let r = std::fs::write(&tmp, self.to_text()).and_then(|()| std::fs::rename(&tmp, p));
        if let Err(e) = r {
            eprintln!("{}: {e}", p.display());
        }
    }

    /// Which game's count it is: each way of playing has its own.
    fn variant(&self) -> Option<String> {
        Some(match &self.scene {
            Scene::Home => return None,
            Scene::Cards(g, t) => match g {
                Game::Solitaire => format!("klondike{}", t.rules.draw),
                Game::Spider => format!("spider{}", t.rules.suits),
                _ => g.key().to_string(),
            },
            Scene::Mines(m) => format!("mines{}", m.level),
            Scene::Hearts(_) => "hearts".into(),
            Scene::Pinball(_) => "pinball".into(),
        })
    }

    /// The counts for a game as it is played now.
    fn stats_of(&self, g: Game) -> Stats {
        let key = match g {
            Game::Solitaire => format!("klondike{}", self.draw),
            Game::FreeCell => "freecell".into(),
            Game::Spider => format!("spider{}", self.suits),
            Game::Minesweeper => format!("mines{}", self.level),
            Game::Hearts | Game::Pinball => g.key().into(),
        };
        self.stats.get(&key).copied().unwrap_or_default()
    }

    fn hear(&mut self) {
        let news = match &mut self.scene {
            Scene::Home => None,
            Scene::Cards(_, t) => t.take_news(),
            Scene::Mines(m) => m.take_news(),
            Scene::Hearts(h) => h.take_news(),
            Scene::Pinball(p) => p.take_news(),
        };
        let Some((news, key)) = news.zip(self.variant()) else {
            return;
        };
        let s = self.stats.entry(key).or_default();
        match news {
            News::Played => s.played += 1,
            News::Won(secs) => {
                s.won += 1;
                let secs = secs.max(1);
                if s.best == 0 || secs < s.best {
                    s.best = secs;
                    self.say = Some("Your best time yet".into());
                }
            }
            News::Fewest(n) => {
                s.won += 1;
                let n = n.max(1);
                if s.best == 0 || n < s.best {
                    s.best = n;
                }
            }
            News::Score(n) => {
                if n > s.best {
                    s.best = n;
                    self.say = Some("Your best yet".into());
                }
                self.scores.push(n);
                self.scores.sort_unstable_by(|a, b| b.cmp(a));
                self.scores.truncate(SCORES);
            }
        }
        self.save();
    }

    // --- Going about ---

    fn rules(&self, g: Game) -> Rules {
        Rules {
            kind: match g {
                Game::FreeCell => Kind::FreeCell,
                Game::Spider => Kind::Spider,
                _ => Kind::Klondike,
            },
            draw: self.draw,
            suits: self.suits,
        }
    }

    fn open(&mut self, cx: &Cx<'_>, g: Game) {
        self.leave(cx);
        let kept = self.kept.get(g.key()).cloned();
        self.scene = match g {
            Game::Minesweeper => {
                let m = kept.and_then(|s| Mines::from_text(&s));
                if let Some(m) = &m {
                    self.level = m.level;
                }
                Scene::Mines(Box::new(m.unwrap_or_else(|| Mines::new(self.level))))
            }
            Game::Hearts => {
                let h = kept.and_then(|s| Hearts::from_text(&s));
                if let Some(h) = &h {
                    self.good = h.good;
                }
                let mut h = h.unwrap_or_else(|| Hearts::new(self.good));
                h.wake(cx);
                Scene::Hearts(Box::new(h))
            }
            Game::Pinball => {
                let p = kept.and_then(|s| Pinball::from_text(&s));
                Scene::Pinball(Box::new(p.unwrap_or_else(Pinball::new)))
            }
            _ => {
                let r = self.rules(g);
                let t = kept.and_then(|s| Table::from_text(r.kind, &s));
                if let Some(t) = &t {
                    // The options are those it was begun with.
                    match g {
                        Game::Solitaire => self.draw = t.rules.draw,
                        Game::Spider => self.suits = t.rules.suits,
                        _ => {}
                    }
                }
                let t = t.unwrap_or_else(|| Table::new(r, Table::fresh_seed()));
                Scene::Cards(g, Box::new(t))
            }
        };
        cx.title(&format!("{} - Games", g.name()));
        cx.timer(T_FRAME, 8);
    }

    /// Back to where one chooses.
    fn leave(&mut self, cx: &Cx<'_>) {
        self.clock(|c| c.stop(cx));
        self.save();
        self.scene = Scene::Home;
        self.number = None;
        self.say = None;
        cx.title("Games");
    }

    fn clock(&mut self, f: impl FnOnce(&mut Clock)) {
        match &mut self.scene {
            Scene::Home | Scene::Pinball(_) => {}
            Scene::Cards(_, t) => f(&mut t.clock),
            Scene::Mines(m) => f(&mut m.clock),
            Scene::Hearts(h) => f(&mut h.clock),
        }
    }

    fn playing(&self) -> bool {
        match &self.scene {
            Scene::Home => false,
            Scene::Cards(_, t) => t.started(),
            Scene::Mines(m) => m.started(),
            Scene::Hearts(h) => h.started(),
            Scene::Pinball(p) => p.started(),
        }
    }

    fn deal(&mut self, cx: &Cx<'_>, seed: u32) {
        let (draw, suits) = (self.draw, self.suits);
        if let Scene::Cards(_, t) = &mut self.scene {
            t.rules.draw = draw;
            t.rules.suits = suits;
            t.restart(seed, cx);
        }
        self.say = None;
    }

    fn command(&mut self, cx: &mut Cx<'_>, c: usize) {
        match c {
            C_HOME => self.leave(cx),
            C_NEW => {
                self.clock(|c| c.stop(cx));
                match &mut self.scene {
                    Scene::Mines(m) => **m = Mines::new(self.level),
                    Scene::Hearts(h) => {
                        **h = Hearts::new(self.good);
                        h.wake(cx);
                    }
                    Scene::Pinball(p) => **p = Pinball::new(),
                    _ => self.deal(cx, Table::fresh_seed()),
                }
                self.say = None;
            }
            C_AGAIN => {
                if let Scene::Cards(_, t) = &self.scene {
                    let seed = t.seed;
                    self.deal(cx, seed);
                }
            }
            C_UNDO => {
                if let Scene::Cards(_, t) = &mut self.scene {
                    t.undo(cx);
                }
            }
            C_HINT => {
                if let Scene::Cards(_, t) = &mut self.scene {
                    t.show_hint(cx);
                }
            }
            C_FINISH => {
                if let Scene::Cards(_, t) = &mut self.scene {
                    t.finish(cx);
                }
            }
            C_NUMBER => {
                if let Scene::Cards(_, t) = &self.scene {
                    self.number = Some(Field::with(&t.seed.to_string()));
                }
            }
            C_OPTIONS => self.options(cx),
            c if (C_DRAW..C_DRAW + 4).contains(&c) => {
                self.draw = (c - C_DRAW) as u8;
                self.deal(cx, Table::fresh_seed());
            }
            c if (C_SUITS..C_SUITS + 5).contains(&c) => {
                self.suits = (c - C_SUITS) as u8;
                self.deal(cx, Table::fresh_seed());
            }
            c if (C_LEVEL..C_LEVEL + 3).contains(&c) => {
                self.level = c - C_LEVEL;
                self.command(cx, C_NEW);
            }
            c if (C_GOOD..C_GOOD + 2).contains(&c) => {
                self.good = c == C_GOOD;
                self.command(cx, C_NEW);
            }
            _ => {}
        }
        self.take_word(cx);
    }

    /// What a game has to say, for a while.
    fn take_word(&mut self, cx: &Cx<'_>) {
        let word = match &mut self.scene {
            Scene::Cards(_, t) => t.say.take(),
            Scene::Hearts(h) => h.say.take(),
            _ => None,
        };
        if let Some(s) = word {
            self.say = Some(s);
            cx.timer(T_SAY, 3500);
        }
    }

    fn options(&mut self, cx: &mut Cx<'_>) {
        let item = |id, glyph, label: &str| Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger: false,
        };
        let choice = |id, label: &str, checked| Entry::Rich {
            id,
            glyph: ' ',
            picture: None,
            label: label.into(),
            checked,
            enabled: true,
        };
        let mut v = match &self.scene {
            Scene::Home => return,
            Scene::Cards(..) => vec![
                item(C_NEW, '\u{E710}', "New game\tF2"),
                item(C_AGAIN, '\u{E72C}', "The same game again"),
            ],
            _ => vec![item(C_NEW, '\u{E710}', "New game\tF2")],
        };
        match &self.scene {
            Scene::Cards(Game::FreeCell, _) => {
                v.push(item(C_NUMBER, '\u{E8EF}', "Choose a game by its number…"));
            }
            Scene::Cards(Game::Solitaire, t) => {
                v.push(Entry::Header("A new game, turning over".into()));
                for (n, label) in [(1, "One card"), (3, "Three cards")] {
                    v.push(choice(C_DRAW + n, label, usize::from(t.rules.draw) == n));
                }
            }
            Scene::Cards(_, t) => {
                v.push(Entry::Header("A new game with".into()));
                for (n, label) in [
                    (1, "One suit (easy)"),
                    (2, "Two suits"),
                    (4, "Four suits (hard)"),
                ] {
                    v.push(choice(C_SUITS + n, label, usize::from(t.rules.suits) == n));
                }
            }
            Scene::Mines(m) => {
                v.push(Entry::Header("A new game for".into()));
                for (i, (name, cols, rows, mines)) in LEVELS.into_iter().enumerate() {
                    let label = format!("{name}\t{cols} × {rows}, {mines} mines");
                    v.push(choice(C_LEVEL + i, &label, m.level == i));
                }
            }
            Scene::Hearts(h) => {
                v.push(Entry::Header("A new game against".into()));
                v.push(choice(C_GOOD, "Players who think", h.good));
                v.push(choice(C_GOOD + 1, "Players who don't (easy)", !h.good));
            }
            Scene::Home | Scene::Pinball(_) => {}
        }
        cx.menu(v, (cx.at.0, TITLE_H));
    }

    // --- Drawing ---

    fn draw_home(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let tw = ((w - 120.0) / 3.0).min(460.0);
        let th = ((h - TITLE_H - 90.0) / 2.0).min(270.0);
        let (x0, y0) = (
            (w - 3.0 * tw - 40.0) / 2.0,
            TITLE_H + (h - TITLE_H - 2.0 * th - 20.0) / 2.0 - 8.0,
        );
        for (i, (g, name, key)) in Game::ALL.into_iter().enumerate() {
            let r = Rect::new(
                x0 + (i % 3) as f32 * (tw + 20.0),
                y0 + (i / 3) as f32 * (th + 20.0),
                tw,
                th,
            );
            let id = (TILE, i);
            let hot = ui.hot(id);
            ui.c.fill_round_rect(r, 16.0, if hot { CARD_HOVER } else { CARD });
            let (top, bottom) = felt(g);
            let pic = Rect::new(r.x + 8.0, r.y + 8.0, r.w - 16.0, r.h - 78.0);
            ui.c.fill_round_rect_vgradient(
                pic,
                11.0,
                top.with_alpha(0.75),
                bottom.with_alpha(0.75),
            );
            ui.c.stroke_round_rect(r.inset(0.5, 0.5), 15.5, BORDER, 1.0);
            ui.hit(r, id);
            ui.clip(pic, |ui| self.draw_art(ui, g, pic));
            let t = Rect::new(r.x + 18.0, r.bottom() - 64.0, r.w - 36.0, 28.0);
            ui.text(name, &st.heading, t, TEXT);
            let s = self.stats_of(g);
            let mut line = if s.played == 0 {
                "Not played yet".to_string()
            } else if g == Game::Pinball {
                format!("Played {}", s.played)
            } else {
                format!("Won {} of {}", s.won, s.played)
            };
            if s.best > 0 {
                let best = match g {
                    Game::Hearts => crow_ui::counted(s.best as usize, "point"),
                    Game::Pinball => pinball::sim::number(s.best),
                    _ => time(s.best),
                };
                line.push_str(&format!("  ·  best {best}"));
            }
            let t = Rect::new(r.x + 18.0, r.bottom() - 38.0, r.w - 36.0, 22.0);
            ui.text(&line, &st.small, t, MUTED);
            if self.kept.contains_key(key) {
                let cw = ui.width("Go on", &st.small) + 22.0;
                let c = Rect::new(r.right() - cw - 18.0, r.bottom() - 50.0, cw, 24.0);
                ui.c.fill_round_rect(c, 12.0, ACCENT.with_alpha(0.8));
                ui.text("Go on", &st.small_c, c, TEXT);
            }
        }
    }

    /// A few cards, or fields, to know a game by.
    fn draw_art(&mut self, ui: &mut Ui<'_, '_>, g: Game, r: Rect) {
        if g == Game::Minesweeper {
            let s = (r.h / 4.6).round();
            let mut m = Mines::new(0);
            m.demo(false);
            let w = s * 9.0;
            m.draw(
                ui,
                Rect::new(
                    r.x + (r.w - w) / 2.0 - 16.0,
                    r.y - s * 1.4,
                    w + 32.0,
                    w + 32.0,
                ),
            );
            // The tile is what is clicked.
            ui.hit(r, (TILE, 3));
            return;
        }
        if g == Game::Pinball {
            return pinball::art(ui, r);
        }
        let w = (r.h * 0.5).min(r.w / 3.3).round();
        self.pics.fit(ui.r, w, self.scale);
        if g == Game::Hearts {
            return hearts::art(ui, &mut self.pics, r, w);
        }
        let show: &[(u8, u8)] = match g {
            Game::Solitaire => &[(13, 2), (12, 3), (11, 2), (10, 0)],
            Game::FreeCell => &[(1, 0), (1, 1), (1, 2), (1, 3)],
            _ => &[(13, 3), (12, 3), (11, 3), (10, 3), (9, 3)],
        };
        // Aces side by side, where they have room.
        let side = ((r.w - 20.0 - w) / 3.0 / w).clamp(0.5, 1.1);
        let step = w * if g == Game::FreeCell { side } else { 0.5 };
        let all = step * (show.len() - 1) as f32 + w;
        let x = r.x + (r.w - all) / 2.0;
        for (i, &(rank, suit)) in show.iter().enumerate() {
            let c = Card {
                rank,
                suit,
                deck: 0,
                up: true,
            };
            let at = Rect::new(
                (x + i as f32 * step).round(),
                (r.y + r.h * 0.18).round(),
                w,
                (w * cards::RATIO).round(),
            );
            self.pics.draw(ui.c, ui.r, c, at, 1.0);
        }
    }

    fn draw_bar(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let w = ui.size().0;
        let y = 7.0;
        let name = match &self.scene {
            Scene::Home => {
                let r = Rect::new(18.0, y, 200.0, 32.0);
                return ui.text("Games", &st.heading, r, TEXT);
            }
            Scene::Cards(g, _) => g.name(),
            Scene::Mines(_) => "Minesweeper",
            Scene::Hearts(_) => "Hearts",
            Scene::Pinball(_) => "Pinball",
        };
        ui.icon(
            Rect::new(8.0, y, 34.0, 32.0),
            '\u{E72B}',
            HOME,
            Plate::Flat(false),
        );
        let nw = ui.width(name, &st.heading);
        ui.text(name, &st.heading, Rect::new(52.0, y, nw + 4.0, 32.0), TEXT);
        let mut x = 52.0 + nw + 18.0;
        let mut tools: Vec<(usize, char, &str, bool)> = vec![(C_NEW, '\u{E710}', "New", true)];
        if let Scene::Cards(_, t) = &self.scene {
            tools.push((C_UNDO, '\u{E7A7}', "", t.can_undo()));
            tools.push((C_HINT, '\u{EA80}', "", !t.over));
            if t.can_finish() {
                tools.push((C_FINISH, '\u{E73E}', "Finish", true));
            }
        }
        tools.push((C_OPTIONS, '\u{E712}', "", true));
        for (c, glyph, label, on) in tools {
            let lw = if label.is_empty() {
                0.0
            } else {
                ui.width(label, &st.strong_c) + 8.0
            };
            let r = Rect::new(x, y, 34.0 + lw, 32.0);
            let kind = if on { Plate::Flat(false) } else { Plate::Off };
            let color = if on {
                ui.plate(r, 8.0, (DO, c), kind)
            } else {
                FAINT
            };
            ui.glyph(glyph, &st.glyph, Rect::new(x, y, 34.0, 32.0), color);
            if lw > 0.0 {
                let t = Rect::new(x + 30.0, y, lw + 4.0, 32.0);
                ui.text(label, &st.strong, t, color);
            }
            x += 34.0 + lw + 2.0;
        }
        // How it goes.
        let parts = match &self.scene {
            Scene::Cards(g, t) => {
                let mut v = Vec::new();
                if *g == Game::FreeCell {
                    v.push(format!("Game {}", t.seed));
                }
                v.push(format!(
                    "{} {}",
                    t.moves(),
                    if t.moves() == 1 { "move" } else { "moves" }
                ));
                v.push(time(t.clock.secs()));
                v
            }
            Scene::Mines(m) => vec![format!("{} left", m.left_over()), time(m.clock.secs())],
            Scene::Hearts(h) => vec![h.status(), time(h.clock.secs())],
            Scene::Home | Scene::Pinball(_) => Vec::new(),
        };
        let right = w - crow_ui::caption::WIDTH - 16.0;
        let r = Rect::new(x, y, (right - x).max(0.0), 32.0);
        ui.text(&parts.join("     "), &st.body_r, r, MUTED);
    }

    /// What is said after a game, and in between.
    fn draw_words(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let ended = match &self.scene {
            Scene::Hearts(h) => h.outcome(),
            _ => Default::default(),
        };
        let (title, color) = match &self.scene {
            Scene::Cards(_, t) if t.party == Party::Over => ("You won!", TEXT),
            Scene::Mines(m) if m.phase == Phase::Won => ("All clear!", TEXT),
            Scene::Mines(m) if matches!(m.phase, Phase::Lost(_)) => ("Boom", TEXT),
            Scene::Hearts(h) if h.is_over() => (ended.0.as_str(), TEXT),
            Scene::Pinball(p) if p.is_over() => ("Game over", TEXT),
            _ => {
                if let Some(s) = &self.say {
                    let tw = ui.width(s, &st.body) + 36.0;
                    let r = Rect::new((w - tw) / 2.0, h - 52.0, tw, 36.0);
                    ui.c.fill_round_rect(r, 18.0, Color::rgba(24, 24, 28, 0.92));
                    ui.text(s, &st.body_c, r, TEXT);
                }
                return;
            }
        };
        let line = match &self.scene {
            Scene::Cards(_, t) => {
                format!("{} moves in {}", t.moves(), time(t.clock.secs()))
            }
            Scene::Mines(m) if m.phase == Phase::Won => time(m.clock.secs()),
            Scene::Hearts(_) => ended.1.clone(),
            Scene::Pinball(p) => format!("{} points", pinball::sim::number(p.score())),
            _ => "Better luck next time".into(),
        };
        let line = match &self.say {
            Some(s) => format!("{line}. {s}!"),
            None => line,
        };
        if matches!(self.scene, Scene::Mines(_)) {
            let y = h - 48.0;
            let tw = ui.width(title, &st.heading);
            let lw = ui.width(&line, &st.body);
            let x = (w - tw - lw - 130.0 - 32.0) / 2.0;
            let t = Rect::new(x, y, tw + 4.0, 34.0);
            ui.text(title, &st.heading, t, color);
            let t = Rect::new(x + tw + 14.0, y, lw + 4.0, 34.0);
            ui.text(&line, &st.body, t, MUTED);
            let b = Rect::new(x + tw + lw + 32.0, y, 130.0, 34.0);
            return ui.button(b, "Play again", (DO, C_NEW), Plate::Primary);
        }
        let cw = (ui.width(&line, &st.body) + 60.0).max(330.0);
        let r = Rect::new((w - cw) / 2.0, h - 148.0, cw, 128.0);
        ui.c.shadow(r, 16.0, 6.0, 24.0, Color::rgba(0, 0, 0, 0.5));
        ui.c.fill_round_rect(r, 16.0, Color::rgba(34, 34, 40, 0.97));
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 15.5, BORDER, 1.0);
        ui.hit(r, (ASK, 9));
        let t = Rect::new(r.x + 24.0, r.y + 14.0, cw - 48.0, 28.0);
        ui.text(title, &st.title, t, color);
        let t = Rect::new(r.x + 24.0, r.y + 44.0, cw - 48.0, 24.0);
        ui.text(&line, &st.body, t, MUTED);
        let y = r.bottom() - 48.0;
        ui.button(
            Rect::new(r.x + 22.0, y, 130.0, 34.0),
            "Play again",
            (DO, C_NEW),
            Plate::Primary,
        );
        ui.button(
            Rect::new(r.x + 160.0, y, 130.0, 34.0),
            "Other games",
            HOME,
            Plate::Normal,
        );
    }

    fn draw_number(&mut self, ui: &mut Ui<'_, '_>) {
        let Some(f) = &mut self.number else { return };
        let st = ui.st;
        let (w, _) = ui.size();
        let r = Rect::new((w - 330.0) / 2.0, TITLE_H + 40.0, 330.0, 150.0);
        ui.c.shadow(r, 14.0, 6.0, 24.0, Color::rgba(0, 0, 0, 0.5));
        ui.c.fill_round_rect(r, 14.0, Color::rgba(38, 38, 44, 0.99));
        ui.hit(r, (ASK, 9));
        let t = Rect::new(r.x + 22.0, r.y + 12.0, 280.0, 28.0);
        ui.text("Which game?", &st.heading, t, TEXT);
        let t = Rect::new(r.x + 22.0, r.y + 48.0, 286.0, 36.0);
        f.draw(ui, t, NUMBER, true, "1 to 1000000");
        let y = r.bottom() - 48.0;
        ui.button(
            Rect::new(r.right() - 112.0, y, 90.0, 34.0),
            "Play",
            (ASK, 0),
            Plate::Primary,
        );
        ui.button(
            Rect::new(r.right() - 210.0, y, 90.0, 34.0),
            "Cancel",
            (ASK, 1),
            Plate::Normal,
        );
    }

    fn chosen_number(&mut self, cx: &Cx<'_>) {
        if let Some(n) = self
            .number
            .take()
            .and_then(|f| f.text.trim().parse::<u32>().ok())
            .filter(|n| *n > 0)
        {
            self.deal(cx, n);
        }
    }

    fn key(&mut self, cx: &mut Cx<'_>, vk: u16) -> bool {
        if let Some(f) = &mut self.number {
            match vk {
                k if k == VK_ESCAPE.0 => self.number = None,
                k if k == VK_RETURN.0 => self.chosen_number(cx),
                _ => return f.key(vk, cx),
            }
            return true;
        }
        if cx.mods.alt {
            return false;
        }
        let ctrl = cx.mods.ctrl;
        let letter = vk as u8 as char;
        match (letter, vk) {
            _ if vk == VK_ESCAPE.0 => match self.scene {
                Scene::Home => return false,
                _ => self.leave(cx),
            },
            (_, 0x71) => self.command(cx, C_NEW), // F2
            ('N', _) if ctrl => self.command(cx, C_NEW),
            ('Z', _) if ctrl => self.command(cx, C_UNDO),
            _ if vk == VK_BACK.0 => self.command(cx, C_UNDO),
            ('1'..='6', _) if matches!(self.scene, Scene::Home) => {
                let g = Game::ALL[(vk - 0x31) as usize].0;
                self.open(cx, g);
            }
            _ => {
                let key = Ev::Key(vk);
                match &mut self.scene {
                    Scene::Mines(m) => {
                        let wanted = m.on(&key, cx);
                        self.hear();
                        return wanted;
                    }
                    Scene::Hearts(h) => {
                        let wanted = h.on(&key, cx);
                        self.take_word(cx);
                        self.hear();
                        return wanted;
                    }
                    Scene::Pinball(p) => {
                        let wanted = p.on(&key, cx);
                        self.hear();
                        return wanted;
                    }
                    Scene::Cards(_, t) if letter == 'H' => t.show_hint(cx),
                    Scene::Cards(_, t) if vk == 0x20 => t.draw_cards(cx),
                    _ => return false,
                }
                self.take_word(cx);
                self.hear();
            }
        }
        true
    }
}

/// The color of a game's table, above and below.
fn felt(g: Game) -> (Color, Color) {
    let c = |r, g, b| Color::rgba(r, g, b, 1.0);
    match g {
        Game::Solitaire => (c(32, 116, 78), c(12, 62, 44)),
        Game::FreeCell => (c(30, 92, 134), c(12, 46, 78)),
        Game::Spider => (c(96, 58, 128), c(46, 26, 72)),
        Game::Minesweeper => (c(52, 62, 84), c(26, 32, 46)),
        Game::Hearts => (c(140, 44, 66), c(70, 18, 36)),
        Game::Pinball => (c(50, 54, 120), c(20, 20, 48)),
    }
}

impl App for Games {
    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let (w, h) = ui.size();
        let area = Rect::new(0.0, TITLE_H, w, h - TITLE_H);
        let g = match &self.scene {
            Scene::Home => None,
            Scene::Cards(g, _) => Some(*g),
            Scene::Mines(_) => Some(Game::Minesweeper),
            Scene::Hearts(_) => Some(Game::Hearts),
            Scene::Pinball(_) => Some(Game::Pinball),
        };
        if let Some(g) = g {
            let (top, bottom) = felt(g);
            let a = if ui.opaque { 0.85 } else { 0.62 };
            ui.c.fill_round_rect_vgradient(area, 0.0, top.with_alpha(a), bottom.with_alpha(a));
        }
        let scale = self.scale;
        match &mut self.scene {
            Scene::Home => self.draw_home(ui),
            Scene::Cards(_, t) => t.draw(ui, area, scale),
            // Below it stands how it went.
            Scene::Mines(m) => {
                ui.hit(area, PLAY);
                let board = Rect::new(0.0, TITLE_H, w, h - TITLE_H - 56.0);
                m.draw(ui, board);
            }
            Scene::Hearts(h) => h.draw(ui, area, scale),
            Scene::Pinball(p) => p.draw(ui, area, scale, &self.scores),
        }
        self.draw_bar(ui);
        self.draw_words(ui);
        self.draw_number(ui);
    }

    fn cursor(&self, _x: f32, _y: f32, over: Option<Id>) -> Cursor {
        match over {
            Some(NUMBER) => Cursor::Text,
            _ => Cursor::Arrow,
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        if let Some(w) = cx.win {
            self.scale = w.dpi() as f32 / 96.0;
        }
        let wanted = match ev {
            Ev::Start => {
                if let Some(g) = self.start.take() {
                    self.open(cx, g);
                }
                true
            }
            Ev::Click(HOME) => {
                self.leave(cx);
                true
            }
            Ev::Click((TILE, i)) => {
                self.open(cx, Game::ALL[i].0);
                true
            }
            Ev::Click((DO, c)) | Ev::Picked(c) => {
                self.command(cx, c);
                true
            }
            Ev::Click((ASK, b)) => {
                match b {
                    0 => self.chosen_number(cx),
                    1 => self.number = None,
                    _ => {}
                }
                true
            }
            Ev::Down {
                x,
                id: Some(NUMBER),
                button: Button::Left,
                clicks,
                ..
            } => {
                if let Some(f) = &mut self.number {
                    f.press(x, clicks, cx);
                }
                true
            }
            // Only what is on the table is the game's.
            Ev::Down { id, .. } if id != Some(PLAY) => false,
            Ev::Key(vk) => return self.key(cx, vk),
            Ev::Char(c) => match &mut self.number {
                Some(f) if c.is_ascii_digit() || c.is_control() => {
                    f.char(c, cx.win);
                    true
                }
                _ => false,
            },
            Ev::Timer(T_CLOCK) => self.playing(),
            Ev::Timer(T_SAY) => {
                cx.stop(T_SAY);
                self.say = None;
                true
            }
            Ev::Focus(on) => {
                // Time stands still while one is elsewhere.
                let playing = self.playing();
                self.clock(|c| {
                    if !on {
                        c.stop(cx);
                    } else if playing {
                        c.start(cx);
                    }
                });
                if let Scene::Pinball(p) = &mut self.scene
                    && !on
                {
                    p.pause(cx);
                }
                true
            }
            Ev::Hidden => {
                self.pics.release();
                match &mut self.scene {
                    Scene::Cards(_, t) => t.release(),
                    Scene::Hearts(h) => h.release(),
                    Scene::Pinball(p) => p.release(),
                    _ => {}
                }
                false
            }
            Ev::Close => {
                self.clock(|c| c.stop(cx));
                self.save();
                self.closed = true;
                return false;
            }
            Ev::End => {
                if !self.closed {
                    self.save();
                }
                false
            }
            ev => {
                if let (Some(f), Ev::Move { x, .. }) = (&mut self.number, &ev)
                    && f.moved(*x, cx)
                {
                    return true;
                }
                if let (Some(f), Ev::Up { .. }) = (&mut self.number, &ev) {
                    f.release();
                }
                match &mut self.scene {
                    Scene::Home => {
                        if matches!(ev, Ev::Timer(T_FRAME)) {
                            cx.stop(T_FRAME);
                        }
                        false
                    }
                    Scene::Cards(_, t) => t.on(&ev, cx),
                    Scene::Mines(m) => m.on(&ev, cx),
                    Scene::Hearts(h) => h.on(&ev, cx),
                    Scene::Pinball(p) => p.on(&ev, cx),
                }
            }
        };
        self.take_word(cx);
        self.hear();
        wanted
    }
}

fn snapshot(out: &str, args: &[String]) -> crow_win32::Result<()> {
    let r = Renderer::new()?;
    let mut g = Games::new(None, None);
    g.scale = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .map_or(1.0, |d| d / 96.0);
    g.stats.insert(
        "klondike1".into(),
        Stats {
            played: 10,
            won: 3,
            best: 151,
        },
    );
    if let Some(game) = args.first().and_then(|a| Game::by_name(a)) {
        g.scene = match game {
            Game::Minesweeper => Scene::Mines(Box::new(Mines::new(1))),
            Game::Hearts => Scene::Hearts(Box::new(Hearts::new(true))),
            Game::Pinball => Scene::Pinball(Box::new(Pinball::new())),
            _ => Scene::Cards(game, Box::new(Table::new(g.rules(game), 617))),
        };
        if game == Game::Spider {
            g.suits = 2;
            g.scene = Scene::Cards(game, Box::new(Table::new(g.rules(game), 5)));
        }
    }
    app::snapshot(out, SIZE, &r, &mut g, |d| {
        let demo = args.get(1).map_or("", String::as_str);
        std::thread::sleep(Duration::from_millis(if demo == "deal" {
            300
        } else {
            1800
        }));
        let _ = d.draw();
        match (&mut d.app.scene, demo) {
            (Scene::Hearts(h), "pass") => h.demo(0),
            (Scene::Hearts(h), "demo") => h.demo(4),
            (Scene::Hearts(h), "over") => h.demo(13),
            (Scene::Pinball(p), "demo") => p.demo(26.0),
            (Scene::Mines(m), "demo" | "lost") => m.demo(demo == "lost"),
            (Scene::Cards(_, t), "won") => {
                t.win_now();
                t.bounce_now(&Renderer::new().expect("drawing"), 9.0);
            }
            (Scene::Cards(_, t), "over") => t.win_now(),
            (Scene::Cards(..), "demo") => {
                for _ in 0..12 {
                    d.tell(Ev::Key(b'H'.into()));
                    d.tell(Ev::Key(0x20));
                }
                std::thread::sleep(Duration::from_millis(600));
                let _ = d.draw();
                d.tell(Ev::Key(b'H'.into()));
                std::thread::sleep(Duration::from_millis(200));
            }
            _ => {}
        }
        let _ = d.draw();
    })
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let result = match app::snapshot_arg(&mut args) {
        Some(out) => snapshot(&out, &args),
        None => (|| {
            let file = std::env::var_os("LOCALAPPDATA")
                .map(|d| PathBuf::from(d).join("CrowShell").join("games"));
            let start = args.first().and_then(|a| Game::by_name(a));
            let mut g = Games::new(start, file);
            if let Some(p) = &g.file
                && let Ok(s) = std::fs::read_to_string(p)
            {
                g.load(&s);
            }
            let o = app::Options {
                class: CLASS,
                title: "Games".into(),
                size: SIZE,
                min: (720.0, 520.0),
                caption: TITLE_H,
                backend: Backend::Software,
            };
            app::run(o, Renderer::new()?, g)
        })(),
    };
    match result {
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

    /// Games that were kept, as they were and damaged in every way: they are gone on with, or
    /// new ones are begun.
    #[test]
    fn damaged_games_do_no_harm() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut g = Games::new(None, None);
        let mut x = 0x2545_F491u32;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as usize % n
        };
        let out = std::env::temp_dir().join(format!("crow-games-odd-{}.png", std::process::id()));
        app::snapshot(&out.to_string_lossy(), SIZE, &r, &mut g, |d| {
            let mut mines = Mines::new(1);
            mines.demo(false);
            let mut hearts = Hearts::new(true);
            hearts.demo(5);
            let table = |g: &Games, game| Table::new(g.rules(game), 7).to_text();
            let whole: Vec<(Game, String)> = vec![
                (Game::Solitaire, table(d.app, Game::Solitaire)),
                (Game::FreeCell, table(d.app, Game::FreeCell)),
                (Game::Spider, table(d.app, Game::Spider)),
                (Game::Minesweeper, mines.to_text()),
                (Game::Hearts, hearts.to_text()),
                (Game::Pinball, "1200 2 1 300 3 5 2 1".into()),
            ];
            for round in 0..90 {
                let (game, text) = &whole[next(whole.len())];
                let mut t: Vec<char> = text.chars().collect();
                for _ in 0..if round < 12 { 0 } else { 1 + next(3) } {
                    let (a, b) = (next(t.len()), next(t.len()));
                    match next(6) {
                        0 => t.swap(a, b),
                        1 => drop(t.remove(a)),
                        2 => t.insert(a, t[b]),
                        3 => t.truncate(a.max(1)),
                        // Where one pile ends and the next begins.
                        4 => {
                            if let Some(i) = t.iter().position(|c| ['/', '|', ','].contains(c)) {
                                let j = i + 1 + next(t.len() - i);
                                if let Some(k) = (j..t.len()).find(|k| t[*k] == ',') {
                                    t.swap(i, k);
                                }
                            }
                        }
                        _ => t[a] = ['0', '9', ',', '|', ' ', 'x', 'm', 'F'][next(8)],
                    }
                }
                let t: String = t.into_iter().collect();
                d.app.scene = Scene::Home;
                d.app.kept.insert(game.key(), t);
                d.tell(Ev::Click((
                    TILE,
                    Game::ALL.iter().position(|a| a.0 == *game).unwrap(),
                )));
                let _ = d.draw();
                for _ in 0..30 {
                    let (x, y) = (next(1000) as f32, 46.0 + next(700) as f32);
                    let button = [Button::Left, Button::Right][next(2)];
                    let clicks = 1 + next(2) as u32;
                    d.tell(Ev::Down {
                        x,
                        y,
                        id: Some(PLAY),
                        button,
                        clicks,
                    });
                    let (x, y) = (next(1000) as f32, 46.0 + next(700) as f32);
                    d.tell(Ev::Move { x, y });
                    d.tell(Ev::Up { x, y, button });
                    d.tell(Ev::Timer(T_FRAME));
                    d.mods.ctrl = next(2) == 0;
                    d.tell(Ev::Key(
                        [b'Z', b'H', 0x20, 0x0D, VK_LEFT.0 as u8][next(5)].into(),
                    ));
                    d.mods.ctrl = false;
                }
            }
        })
        .unwrap();
        let _ = std::fs::remove_file(out);
    }

    /// FreeCell's first game, with the mouse.
    #[test]
    fn played_with_the_mouse() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut g = Games::new(None, None);
        g.scene = Scene::Cards(
            Game::FreeCell,
            Box::new(Table::new(g.rules(Game::FreeCell), 1)),
        );
        let out = std::env::temp_dir().join(format!("crow-games-{}.png", std::process::id()));
        app::snapshot(&out.to_string_lossy(), SIZE, &r, &mut g, |d| {
            let moves = |d: &app::Driver<'_, Games>| match &d.app.scene {
                Scene::Cards(_, t) => (t.moves(), t.top(8), t.top(0), t.top(8 + 2)),
                _ => unreachable!(),
            };
            let at = |d: &app::Driver<'_, Games>, p: usize| match &d.app.scene {
                Scene::Cards(_, t) => t.handle(p),
                _ => unreachable!(),
            };
            // The six of spades to a free cell.
            let (_, card, ..) = moves(d);
            assert!(card.is_some_and(|c| c.rank == 6 && c.suit == 3));
            let (a, b) = (at(d, 8), at(d, 0));
            d.drag(&[a, ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0), b]);
            let (n, below, cell, _) = moves(d);
            assert_eq!((n, cell), (1, card));
            assert!(below.is_some_and(|c| c.rank == 6 && c.suit == 1)); // the 6 of diamonds
            // What does not fit goes back.
            let (a, b) = (at(d, 0), at(d, 10));
            d.drag(&[a, b]);
            assert_eq!(moves(d).0, 1);
            d.mods.ctrl = true;
            d.tell(Ev::Key(b'Z'.into()));
            d.mods.ctrl = false;
            let (_, top, cell, _) = moves(d);
            assert_eq!((top, cell), (card, None));
            // Two clicks: the best place, here a cell.
            let _ = d.draw();
            let (x, y) = at(d, 8);
            d.tell(Ev::Down {
                x,
                y,
                id: Some(PLAY),
                button: Button::Left,
                clicks: 2,
            });
            assert_eq!(moves(d).2, card);
        })
        .unwrap();
        let _ = std::fs::remove_file(out);
    }

    #[test]
    fn comes_back() {
        let mut g = Games::new(None, None);
        g.draw = 3;
        g.suits = 4;
        g.stats.insert(
            "mines1".into(),
            Stats {
                played: 4,
                won: 1,
                best: 99,
            },
        );
        g.kept.insert("spider", "1 2 3".into());
        let mut b = Games::new(None, None);
        b.load(&g.to_text());
        assert_eq!((b.draw, b.suits, b.level), (3, 4, 0));
        assert_eq!((b.stats, b.kept), (g.stats, g.kept));
        assert_eq!(time(59), "0:59");
        assert_eq!(time(3725), "1:02:05");
    }
}
