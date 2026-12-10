//! A card game on the table: where the cards lie, how they get there, dragging them, taking
//! moves back, and what happens when it is won.

use std::collections::HashMap;
use std::time::Instant;

use crow_render::{Color, Raster, Rect, Renderer};
use crow_theme::{ACCENT, AMBER, FAINT, TEXT};
use crow_ui::app::{Button, Cx, Ev, Ui};
use crow_win32::PxRect;

use crate::cards::{Card, Pictures, RATIO, Rng};
use crate::rules::{Kind, Move, Role, Rules, State};
use crate::{Clock, News, PLAY, T_FRAME};

/// The time between two cards that are dealt or sent home, in seconds.
const DEAL: f32 = 0.012;
const HOME: f32 = 0.06;
const FRAME_MS: u32 = 8;
/// How long a hint is shown.
const HINT: f32 = 1.6;

/// Where a card is seen, and where it is going.
#[derive(Clone, Copy, Debug)]
struct Look {
    from: (f32, f32),
    to: (f32, f32),
    start: Instant,
    /// Seconds until it goes, and how long it takes.
    wait: f32,
    takes: f32,
    /// Which way up it lies now, and whether it is turning over on its way.
    up: bool,
    turns: bool,
}

impl Look {
    /// How far it is: 0 to 1.
    fn part(&self, now: Instant) -> f32 {
        if self.takes <= 0.0 {
            return 1.0;
        }
        let t = now.saturating_duration_since(self.start).as_secs_f32() - self.wait;
        (t / self.takes).clamp(0.0, 1.0)
    }

    fn at(&self, now: Instant) -> (f32, f32) {
        let t = 1.0 - (1.0 - self.part(now)).powi(3);
        (
            self.from.0 + (self.to.0 - self.from.0) * t,
            self.from.1 + (self.to.1 - self.from.1) * t,
        )
    }
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    pile: usize,
    index: usize,
    /// Where the first card was taken hold of.
    grip: (f32, f32),
    start: (f32, f32),
    at: (f32, f32),
    moved: bool,
}

type Place = (f32, f32);

/// The cards jumping off the table, leaving their traces.
struct Bounce {
    trail: Raster,
    scale: f32,
    pics: Pictures,
    /// Those still to go, and those on their way: place and speed.
    waiting: Vec<(Card, Place)>,
    flying: Vec<(Card, Place, Place)>,
    last: Instant,
    next: f32,
    rng: Rng,
}

/// How far celebrating is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Party {
    None,
    /// The last card is still on its way.
    Soon,
    Now,
    Over,
}

pub struct Table {
    pub rules: Rules,
    pub seed: u32,
    state: State,
    undo: Vec<State>,
    looks: HashMap<usize, Look>,
    pics: Pictures,
    area: Rect,
    /// Width of a card.
    w: f32,
    drag: Option<Drag>,
    hint: Option<(Move, Instant)>,
    finishing: bool,
    /// The last step home.
    stepped: Option<Instant>,
    bounce: Option<Bounce>,
    /// Won.
    pub over: bool,
    pub party: Party,
    pub clock: Clock,
    counted: bool,
    news: Option<News>,
    /// Something to say, such as why a click did nothing.
    pub say: Option<String>,
    smooth: bool,
    scale: f32,
}

impl Table {
    pub fn new(rules: Rules, seed: u32) -> Self {
        Self {
            rules,
            seed,
            state: rules.deal(seed),
            undo: Vec::new(),
            looks: HashMap::new(),
            pics: Pictures::default(),
            area: Rect::default(),
            w: 0.0,
            drag: None,
            hint: None,
            finishing: false,
            stepped: None,
            bounce: None,
            over: false,
            party: Party::None,
            clock: Clock::default(),
            counted: false,
            news: None,
            say: None,
            smooth: crow_win32::access::animations(),
            scale: 1.0,
        }
    }

    pub fn fresh_seed() -> u32 {
        // Numbers people can remember.
        Rng::from_clock().below(1_000_000) as u32 + 1
    }

    /// Deals another game (or the same one).
    pub fn restart(&mut self, seed: u32, cx: &Cx<'_>) {
        let old = std::mem::replace(self, Self::new(self.rules, seed));
        self.pics = old.pics;
        self.clock.stop(cx);
        (self.area, self.w, self.scale) = (old.area, old.w, old.scale);
        if self.w > 0.0 {
            self.deal_out();
        }
        cx.timer(T_FRAME, FRAME_MS);
    }

    /// Lets the cards fly from the stock to their places.
    fn deal_out(&mut self) {
        let now = Instant::now();
        let spots = self.rules.spots();
        let from = match self.rules.kind {
            Kind::FreeCell => (
                self.area.x + self.area.w / 2.0 - self.w / 2.0,
                self.area.bottom() + 20.0,
            ),
            _ => self.spot(0),
        };
        let columns: Vec<usize> = (0..spots.len())
            .filter(|&p| spots[p].role == Role::Column)
            .collect();
        let most = columns.iter().map(|&p| self.state.piles[p].len()).max();
        self.looks.clear();
        let mut n = 0;
        for row in 0..most.unwrap_or(0) {
            for &p in &columns {
                if let Some(c) = self.state.piles[p].get(row) {
                    let look = Look {
                        from,
                        to: self.place(p, row),
                        start: now,
                        wait: n as f32 * DEAL,
                        takes: if self.smooth { 0.26 } else { 0.0 },
                        up: c.up,
                        turns: c.up,
                    };
                    self.looks.insert(c.id(), look);
                    n += 1;
                }
            }
        }
        self.sync(false);
    }

    pub fn take_news(&mut self) -> Option<News> {
        self.news.take()
    }

    pub fn release(&mut self) {
        self.pics.release();
        self.bounce = None;
    }

    pub fn started(&self) -> bool {
        self.state.moves > 0 && !self.rules.won(&self.state)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() && !self.rules.won(&self.state)
    }

    pub fn moves(&self) -> u32 {
        self.state.moves
    }

    // --- Where things are ---

    fn h(&self) -> f32 {
        (self.w * RATIO).round()
    }

    fn fit(&mut self, area: Rect, scale: f32) {
        if (area, scale) == (self.area, self.scale) && self.w > 0.0 {
            return;
        }
        let first = self.w <= 0.0;
        (self.area, self.scale) = (area, scale);
        let cols = self.rules.columns();
        let wide = (area.w - 36.0) / (cols * 1.14 - 0.14);
        let tall = (area.h - 40.0) / (RATIO * 3.7);
        self.w = wide.min(tall).clamp(36.0, 132.0).round();
        self.bounce = None;
        if first && self.state.moves == 0 && self.smooth {
            self.deal_out();
        }
        self.sync(false);
    }

    /// Where the pile `p` is.
    fn spot(&self, p: usize) -> (f32, f32) {
        let s = self.rules.spots()[p];
        let cols = self.rules.columns();
        let step = self.w * 1.14;
        let left = self.area.x + (self.area.w - (cols * step - 0.14 * self.w)) / 2.0;
        let y = self.area.y
            + match s.role {
                Role::Column => 34.0 + self.h(),
                _ => 14.0,
            };
        ((left + s.col * step).round(), y.round())
    }

    /// Where a card of a pile is.
    fn place(&self, p: usize, i: usize) -> (f32, f32) {
        let (x, y) = self.spot(p);
        let v = &self.state.piles[p];
        let (w, h) = (self.w, self.h());
        match self.rules.role(p) {
            Role::Column => {
                let step = |c: &Card| if c.up { 0.27 * h } else { 0.11 * h };
                let all: f32 = v[..v.len().saturating_sub(1)].iter().map(step).sum();
                let room = (self.area.bottom() - 10.0 - y - h).max(h * 0.3);
                let k = (room / all.max(1.0)).min(1.0);
                let down: f32 = v[..i].iter().map(step).sum();
                (x, (y + down * k).round())
            }
            Role::Waste => {
                let shown = usize::from(self.rules.draw).max(1);
                let k = (i + shown).saturating_sub(v.len()).min(shown - 1);
                (x + (k as f32 * 0.26 * w).round(), y)
            }
            Role::Stock if self.rules.kind == Kind::Spider => {
                // As many as there are deals left.
                let deal = (i / 10) as f32;
                (x - (deal * 0.2 * w).round(), y)
            }
            Role::Home if self.rules.kind == Kind::Spider => {
                (x + ((i / 13) as f32 * 0.3 * w).round(), y)
            }
            _ => (x, y),
        }
    }

    /// Sends every card that is not where it belongs there.
    fn sync(&mut self, animate: bool) {
        let now = Instant::now();
        for p in 0..self.state.piles.len() {
            for i in 0..self.state.piles[p].len() {
                let c = self.state.piles[p][i];
                let to = self.place(p, i);
                let still = Look {
                    from: to,
                    to,
                    start: now,
                    wait: 0.0,
                    takes: 0.0,
                    up: c.up,
                    turns: false,
                };
                let look = self.looks.entry(c.id()).or_insert(still);
                if look.to == to && look.up == c.up {
                    continue;
                }
                if !animate || !self.smooth {
                    // On its way already: only the end is another.
                    if look.part(now) < 1.0 && !animate {
                        look.to = to;
                    } else {
                        *look = still;
                    }
                    continue;
                }
                let from = look.at(now);
                let far = ((from.0 - to.0).powi(2) + (from.1 - to.1).powi(2)).sqrt();
                *look = Look {
                    from,
                    to,
                    start: now,
                    wait: 0.0,
                    takes: (0.14 + far / 4500.0).min(0.34),
                    up: c.up,
                    turns: look.up != c.up,
                };
            }
        }
    }

    fn animating(&self) -> bool {
        let now = Instant::now();
        self.finishing
            || self.bounce.is_some()
            || self.looks.values().any(|l| l.part(now) < 1.0)
            || self
                .hint
                .is_some_and(|h| now.duration_since(h.1).as_secs_f32() < HINT)
    }

    /// The card, or at least the pile, at a point.
    fn find(&self, x: f32, y: f32) -> Option<(usize, Option<usize>)> {
        let (w, h) = (self.w, self.h());
        for p in (0..self.state.piles.len()).rev() {
            for i in (0..self.state.piles[p].len()).rev() {
                let (cx, cy) = self.place(p, i);
                if Rect::new(cx, cy, w, h).contains(x, y) {
                    return Some((p, Some(i)));
                }
            }
            let (cx, cy) = self.spot(p);
            if Rect::new(cx, cy, w, h).contains(x, y) {
                return Some((p, None));
            }
        }
        None
    }

    // --- Playing ---

    fn begin(&mut self, cx: &Cx<'_>) {
        self.say = None;
        self.hint = None;
        self.clock.start(cx);
        if !self.counted {
            self.counted = true;
            self.news = Some(News::Played);
        }
    }

    /// After the state changed.
    fn changed(&mut self, cx: &Cx<'_>) {
        self.sync(true);
        cx.timer(T_FRAME, FRAME_MS);
        if self.rules.won(&self.state) && !self.over {
            self.finishing = false;
            self.clock.stop(cx);
            self.over = true;
            self.party = Party::Soon;
            self.undo.clear();
            self.news = Some(News::Won(self.clock.secs()));
        }
    }

    fn play(&mut self, m: Move, cx: &Cx<'_>) -> bool {
        let before = self.state.clone();
        if !self.rules.play(&mut self.state, m) {
            return false;
        }
        self.undo.push(before);
        self.begin(cx);
        self.changed(cx);
        true
    }

    pub fn undo(&mut self, cx: &Cx<'_>) {
        if !self.can_undo() {
            return;
        }
        if let Some(mut s) = self.undo.pop() {
            s.moves = self.state.moves + 1;
            self.state = s;
            self.finishing = false;
            self.hint = None;
            self.say = None;
            self.changed(cx);
        }
    }

    pub fn draw_cards(&mut self, cx: &Cx<'_>) {
        if self.over {
            return;
        }
        let before = self.state.clone();
        match self.rules.draw_cards(&mut self.state) {
            Ok(()) => {
                self.undo.push(before);
                self.begin(cx);
                self.changed(cx);
                if self.rules.kind == Kind::Spider {
                    // One after another.
                    let now = Instant::now();
                    let mut n = 0;
                    for p in &self.state.piles[2..] {
                        if let Some(c) = p.last()
                            && let Some(l) = self.looks.get_mut(&c.id())
                            && l.part(now) < 1.0
                        {
                            l.wait = n as f32 * 0.04;
                            n += 1;
                        }
                    }
                }
            }
            Err(why) if !why.is_empty() => self.say = Some(why.into()),
            Err(_) => {}
        }
    }

    pub fn show_hint(&mut self, cx: &Cx<'_>) {
        if self.over {
            return;
        }
        if let Some(m) = self.rules.hint(&self.state) {
            self.hint = Some((m, Instant::now()));
            cx.timer(T_FRAME, FRAME_MS);
        } else if self.rules.kind != Kind::FreeCell && !self.state.piles[0].is_empty() {
            self.say = Some("Turn over the next cards".into());
        } else if self.rules.kind == Kind::Klondike && !self.state.piles[1].is_empty() {
            self.say = Some("Go through the cards again".into());
        } else {
            self.say = Some("There is nothing left to move. Undo, or deal again.".into());
        }
    }

    pub fn can_finish(&self) -> bool {
        !self.finishing && self.rules.can_finish(&self.state)
    }

    /// Sends home what can go there: all that is left, or what lies free now.
    pub fn finish(&mut self, cx: &Cx<'_>) {
        if self.rules.finish_step(&self.state).is_some() && !self.finishing {
            self.undo.push(self.state.clone());
            self.begin(cx);
            self.finishing = true;
            self.stepped = None;
            cx.timer(T_FRAME, FRAME_MS);
        }
    }

    /// One frame on; whether there will be more.
    fn step(&mut self, cx: &Cx<'_>) -> bool {
        if self.finishing {
            let due = self
                .stepped
                .is_none_or(|t| t.elapsed().as_secs_f32() >= HOME);
            if due {
                match self.rules.finish_step(&self.state) {
                    Some(m) => {
                        self.rules.play(&mut self.state, m);
                        self.stepped = Some(Instant::now());
                        self.changed(cx);
                    }
                    None => self.finishing = false,
                }
            }
        }
        let now = Instant::now();
        if self.party == Party::Soon && self.looks.values().all(|l| l.part(now) >= 1.0) {
            self.party = Party::Over;
            if self.smooth {
                self.start_bounce(cx.r);
            }
        }
        if let Some(b) = &mut self.bounce
            && !b.step(cx.r, self.w, self.area)
        {
            self.stop_bounce();
        }
        self.party == Party::Soon || self.animating()
    }

    fn start_bounce(&mut self, r: &Renderer) {
        let k = self.scale;
        let px = |v: f32| (v * k).round().max(1.0) as u32;
        let Ok(trail) = r.raster(px(self.area.w), px(self.area.h)) else {
            return;
        };
        let mut waiting = Vec::new();
        // Kings first, from each pile in turn.
        for i in (0..104).rev() {
            for p in 0..self.state.piles.len() {
                if let Some(c) = self.state.piles[p].get(i) {
                    waiting.push((Card { up: true, ..*c }, self.place(p, i)));
                }
            }
        }
        waiting.sort_by_key(|(c, _)| c.rank);
        self.bounce = Some(Bounce {
            trail,
            scale: k,
            pics: Pictures::default(),
            waiting,
            flying: Vec::new(),
            last: Instant::now(),
            next: 0.0,
            rng: Rng::from_clock(),
        });
        self.party = Party::Now;
    }

    fn stop_bounce(&mut self) {
        self.bounce = None;
        self.party = Party::Over;
    }

    /// Where dragged cards would go.
    fn target(&self, d: &Drag) -> Option<Move> {
        let (w, h) = (self.w, self.h());
        let at = Rect::new(d.at.0 - d.grip.0, d.at.1 - d.grip.1, w, h);
        (0..self.state.piles.len())
            .map(|to| Move {
                from: d.pile,
                index: d.index,
                to,
            })
            .filter(|m| self.rules.can_drop(&self.state, *m))
            .map(|m| {
                let v = &self.state.piles[m.to];
                let (x, y) = match v.len() {
                    0 => self.spot(m.to),
                    n => self.place(m.to, n - 1),
                };
                let over = crow_ui::app::intersect(at, Rect::new(x, y, w, h * 1.2));
                (m, over.w * over.h)
            })
            .filter(|(_, a)| *a > 0.0)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(m, _)| m)
    }

    pub fn on(&mut self, ev: &Ev, cx: &mut Cx<'_>) -> bool {
        match *ev {
            Ev::Timer(T_FRAME) => {
                if !self.step(cx) {
                    cx.stop(T_FRAME);
                }
            }
            Ev::Down {
                x,
                y,
                button: Button::Left,
                clicks,
                ..
            } => {
                if self.party == Party::Now {
                    self.stop_bounce();
                    return true;
                }
                if self.over || self.finishing {
                    return false;
                }
                let Some((p, i)) = self.find(x, y) else {
                    return true;
                };
                if self.rules.role(p) == Role::Stock {
                    self.draw_cards(cx);
                    return true;
                }
                let Some(i) = i else { return true };
                if clicks >= 2 {
                    if let Some(m) = self.rules.best(&self.state, p, i) {
                        self.play(m, cx);
                    }
                    return true;
                }
                if self.rules.can_lift(&self.state, p, i) {
                    let (cx_, cy_) = self.place(p, i);
                    self.drag = Some(Drag {
                        pile: p,
                        index: i,
                        grip: (x - cx_, y - cy_),
                        start: (x, y),
                        at: (x, y),
                        moved: false,
                    });
                }
            }
            Ev::Down {
                button: Button::Right,
                ..
            } => {
                if !self.over {
                    self.finish(cx);
                }
            }
            Ev::Down { .. } => return false,
            Ev::Move { x, y } => {
                let Some(d) = &mut self.drag else {
                    return false;
                };
                d.at = (x, y);
                d.moved |= (x - d.start.0).abs() + (y - d.start.1).abs() > 4.0;
            }
            Ev::Up { .. } | Ev::Leave => {
                let Some(d) = self.drag.take() else {
                    return false;
                };
                if !d.moved {
                    return true;
                }
                // They go on from where they were let go.
                let now = Instant::now();
                let v = &self.state.piles[d.pile];
                let first = self.place(d.pile, d.index);
                for (i, c) in v.iter().enumerate().skip(d.index) {
                    let (x, y) = self.place(d.pile, i);
                    let from = (
                        d.at.0 - d.grip.0 + x - first.0,
                        d.at.1 - d.grip.1 + y - first.1,
                    );
                    if let Some(l) = self.looks.get_mut(&c.id()) {
                        *l = Look {
                            from,
                            to: (x, y),
                            start: now,
                            wait: 0.0,
                            takes: if self.smooth { 0.2 } else { 0.0 },
                            up: c.up,
                            turns: false,
                        };
                    }
                }
                cx.timer(T_FRAME, FRAME_MS);
                if matches!(ev, Ev::Up { .. })
                    && let Some(m) = self.target(&d)
                {
                    self.play(m, cx);
                }
            }
            _ => return false,
        }
        true
    }

    // --- Drawing ---

    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, area: Rect, scale: f32) {
        self.fit(area, scale);
        let now = Instant::now();
        let (w, h) = (self.w, self.h());
        let radius = w * 0.075;
        ui.hit(area, PLAY);
        self.pics.fit(ui.r, w, scale);
        let dragged = self.drag.filter(|d| d.moved);
        let goal = dragged.and_then(|d| self.target(&d));
        let launched = matches!(self.party, Party::Now | Party::Over);
        // The places.
        for (p, s) in self.rules.spots().into_iter().enumerate() {
            let (x, y) = self.spot(p);
            let r = Rect::new(x, y, w, h);
            let empty = self.state.piles[p].is_empty();
            if !empty && !launched {
                continue;
            }
            if s.role == Role::Waste || (s.role == Role::Home && self.rules.kind == Kind::Spider) {
                continue;
            }
            let white = |a| Color::rgba(255, 255, 255, a);
            ui.c.fill_round_rect(r, radius, Color::rgba(0, 0, 0, 0.16));
            ui.c.stroke_round_rect(r.inset(0.5, 0.5), radius, white(0.18), 1.0);
            match s.role {
                Role::Home => self.pics.letter(ui.c, "A", r, white(0.16)),
                Role::Stock if self.rules.kind == Kind::Klondike => {
                    let st = ui.st;
                    ui.glyph('\u{E72C}', &st.glyph_big, r, FAINT);
                }
                _ => {}
            }
        }
        // The cards: those that lie still, then those on their way.
        let mut moving: Vec<(f32, usize, usize)> = Vec::new();
        for p in 0..self.state.piles.len() {
            let n = self.state.piles[p].len();
            let role = self.rules.role(p);
            for i in 0..n {
                let c = self.state.piles[p][i];
                if launched || dragged.is_some_and(|d| d.pile == p && i >= d.index) {
                    continue;
                }
                let Some(l) = self.looks.get(&c.id()) else {
                    continue;
                };
                if l.part(now) < 1.0 {
                    moving.push((l.wait, p, i));
                    continue;
                }
                // Nothing to be seen of what lies under others.
                let hidden = match (role, self.rules.kind) {
                    (Role::Column, _) => false,
                    (Role::Stock, Kind::Spider) => i % 10 != 9,
                    (Role::Home, Kind::Spider) => i % 13 != 0,
                    (Role::Waste, _) => i + 4 < n,
                    _ => i + 2 < n,
                };
                if !hidden {
                    let at = Rect::new(l.to.0, l.to.1, w, h);
                    self.pics.draw(ui.c, ui.r, c, at, 1.0);
                }
            }
        }
        if let Some((m, when)) = self.hint {
            self.draw_hint(ui, m, now.duration_since(when).as_secs_f32());
        }
        if let Some(m) = goal {
            let v = &self.state.piles[m.to];
            let (x, y) = match v.len() {
                0 => self.spot(m.to),
                n => self.place(m.to, n - 1),
            };
            let r = Rect::new(x, y, w, h).inset(-1.5, -1.5);
            ui.c.stroke_round_rect(r, radius + 1.5, ACCENT, 2.5);
        }
        moving.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        for (_, p, i) in moving {
            let c = self.state.piles[p][i];
            let Some(l) = self.looks.get(&c.id()).copied() else {
                continue;
            };
            let (x, y) = l.at(now);
            let t = l.part(now);
            let (c, turn) = if l.turns {
                let turn = (t * std::f32::consts::PI).cos();
                let up = if turn > 0.0 { !l.up } else { l.up };
                (Card { up, ..c }, turn)
            } else {
                (c, 1.0)
            };
            if l.wait > 0.0 && t <= 0.0 && self.rules.kind == Kind::FreeCell {
                continue; // it is not on the table yet
            }
            let c = if l.wait > 0.0 && t <= 0.0 {
                Card { up: false, ..c }
            } else {
                c
            };
            self.pics
                .draw(ui.c, ui.r, c, Rect::new(x, y, w, h), turn.abs().max(0.02));
        }
        if let Some(d) = dragged {
            let first = self.place(d.pile, d.index);
            let at = (d.at.0 - d.grip.0, d.at.1 - d.grip.1);
            let v = self.state.piles[d.pile][d.index..].to_vec();
            let last = self.place(d.pile, d.index + v.len() - 1);
            let all = Rect::new(at.0, at.1, w, h + last.1 - first.1);
            ui.c.shadow(all, radius, 6.0, 16.0, Color::rgba(0, 0, 0, 0.4));
            for (k, c) in v.into_iter().enumerate() {
                let (x, y) = self.place(d.pile, d.index + k);
                let r = Rect::new(at.0 + x - first.0, at.1 + y - first.1, w, h);
                self.pics.draw(ui.c, ui.r, c, r, 1.0);
            }
        }
        if let Some(b) = &self.bounce {
            // Those that did not jump yet.
            for (c, (x, y)) in &b.waiting[b.waiting.len().saturating_sub(8)..] {
                self.pics.draw(ui.c, ui.r, *c, Rect::new(*x, *y, w, h), 1.0);
            }
            ui.c.raster(&b.trail, area, true);
        }
        if self.rules.kind == Kind::Klondike && !launched {
            // How many are left to turn over.
            let n = self.state.piles[0].len();
            let (x, y) = self.spot(0);
            if n > 0 {
                let st = ui.st;
                let r = Rect::new(x, y + h + 1.0, w, 18.0);
                ui.text(&n.to_string(), &st.small_c, r, TEXT.with_alpha(0.4));
            }
        }
    }

    fn draw_hint(&self, ui: &mut Ui<'_, '_>, m: Move, t: f32) {
        if t >= HINT {
            return;
        }
        let (w, h) = (self.w, self.h());
        let a = (t * std::f32::consts::TAU / 0.8).sin().abs() * 0.9;
        let color = AMBER.with_alpha(a);
        let radius = w * 0.075 + 2.0;
        let from = self.place(m.from, m.index);
        let last = self.place(m.from, self.state.piles[m.from].len() - 1);
        let r = Rect::new(from.0, from.1, w, h + last.1 - from.1);
        ui.c.stroke_round_rect(r.inset(-2.0, -2.0), radius, color, 3.0);
        let to = match self.state.piles[m.to].len() {
            0 => self.spot(m.to),
            n => self.place(m.to, n - 1),
        };
        let r = Rect::new(to.0, to.1, w, h);
        ui.c.stroke_round_rect(r.inset(-2.0, -2.0), radius, color, 3.0);
    }

    // --- Kept for the next time ---

    pub fn to_text(&self) -> String {
        let r = &self.rules;
        let piles: Vec<String> = self
            .state
            .piles
            .iter()
            .map(|p| p.iter().map(|c| c.to_text()).collect::<Vec<_>>().join(","))
            .collect();
        format!(
            "{} {} {} {} {} {}",
            r.draw,
            r.suits,
            self.seed,
            self.clock.secs(),
            self.state.moves,
            piles.join("|")
        )
    }

    pub fn from_text(kind: Kind, s: &str) -> Option<Self> {
        let mut it = s.split(' ');
        let mut n = || it.next()?.parse::<u32>().ok();
        let rules = Rules {
            kind,
            draw: n()? as u8,
            suits: n()? as u8,
        };
        if ![1, 3].contains(&rules.draw) || ![1, 2, 4].contains(&rules.suits) {
            return None;
        }
        let (seed, secs, moves) = (n()?, n()?, n()?);
        let piles: Vec<Vec<Card>> = it
            .next()?
            .split('|')
            .map(|p| {
                p.split(',')
                    .filter(|c| !c.is_empty())
                    .map(Card::parse)
                    .collect::<Option<Vec<_>>>()
            })
            .collect::<Option<Vec<_>>>()?;
        let mut t = Self::new(rules, seed);
        // All the cards have to be there.
        let ids = |p: &[Vec<Card>]| {
            let mut v: Vec<usize> = p.iter().flatten().map(|c| c.id()).collect();
            v.sort_unstable();
            v
        };
        if piles.len() != t.state.piles.len() || ids(&piles) != ids(&t.state.piles) {
            return None;
        }
        t.state = State { piles, moves };
        t.counted = true;
        t.clock = Clock::at(secs);
        Some(t)
    }

    /// The card on top of a pile.
    #[cfg(test)]
    pub fn top(&self, p: usize) -> Option<Card> {
        self.state.piles[p].last().copied()
    }

    /// Where to take hold of the top card of a pile, or of its empty place.
    #[cfg(test)]
    pub fn handle(&self, p: usize) -> (f32, f32) {
        let (x, y) = match self.state.piles[p].len() {
            0 => self.spot(p),
            n => self.place(p, n - 1),
        };
        (x + self.w / 2.0, y + self.h() / 2.0)
    }

    /// Wins it, to look at.
    pub fn win_now(&mut self) {
        let mut all: Vec<Card> = self
            .state
            .piles
            .iter_mut()
            .flat_map(std::mem::take)
            .collect();
        all.sort_by_key(|c| c.rank);
        let homes: Vec<usize> = (0..self.state.piles.len())
            .filter(|&p| self.rules.role(p) == Role::Home)
            .collect();
        for c in all {
            let p = homes[usize::from(c.suit) % homes.len()];
            self.state.piles[p].push(Card { up: true, ..c });
        }
        self.over = true;
        self.party = Party::Over;
        self.sync(false);
    }

    /// The jumping cards as they are after some seconds, to look at.
    pub fn bounce_now(&mut self, r: &Renderer, secs: f32) {
        self.start_bounce(r);
        if let Some(b) = &mut self.bounce {
            b.advance(r, self.w, self.area, secs);
        }
    }
}

impl Bounce {
    fn step(&mut self, r: &Renderer, w: f32, area: Rect) -> bool {
        let dt = self.last.elapsed().as_secs_f32().min(0.1);
        self.last = Instant::now();
        self.advance(r, w, area, dt);
        !self.waiting.is_empty() || !self.flying.is_empty()
    }

    fn advance(&mut self, r: &Renderer, w: f32, area: Rect, dt: f32) {
        const STEP: f32 = 1.0 / 50.0;
        let k = self.scale;
        let h = (w * RATIO).round();
        self.pics.fit(r, w * k, 1.0);
        let mut left = dt;
        while left > 0.0 {
            left -= STEP;
            self.next -= STEP;
            if self.next <= 0.0
                && let Some((c, at)) = self.waiting.pop()
            {
                let speed = (self.rng.unit() * 2.2 + 0.9) * w;
                let way = if self.rng.unit() < 0.5 { -1.0 } else { 1.0 };
                let up = -self.rng.unit() * 2.0 * w;
                self.flying
                    .push((c, (at.0 - area.x, at.1 - area.y), (speed * way, up)));
                self.next = 0.5;
            }
            for (_, at, v) in &mut self.flying {
                v.1 += 9.0 * w * STEP;
                at.0 += v.0 * STEP;
                at.1 += v.1 * STEP;
                if at.1 + h > area.h {
                    at.1 = area.h - h;
                    v.1 = -v.1 * 0.86;
                }
            }
            self.flying.retain(|(_, at, _)| at.0 > -w && at.0 < area.w);
            let Self {
                trail,
                flying,
                pics,
                ..
            } = self;
            let mut touched: Option<PxRect> = None;
            for (_, at, _) in flying.iter() {
                let r = PxRect {
                    left: (at.0 * k) as i32 - 2,
                    top: (at.1 * k) as i32 - 2,
                    right: ((at.0 + w) * k) as i32 + 2,
                    bottom: ((at.1 + h) * k) as i32 + 2,
                };
                touched = Some(touched.map_or(r, |t| PxRect {
                    left: t.left.min(r.left),
                    top: t.top.min(r.top),
                    right: t.right.max(r.right),
                    bottom: t.bottom.max(r.bottom),
                }));
            }
            if let Some(t) = touched {
                trail.draw(t, |c| {
                    for (card, at, _) in flying.iter() {
                        let dst = Rect::new(
                            (at.0 * k).round(),
                            (at.1 * k).round(),
                            (w * k).round(),
                            (w * k * RATIO).round(),
                        );
                        pics.draw(c, r, *card, dst, 1.0);
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_back() {
        let rules = Rules {
            kind: Kind::Spider,
            draw: 1,
            suits: 2,
        };
        let mut t = Table::new(rules, 77);
        t.state.moves = 3;
        let b = Table::from_text(Kind::Spider, &t.to_text()).unwrap();
        assert_eq!((b.state, b.rules, b.seed), (t.state.clone(), rules, 77));
        // A card that is there twice is not a game.
        let s = t.to_text().replacen(',', ",1003,", 1);
        assert!(Table::from_text(Kind::Spider, &s).is_none());
        assert!(Table::from_text(Kind::Klondike, &t.to_text()).is_none());
        assert!(Table::from_text(Kind::Spider, "").is_none());
    }
}
