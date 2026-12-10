//! Hearts, against three crows that play on their own. Who has the fewest points when someone
//! reaches a hundred wins.
//!
//! The others know no more than one would at their place: what they can't see they deal at
//! random, again and again, play each of those hands out, and take the card that went best.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crow_render::{Color, Rect};
use crow_theme::window::BORDER;
use crow_theme::{ACCENT, AMBER, FAINT, MUTED, TEXT};
use crow_ui::app::{Cx, Ev, Id, Kind as Plate, Ui};
use crow_win32::msg::*;

use crate::cards::{Card, Pictures, RATIO, Rng};
use crate::{Clock, News, PLAY, T_FRAME};

/// The player's cards, and the buttons.
const HAND: u16 = 20;
const DO: u16 = 21;
const PASS: Id = (DO, 0);
const NEXT: Id = (DO, 1);

/// Clubs, diamonds, hearts, spades: 13 each, from the ace on.
type C = u8;
const TWO_OF_CLUBS: C = 1;
const QUEEN: C = 3 * 13 + 11;
const HEARTS: u8 = 2;
const NAMES: [&str; 4] = ["You", "Jay", "Rook", "Magpie"];
/// Who has this many has lost.
const END: u32 = 100;
/// Hands that are played out before a card is chosen.
const WORLDS: usize = 28;

fn suit(c: C) -> u8 {
    c / 13
}

/// How high it is: aces are the highest.
fn high(c: C) -> u8 {
    match c % 13 {
        0 => 14,
        n => n + 1,
    }
}

fn points(c: C) -> u32 {
    match c {
        QUEEN => 13,
        c if suit(c) == HEARTS => 1,
        _ => 0,
    }
}

fn card(c: C) -> Card {
    Card {
        rank: c % 13 + 1,
        suit: suit(c),
        deck: 0,
        up: true,
    }
}

/// In the order they are held in: by suit, black and red in turn.
fn order(c: C) -> (u8, u8) {
    ([0, 1, 3, 2][usize::from(suit(c))], high(c))
}

// --- A hand -----------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
struct Round {
    hands: [Vec<C>; 4],
    trick: Vec<(usize, C)>,
    turn: usize,
    points: [u32; 4],
    /// A heart was played.
    broken: bool,
    seen: [bool; 52],
    /// Who showed to have no more of a suit.
    void: [[bool; 4]; 4],
    /// Tricks that were taken.
    tricks: u32,
}

impl Round {
    fn deal(rng: &mut Rng) -> Self {
        let mut deck: Vec<C> = (0..52).collect();
        rng.shuffle(&mut deck);
        let mut hands: [Vec<C>; 4] = Default::default();
        for (h, part) in hands.iter_mut().zip(deck.chunks(13)) {
            h.extend_from_slice(part);
            h.sort_by_key(|c| order(*c));
        }
        let mut r = Self {
            hands,
            trick: Vec::new(),
            turn: 0,
            points: [0; 4],
            broken: false,
            seen: [false; 52],
            void: [[false; 4]; 4],
            tricks: 0,
        };
        r.first();
        r
    }

    /// Whoever has the two of clubs begins.
    fn first(&mut self) {
        let has = |h: &Vec<C>| h.contains(&TWO_OF_CLUBS);
        self.turn = self.hands.iter().position(has).unwrap_or(0);
    }

    fn legal(&self, seat: usize) -> Vec<C> {
        let hand = &self.hands[seat];
        let of = |f: &dyn Fn(C) -> bool| -> Vec<C> {
            let v: Vec<C> = hand.iter().copied().filter(|c| f(*c)).collect();
            if v.is_empty() { hand.clone() } else { v }
        };
        match self.trick.first() {
            None if self.tricks == 0 => of(&|c| c == TWO_OF_CLUBS),
            None if !self.broken => of(&|c| suit(c) != HEARTS),
            None => hand.clone(),
            Some(&(_, led)) if hand.iter().any(|c| suit(*c) == suit(led)) => {
                of(&|c| suit(c) == suit(led))
            }
            // Nothing that counts in the first trick.
            Some(_) if self.tricks == 0 => of(&|c| points(c) == 0),
            Some(_) => hand.clone(),
        }
    }

    fn play(&mut self, c: C) {
        let seat = self.turn;
        self.hands[seat].retain(|x| *x != c);
        if let Some(&(_, led)) = self.trick.first()
            && suit(led) != suit(c)
        {
            self.void[seat][usize::from(suit(led))] = true;
        }
        self.broken |= suit(c) == HEARTS;
        self.seen[usize::from(c)] = true;
        self.trick.push((seat, c));
        self.turn = (seat + 1) % 4;
    }

    /// Who the trick goes to as it lies, and with which card.
    fn best(&self) -> Option<(usize, C)> {
        let led = suit(self.trick.first()?.1);
        let same = self.trick.iter().filter(|(_, c)| suit(*c) == led);
        same.max_by_key(|(_, c)| high(*c)).copied()
    }

    /// Takes a trick that is complete.
    fn take(&mut self) -> Option<usize> {
        let (seat, _) = self.best().filter(|_| self.trick.len() == 4)?;
        self.points[seat] += self.trick.iter().map(|t| points(t.1)).sum::<u32>();
        self.trick.clear();
        self.turn = seat;
        self.tricks += 1;
        Some(seat)
    }

    fn over(&self) -> bool {
        self.trick.is_empty() && self.hands.iter().all(Vec::is_empty)
    }

    /// What everyone gets for it. Who took everything gives it to the others.
    fn result(&self) -> [u32; 4] {
        match self.points.iter().position(|p| *p == 26) {
            Some(moon) => std::array::from_fn(|i| if i == moon { 0 } else { 26 }),
            None => self.points,
        }
    }

    // --- The others ---

    /// A card that is all right, without much thought.
    fn quick(&self, seat: usize) -> C {
        let v = self.legal(seat);
        let lowest = |v: &[C]| v.iter().copied().min_by_key(|c| high(*c));
        let highest = |v: &[C]| v.iter().copied().max_by_key(|c| high(*c));
        let only =
            |f: &dyn Fn(C) -> bool| -> Vec<C> { v.iter().copied().filter(|c| f(*c)).collect() };
        let queen_out = !self.seen[usize::from(QUEEN)];
        let Some((_, top)) = self.best() else {
            // Low, and no spade that would fetch the queen.
            let good = only(&|c| !(queen_out && suit(c) == 3 && high(c) >= 12));
            return lowest(&good).or(lowest(&v)).unwrap_or(v[0]);
        };
        if suit(v[0]) != suit(top) {
            // None of the suit: away with what hurts.
            if v.contains(&QUEEN) {
                return QUEEN;
            }
            let risky = only(&|c| queen_out && suit(c) == 3 && high(c) > 12);
            let hearts = only(&|c| suit(c) == HEARTS);
            return highest(&risky)
                .or(highest(&hearts))
                .or(highest(&v))
                .unwrap_or(v[0]);
        }
        let below = only(&|c| high(c) < high(top));
        if below.contains(&QUEEN) {
            return QUEEN;
        }
        let last = self.trick.len() == 3;
        let worth: u32 = self.trick.iter().map(|t| points(t.1)).sum();
        let rest = only(&|c| c != QUEEN);
        if last && worth == 0 {
            // It costs nothing: the highest goes.
            return highest(&rest).unwrap_or(v[0]);
        }
        let above = if last { highest(&rest) } else { lowest(&rest) };
        highest(&below).or(above).unwrap_or(v[0])
    }

    /// What a player does not know, dealt anew.
    fn guess(&self, seat: usize, rng: &mut Rng) -> Self {
        let mut r = self.clone();
        let mut unknown: Vec<C> = (0..52)
            .filter(|c| !self.seen[usize::from(*c)] && !self.hands[seat].contains(c))
            .collect();
        for attempt in 0..12 {
            rng.shuffle(&mut unknown);
            let mut hands: [Vec<C>; 4] = Default::default();
            hands[seat] = self.hands[seat].clone();
            let mut fits = true;
            for &c in &unknown {
                // Whoever can have it, and has most room.
                let room = |s: usize| self.hands[s].len() - hands[s].len();
                let may = |s: usize| {
                    s != seat
                        && room(s) > 0
                        && (attempt == 11 || !self.void[s][usize::from(suit(c))])
                };
                let who = (0..4).filter(|s| may(*s)).max_by_key(|s| room(*s));
                match who {
                    Some(s) => hands[s].push(c),
                    None => {
                        fits = false;
                        break;
                    }
                }
            }
            if fits {
                r.hands = hands;
                break;
            }
        }
        r
    }

    fn choose(&self, seat: usize, rng: &mut Rng, worlds: usize) -> C {
        let legal = self.legal(seat);
        if legal.len() == 1 || worlds == 0 {
            return self.quick(seat);
        }
        let mut costs = vec![0.0f32; legal.len()];
        for _ in 0..worlds {
            let world = self.guess(seat, rng);
            for (cost, &c) in costs.iter_mut().zip(&legal) {
                let mut w = world.clone();
                w.play(c);
                loop {
                    w.take();
                    if w.hands[w.turn].is_empty() {
                        break;
                    }
                    let c = w.quick(w.turn);
                    w.play(c);
                }
                let r = w.result();
                // What hurts the others is good, a little.
                *cost += r[seat] as f32 * 1.1 - r.iter().sum::<u32>() as f32 * 0.1;
            }
        }
        let best = costs.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1));
        legal[best.map_or(0, |b| b.0)]
    }
}

/// The three cards one would rather not have.
fn worst(hand: &[C]) -> Vec<C> {
    let low = |c: &&C| suit(**c) == 3 && high(**c) < 12;
    let guarded = hand.iter().filter(low).count() >= 4;
    let count = |s: u8| hand.iter().filter(|c| suit(**c) == s).count();
    let danger = |c: C| -> i32 {
        let h = i32::from(high(c));
        match suit(c) {
            3 if h >= 12 && guarded => 8,
            3 if h >= 12 => 90 + i32::from(c == QUEEN) * 10,
            3 => -h,
            HEARTS => (h - 6) * 7,
            // Getting rid of a suit altogether is worth something.
            s => h * 2 + if count(s) <= 3 { 18 } else { 0 },
        }
    };
    let mut v = hand.to_vec();
    v.sort_by_key(|c| std::cmp::Reverse(danger(*c)));
    v.truncate(3);
    v
}

// --- The game ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// Three cards are chosen to give away.
    Pass,
    Play,
    /// How it stands after a hand.
    Scores,
    Over,
}

/// A card on its way.
#[derive(Clone, Copy)]
struct Fly {
    from: (f32, f32),
    to: (f32, f32),
    start: Instant,
}

const FLY: f32 = 0.26;

impl Fly {
    fn part(&self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.start).as_secs_f32() / FLY).clamp(0.0, 1.0)
    }

    fn at(&self, now: Instant) -> (f32, f32) {
        let t = 1.0 - (1.0 - self.part(now)).powi(3);
        (
            self.from.0 + (self.to.0 - self.from.0) * t,
            self.from.1 + (self.to.1 - self.from.1) * t,
        )
    }
}

pub struct Hearts {
    round: Round,
    /// Which hand it is.
    number: u32,
    scores: [u32; 4],
    /// What the last hand brought.
    last: [u32; 4],
    phase: Phase,
    chosen: Vec<C>,
    /// What one was given: it stands out for a moment.
    fresh: Vec<C>,
    /// When the next thing happens by itself.
    next: Option<Instant>,
    /// The trick that was taken, on its way.
    leaving: Option<(Vec<C>, usize, Instant)>,
    flies: HashMap<C, Fly>,
    over: Option<usize>,
    keys: bool,
    rng: Rng,
    /// How well the others play.
    pub good: bool,
    pub clock: Clock,
    news: Option<News>,
    counted: bool,
    pub say: Option<String>,
    big: Pictures,
    small: Pictures,
    smooth: bool,
}

impl Hearts {
    pub fn new(good: bool) -> Self {
        Self::seeded(good, Rng::from_clock())
    }

    fn seeded(good: bool, mut rng: Rng) -> Self {
        Self {
            round: Round::deal(&mut rng),
            number: 0,
            scores: [0; 4],
            last: [0; 4],
            phase: Phase::Pass,
            chosen: Vec::new(),
            fresh: Vec::new(),
            next: None,
            leaving: None,
            flies: HashMap::new(),
            over: None,
            keys: false,
            rng,
            good,
            clock: Clock::default(),
            news: None,
            counted: false,
            say: None,
            big: Pictures::default(),
            small: Pictures::default(),
            smooth: crow_win32::access::animations(),
        }
    }

    pub fn take_news(&mut self) -> Option<News> {
        self.news.take()
    }

    pub fn release(&mut self) {
        self.big.release();
        self.small.release();
    }

    pub fn started(&self) -> bool {
        self.counted && self.phase != Phase::Over
    }

    pub fn is_over(&self) -> bool {
        self.phase == Phase::Over
    }

    pub fn status(&self) -> String {
        format!("Hand {}", self.number + 1)
    }

    /// How it ended: what to say, and everyone's points.
    pub fn outcome(&self) -> (String, String) {
        let mut v: Vec<usize> = (0..4).collect();
        v.sort_by_key(|i| self.scores[*i]);
        let title = match self.scores[0] == self.scores[v[0]] {
            true => "You won!".to_string(),
            false => format!("{} won", NAMES[v[0]]),
        };
        let line: Vec<String> = v
            .iter()
            .map(|&i| format!("{} {}", NAMES[i], self.scores[i]))
            .collect();
        (title, line.join("    "))
    }

    /// Who the cards are given to; nobody every fourth hand.
    fn passes_to(number: u32) -> Option<usize> {
        [Some(1), Some(3), Some(2), None][number as usize % 4]
    }

    fn after(secs: f32) -> Option<Instant> {
        Some(Instant::now() + Duration::from_secs_f32(secs))
    }

    /// It is looked at (again).
    pub fn wake(&mut self, cx: &Cx<'_>) {
        if self.phase == Phase::Play && self.next.is_none() && self.round.turn != 0 {
            self.next = Self::after(0.4);
        }
        cx.timer(T_FRAME, 8);
    }

    fn new_hand(&mut self, cx: &Cx<'_>) {
        self.number += 1;
        self.round = Round::deal(&mut self.rng);
        self.flies.clear();
        self.chosen.clear();
        self.over = None;
        if Self::passes_to(self.number).is_some() {
            self.phase = Phase::Pass;
        } else {
            self.phase = Phase::Play;
            self.next = Self::after(0.9);
        }
        cx.timer(T_FRAME, 8);
    }

    fn pass(&mut self, cx: &Cx<'_>) {
        let Some(to) = Self::passes_to(self.number) else {
            return;
        };
        if self.phase != Phase::Pass || self.chosen.len() != 3 {
            return;
        }
        self.begun();
        self.clock.start(cx);
        let given: [Vec<C>; 4] = std::array::from_fn(|s| match s {
            0 => self.chosen.clone(),
            s => worst(&self.round.hands[s]),
        });
        for (hand, v) in self.round.hands.iter_mut().zip(&given) {
            hand.retain(|c| !v.contains(c));
        }
        for (s, v) in given.iter().enumerate() {
            let hand = &mut self.round.hands[(s + to) % 4];
            hand.extend(v);
            hand.sort_by_key(|c| order(*c));
        }
        self.fresh = given[(4 - to) % 4].clone();
        self.chosen.clear();
        self.round.first();
        self.phase = Phase::Play;
        self.next = Self::after(1.8);
        self.over = None;
        cx.timer(T_FRAME, 8);
    }

    fn begun(&mut self) {
        if !self.counted {
            self.counted = true;
            self.news = Some(News::Played);
        }
    }

    /// Plays one of the player's cards.
    fn lay(&mut self, c: C, cx: &Cx<'_>) {
        if self.phase != Phase::Play || self.round.turn != 0 || self.round.trick.len() == 4 {
            return;
        }
        if !self.round.legal(0).contains(&c) {
            let led = self.round.trick.first().map(|t| suit(t.1));
            let follows = led.is_some_and(|s| self.round.hands[0].iter().any(|c| suit(*c) == s));
            let why = match led {
                _ if follows => "You have to follow suit",
                None if self.round.tricks == 0 => "The two of clubs begins",
                None => "Nobody has played a heart yet, so you can't lead one",
                _ => "Nothing that counts in the first trick",
            };
            self.say = Some(why.into());
            return;
        }
        self.begun();
        self.clock.start(cx);
        self.round.play(c);
        self.fresh.clear();
        self.over = None;
        let full = self.round.trick.len() == 4;
        self.next = Self::after(if full { 0.9 } else { 0.45 });
        cx.timer(T_FRAME, 8);
    }

    /// What happens by itself.
    fn step(&mut self, cx: &Cx<'_>) {
        if self.phase != Phase::Play || self.next.is_none_or(|t| t > Instant::now()) {
            return;
        }
        self.next = None;
        self.fresh.clear();
        if self.round.trick.len() == 4 {
            let cards: Vec<C> = self.round.trick.iter().map(|t| t.1).collect();
            if let Some(seat) = self.round.take() {
                self.leaving = Some((cards, seat, Instant::now()));
            }
            if self.round.over() {
                return self.end_hand(cx);
            }
            if self.round.turn != 0 || self.round.hands[0].len() == 1 {
                self.next = Self::after(0.55);
            }
            return;
        }
        let seat = self.round.turn;
        if seat == 0 {
            // The last card plays itself.
            if let [c] = self.round.hands[0][..] {
                self.lay(c, cx);
            }
            return;
        }
        let worlds = if self.good { WORLDS } else { 0 };
        let c = self.round.choose(seat, &mut self.rng, worlds);
        self.round.play(c);
        self.next = if self.round.trick.len() == 4 {
            Self::after(0.9)
        } else if self.round.turn != 0 || self.round.hands[0].len() == 1 {
            Self::after(0.45)
        } else {
            None
        };
    }

    fn end_hand(&mut self, cx: &Cx<'_>) {
        self.last = self.round.result();
        for (s, l) in self.scores.iter_mut().zip(self.last) {
            *s += l;
        }
        if let Some(m) = self.round.points.iter().position(|p| *p == 26) {
            self.say = Some(match m {
                0 => "You shot the moon: 26 points for everyone else!".into(),
                m => format!("{} shot the moon: 26 points for everyone else", NAMES[m]),
            });
        }
        self.phase = Phase::Scores;
        if self.scores.iter().any(|s| *s >= END) {
            self.phase = Phase::Over;
            self.clock.stop(cx);
            if Some(&self.scores[0]) == self.scores.iter().min() {
                self.news = Some(News::Fewest(self.scores[0]));
            }
        }
    }

    // --- The mouse and the keyboard ---

    fn press(&mut self, i: usize, cx: &Cx<'_>) {
        let Some(&c) = self.round.hands[0].get(i) else {
            return;
        };
        match self.phase {
            Phase::Pass => {
                if let Some(k) = self.chosen.iter().position(|x| *x == c) {
                    self.chosen.remove(k);
                } else if self.chosen.len() < 3 {
                    self.chosen.push(c);
                }
                cx.timer(T_FRAME, 8);
            }
            Phase::Play => self.lay(c, cx),
            _ => {}
        }
    }

    pub fn on(&mut self, ev: &Ev, cx: &mut Cx<'_>) -> bool {
        match *ev {
            Ev::Timer(T_FRAME) => {
                self.step(cx);
                let now = Instant::now();
                let gone = |l: &(Vec<C>, usize, Instant)| now - l.2 > Duration::from_secs_f32(FLY);
                if self.leaving.as_ref().is_some_and(gone) {
                    self.leaving = None;
                }
                let still = self.flies.values().all(|f| f.part(now) >= 1.0);
                if still && self.next.is_none() && self.leaving.is_none() {
                    cx.stop(T_FRAME);
                }
            }
            Ev::Click((HAND, i)) => {
                self.keys = false;
                self.press(i, cx);
            }
            Ev::Click(PASS) => self.pass(cx),
            Ev::Click(NEXT) => self.new_hand(cx),
            Ev::Move { .. } => {
                // What the mouse is over moves.
                cx.timer(T_FRAME, 8);
                if std::mem::take(&mut self.keys) {
                    self.over = None;
                }
            }
            Ev::Key(vk) => {
                let n = self.round.hands[0].len();
                match vk {
                    k if k == VK_RETURN.0 || k == 0x20 => match self.phase {
                        Phase::Scores => self.new_hand(cx),
                        Phase::Pass if k == VK_RETURN.0 && self.chosen.len() == 3 => self.pass(cx),
                        Phase::Over => return false,
                        _ => {
                            if let Some(i) = self.over {
                                self.press(i, cx);
                            }
                        }
                    },
                    k if n > 0 && (k == VK_LEFT.0 || k == VK_RIGHT.0) => {
                        self.keys = true;
                        self.over = Some(match (self.over, k == VK_RIGHT.0) {
                            (None, _) => 0,
                            (Some(i), true) => (i + 1).min(n - 1),
                            (Some(i), false) => i.saturating_sub(1),
                        });
                        cx.timer(T_FRAME, 8);
                    }
                    _ => return false,
                }
            }
            _ => return false,
        }
        true
    }

    // --- Drawing ---

    /// Where a card is now, on its way to a place; it comes from `origin` if it is new.
    fn fly(&mut self, c: C, to: (f32, f32), origin: (f32, f32), now: Instant) -> (f32, f32) {
        if !self.smooth {
            return to;
        }
        let f = self.flies.entry(c).or_insert(Fly {
            from: origin,
            to,
            start: now,
        });
        if f.to != to {
            *f = Fly {
                from: f.at(now),
                to,
                start: now,
            };
        }
        f.at(now)
    }

    /// Where the players are, for cards that come and go.
    fn seat(area: Rect, w: f32, seat: usize) -> (f32, f32) {
        let h = w * RATIO;
        let mx = area.x + area.w / 2.0 - w / 2.0;
        let my = area.y + area.h * 0.42 - h / 2.0;
        match seat {
            0 => (mx, area.bottom() - h * 0.6),
            1 => (area.x + 10.0, my),
            2 => (mx, area.y + 4.0),
            _ => (area.right() - w - 10.0, my),
        }
    }

    fn draw_others(&mut self, ui: &mut Ui<'_, '_>, area: Rect, sw: f32) {
        let sh = (sw * RATIO).round();
        let back = Card {
            up: false,
            ..card(0)
        };
        let (mx, my) = (area.x + area.w / 2.0, area.y + area.h * 0.42);
        for seat in 1..4 {
            let n = self.round.hands[seat].len();
            for i in 0..n {
                let k = i as f32 - (n as f32 - 1.0) / 2.0;
                let (x, y) = match seat {
                    1 => (area.x + 16.0, my + k * sh * 0.17 - sh / 2.0),
                    2 => (mx + k * sw * 0.34 - sw / 2.0, area.y + 10.0),
                    _ => (area.right() - sw - 16.0, my + k * sh * 0.17 - sh / 2.0),
                };
                let r = Rect::new(x.round(), y.round(), sw, sh);
                self.small.draw(ui.c, ui.r, back, r, 1.0);
            }
            let (x, y) = match seat {
                1 => (area.x + 26.0 + sw, my - 22.0),
                2 => (mx - sw * 2.8 - 126.0, area.y + 10.0 + sh / 2.0 - 22.0),
                _ => (area.right() - sw - 26.0 - 112.0, my - 22.0),
            };
            self.plate(ui, seat, Rect::new(x, y, 112.0, 44.0));
        }
    }

    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, area: Rect, scale: f32) {
        let now = Instant::now();
        let st = ui.st;
        ui.hit(area, PLAY);
        let w = ((area.w - 150.0) / 8.2)
            .min(area.h / 6.0)
            .clamp(44.0, 104.0)
            .round();
        let h = (w * RATIO).round();
        let sw = (w * 0.62).round();
        self.big.fit(ui.r, w, scale);
        self.small.fit(ui.r, sw, scale);
        self.draw_others(ui, area, sw);
        let mine = Rect::new(area.x + 16.0, area.bottom() - 58.0, 112.0, 44.0);
        self.plate(ui, 0, mine);
        // The trick.
        let (mx, my) = (area.x + area.w / 2.0, area.y + area.h * 0.42);
        let spot = |seat: usize| {
            let (dx, dy) = [(0.0, 0.42), (-0.9, 0.06), (0.0, -0.42), (0.9, -0.06)][seat];
            (
                (mx + dx * w - w / 2.0).round(),
                (my + dy * h - h / 2.0).round(),
            )
        };
        for (seat, c) in self.round.trick.clone() {
            let (x, y) = self.fly(c, spot(seat), Self::seat(area, w, seat), now);
            let r = Rect::new(x, y, w, h);
            self.big.draw(ui.c, ui.r, card(c), r, 1.0);
        }
        if let Some((cards, seat, since)) = self.leaving.clone() {
            let gone = (now.duration_since(since).as_secs_f32() / FLY).min(1.0);
            // They get smaller on their way.
            let k = 1.0 - 0.6 * gone;
            for c in cards.into_iter().filter(|_| gone < 1.0) {
                let (x, y) = self.fly(c, Self::seat(area, w, seat), spot(seat), now);
                let at = Rect::new(
                    x + w * (1.0 - k) / 2.0,
                    y + h * (1.0 - k) / 2.0,
                    w * k,
                    h * k,
                );
                self.big.draw(ui.c, ui.r, card(c), at, 1.0);
            }
        }
        let y0 = area.bottom() - h - 12.0;
        let my_turn =
            self.phase == Phase::Play && self.round.turn == 0 && self.round.trick.len() < 4;
        self.draw_hand(ui, area, (w, h), my_turn, now);
        match self.phase {
            Phase::Pass => {
                let who = NAMES[Self::passes_to(self.number).unwrap_or(1)];
                let y = y0 - 78.0;
                if self.chosen.len() < 3 {
                    let t = Rect::new(area.x, y, area.w, 26.0);
                    let text = format!("Choose three cards for {who}");
                    ui.text(&text, &st.body_c, t, TEXT);
                } else {
                    let b = Rect::new(mx - 80.0, y - 4.0, 160.0, 36.0);
                    ui.button(b, &format!("Give to {who}"), PASS, Plate::Primary);
                }
            }
            Phase::Scores => self.draw_scores(ui, (mx, my)),
            _ if my_turn && self.round.tricks == 0 && self.round.trick.is_empty() => {
                let t = Rect::new(area.x, y0 - 44.0, area.w, 26.0);
                ui.text("You begin, with the two of clubs", &st.body_c, t, MUTED);
            }
            _ => {}
        }
    }

    fn draw_hand(
        &mut self,
        ui: &mut Ui<'_, '_>,
        area: Rect,
        (w, h): (f32, f32),
        my_turn: bool,
        now: Instant,
    ) {
        let legal = if my_turn {
            self.round.legal(0)
        } else {
            Vec::new()
        };
        let hand = self.round.hands[0].clone();
        let n = hand.len();
        let step = (w * 0.56).min((area.w - 290.0 - w) / 12.0);
        let all = step * (n.max(1) - 1) as f32 + w;
        let x0 = area.x + (area.w - all) / 2.0;
        let y0 = area.bottom() - h - 12.0;
        for (i, c) in hand.into_iter().enumerate() {
            let left = x0 + i as f32 * step;
            let here = self.over == Some(i) && self.keys;
            let hot = here || ui.hot((HAND, i)) && !self.keys;
            let can = self.phase == Phase::Pass || legal.contains(&c);
            let lift = if self.chosen.contains(&c) || self.fresh.contains(&c) {
                24.0
            } else if hot && can {
                10.0
            } else {
                0.0
            };
            let to = (left.round(), y0 - lift);
            let (x, y) = self.fly(c, to, Self::seat(area, w, 0), now);
            let r = Rect::new(x, y, w, h);
            self.big.draw(ui.c, ui.r, card(c), r, 1.0);
            if my_turn && !can {
                ui.c.fill_round_rect(r, w * 0.075, Color::rgba(0, 0, 0, 0.38));
            }
            if here {
                ui.c.stroke_round_rect(r, w * 0.075, ACCENT, 2.0);
            }
            // What is seen of it is what is clicked, wherever it was lifted to.
            let hw = if i + 1 == n { w } else { step };
            let hit = Rect::new(left, y0 - 8.0, hw, area.bottom() - y0 + 8.0);
            ui.hit(hit, (HAND, i));
        }
    }

    /// Who it is and how they stand.
    fn plate(&self, ui: &mut Ui<'_, '_>, seat: usize, r: Rect) {
        let st = ui.st;
        let on = self.phase == Phase::Play
            && self.round.turn == seat
            && self.round.trick.len() < 4
            && self.leaving.is_none();
        ui.c.fill_round_rect(r, 10.0, Color::rgba(0, 0, 0, 0.26));
        if on {
            ui.c.stroke_round_rect(r.inset(0.5, 0.5), 9.5, ACCENT, 1.5);
        }
        let t = Rect::new(r.x + 12.0, r.y + 4.0, r.w - 20.0, 18.0);
        ui.text(NAMES[seat], &st.strong, t, TEXT);
        let now = self.round.points[seat];
        let line = if now > 0 && self.phase == Phase::Play {
            format!("{}  + {now}", self.scores[seat])
        } else {
            crow_ui::counted(self.scores[seat] as usize, "point")
        };
        let t = Rect::new(r.x + 12.0, r.y + 22.0, r.w - 20.0, 18.0);
        let color = if now >= 13 { AMBER } else { MUTED };
        ui.text(&line, &st.small, t, color);
    }

    fn draw_scores(&self, ui: &mut Ui<'_, '_>, at: (f32, f32)) {
        let st = ui.st;
        let r = Rect::new(at.0 - 170.0, at.1 - 120.0, 340.0, 260.0);
        ui.c.shadow(r, 16.0, 6.0, 24.0, Color::rgba(0, 0, 0, 0.5));
        ui.c.fill_round_rect(r, 16.0, Color::rgba(34, 34, 40, 0.97));
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 15.5, BORDER, 1.0);
        ui.hit(r, (DO, 9));
        let t = Rect::new(r.x + 24.0, r.y + 14.0, 290.0, 28.0);
        ui.text(&format!("Hand {}", self.number + 1), &st.heading, t, TEXT);
        let least = self.scores.iter().min().copied().unwrap_or(0);
        for (seat, name) in NAMES.into_iter().enumerate() {
            let y = r.y + 50.0 + seat as f32 * 34.0;
            let t = Rect::new(r.x + 24.0, y, 292.0, 30.0);
            let style = match self.scores[seat] == least {
                true => &st.strong,
                false => &st.body,
            };
            ui.text(name, style, t, TEXT);
            let l = Rect::new(r.x + 130.0, y, 90.0, 30.0);
            let got = self.last[seat];
            let color = if got == 0 { FAINT } else { MUTED };
            ui.text(&format!("+ {got}"), &st.body_r, l, color);
            ui.text(&self.scores[seat].to_string(), &st.body_r, t, TEXT);
        }
        let b = Rect::new(r.x + 24.0, r.bottom() - 54.0, 140.0, 36.0);
        ui.button(b, "Next hand", NEXT, Plate::Primary);
        let t = Rect::new(b.right() + 14.0, b.y, 140.0, 36.0);
        ui.text("Until someone has 100", &st.small, t, FAINT);
    }

    // --- Kept for the next time ---

    pub fn to_text(&self) -> String {
        let list = |v: &[u32]| {
            let v: Vec<String> = v.iter().map(u32::to_string).collect();
            v.join(",")
        };
        let cards = |v: &[C]| list(&v.iter().map(|c| u32::from(*c)).collect::<Vec<_>>());
        let r = &self.round;
        let hands: Vec<String> = r.hands.iter().map(|h| cards(h)).collect();
        let trick: Vec<C> = r.trick.iter().map(|t| t.1).collect();
        let seen: Vec<C> = (0..52).filter(|c| r.seen[usize::from(*c)]).collect();
        let void: Vec<u32> = (0..16).map(|i| u32::from(r.void[i / 4][i % 4])).collect();
        let head = [
            self.phase as u32,
            self.number,
            r.turn as u32,
            r.tricks,
            u32::from(r.broken),
            u32::from(self.good),
            self.clock.secs(),
        ];
        [
            list(&head),
            list(&self.scores),
            list(&self.last),
            list(&r.points),
            hands.join("/"),
            cards(&trick),
            cards(&seen),
            list(&void),
        ]
        .join("|")
    }

    pub fn from_text(s: &str) -> Option<Self> {
        let list = |s: &str| -> Option<Vec<u32>> {
            let parts = s.split(',').filter(|p| !p.is_empty());
            parts.map(|p| p.parse().ok()).collect()
        };
        let cards = |s: &str| -> Option<Vec<C>> {
            let one = |n: u32| u8::try_from(n).ok().filter(|n| *n < 52);
            list(s)?.into_iter().map(one).collect()
        };
        let four = |s: &str| <[u32; 4]>::try_from(list(s)?).ok();
        let part: Vec<&str> = s.split('|').collect();
        let [head, scores, last, points, hands, trick, seen, void] = part[..] else {
            return None;
        };
        let [phase, number, turn, tricks, broken, good, secs] = list(head)?[..] else {
            return None;
        };
        let hands: Vec<Vec<C>> = hands.split('/').map(cards).collect::<Option<_>>()?;
        let (trick, void, seen) = (cards(trick)?, list(void)?, cards(seen)?);
        let turn = turn as usize;
        if turn > 3 || trick.len() > 4 || void.len() != 16 || tricks > 13 {
            return None;
        }
        // Every card is somewhere, once.
        let mut all: Vec<C> = hands.concat();
        all.extend(&seen);
        all.sort_unstable();
        if all != (0..52).collect::<Vec<C>>() {
            return None;
        }
        // Those who played a card of this trick have one less.
        let played =
            |seat: usize| (0..trick.len()).any(|i| (turn + 4 - trick.len() + i) % 4 == seat);
        let right = |(seat, hand): (usize, &Vec<C>)| {
            hand.len() + tricks as usize + usize::from(played(seat)) == 13
        };
        if !hands.iter().enumerate().all(right) || !trick.iter().all(|c| seen.contains(c)) {
            return None;
        }
        let (points, scores, last) = (four(points)?, four(scores)?, four(last)?);
        if points.iter().chain(&last).any(|n| *n > 26) || scores.iter().any(|n| *n > 1000) {
            return None;
        }
        let mut g = Self::new(good == 1);
        g.round = Round {
            hands: hands.try_into().ok()?,
            // Whose turn it is tells who played.
            trick: (0..trick.len())
                .map(|i| ((turn + 4 - trick.len() + i) % 4, trick[i]))
                .collect(),
            turn,
            points,
            broken: broken == 1,
            seen: std::array::from_fn(|c| seen.contains(&(c as C))),
            void: std::array::from_fn(|s| std::array::from_fn(|k| void[s * 4 + k] == 1)),
            tricks,
        };
        g.number = number;
        (g.scores, g.last) = (scores, last);
        g.phase = match phase {
            0 => Phase::Pass,
            1 => Phase::Play,
            2 => Phase::Scores,
            _ => return None,
        };
        let waits = g.round.turn != 0 || g.round.trick.len() == 4 || g.round.hands[0].len() == 1;
        if g.phase == Phase::Play && waits {
            g.next = Self::after(0.9);
        }
        g.clock = Clock::at(secs);
        g.counted = true;
        Some(g)
    }

    /// Something to look at: so many tricks were played.
    pub fn demo(&mut self, tricks: u32) {
        *self = Self::seeded(true, Rng(21));
        self.smooth = false;
        if tricks == 0 {
            self.chosen = worst(&self.round.hands[0]);
            return;
        }
        self.phase = Phase::Play;
        self.counted = true;
        self.scores = [17, 31, 8, 22];
        while self.round.tricks < tricks {
            let seat = self.round.turn;
            let c = self.round.choose(seat, &mut self.rng, 6);
            self.round.play(c);
            self.round.take();
        }
        if self.round.over() {
            self.last = self.round.result();
            for (s, l) in self.scores.iter_mut().zip(self.last) {
                *s += l;
            }
            self.phase = Phase::Scores;
            return;
        }
        while self.round.turn != 0 && self.round.trick.len() < 4 {
            let c = self.round.quick(self.round.turn);
            self.round.play(c);
        }
    }
}

/// A few cards, for the game's tile.
pub fn art(ui: &mut Ui<'_, '_>, pics: &mut Pictures, r: Rect, w: f32) {
    let h = (w * RATIO).round();
    let step = w * 0.5;
    let x = r.x + (r.w - step * 3.0 - w) / 2.0;
    let show = [2 * 13, 2 * 13 + 12, QUEEN, 2 * 13 + 10];
    for (i, c) in show.into_iter().enumerate() {
        let at = Rect::new(
            (x + i as f32 * step).round(),
            (r.y + r.h * 0.18).round(),
            w,
            h,
        );
        pics.draw(ui.c, ui.r, card(c), at, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays a hand: some think, the others do not.
    fn hand(rng: &mut Rng, thinks: [usize; 4]) -> Round {
        let mut r = Round::deal(rng);
        while !r.over() {
            let seat = r.turn;
            let c = r.choose(seat, rng, thinks[seat]);
            assert!(r.legal(seat).contains(&c));
            r.play(c);
            r.take();
        }
        r
    }

    #[test]
    fn hands_come_to_an_end() {
        for seed in 0..60 {
            let r = hand(&mut Rng(seed), [0; 4]);
            assert_eq!(r.points.iter().sum::<u32>(), 26);
            assert_eq!(r.tricks, 13);
            let sum = r.result().iter().sum::<u32>();
            assert!(sum == 26 || sum == 78);
        }
    }

    #[test]
    fn thinking_helps() {
        let mut total = [0u32; 4];
        let mut rng = Rng(5);
        for _ in 0..24 {
            let r = hand(&mut rng, [8, 0, 0, 0]).result();
            for (t, p) in total.iter_mut().zip(r) {
                *t += p;
            }
        }
        let others = (total[1] + total[2] + total[3]) / 3;
        assert!(total[0] < others, "{total:?}");
    }

    #[test]
    fn the_rules() {
        let mut r = Round::deal(&mut Rng(1));
        assert_eq!(r.legal(r.turn), [TWO_OF_CLUBS]);
        r.hands = [vec![QUEEN, 13, 26], vec![2], vec![3], vec![4]];
        r.turn = 0;
        r.trick = vec![(3, 5)]; // a club was led, and there is none
        assert_eq!(r.legal(0), [13]); // nothing that counts
        r.tricks = 3;
        assert_eq!(r.legal(0).len(), 3);
        r.trick.clear();
        assert_eq!(r.legal(0), [QUEEN, 13]); // no hearts yet
        r.broken = true;
        assert_eq!(r.legal(0).len(), 3);
        // The highest of the suit that was led takes it, and what is in it.
        r.trick = vec![(1, 14), (2, 13), (3, QUEEN), (0, 26)];
        assert_eq!(r.take(), Some(2)); // the ace of diamonds
        assert_eq!(r.points[2], 14);
        r.points = [0, 26, 0, 0];
        assert_eq!(r.result(), [26, 0, 26, 26]);
    }

    #[test]
    fn gives_away_what_hurts() {
        let v = worst(&[QUEEN, 3 * 13 + 2, 26, 27, 1, 2, 3, 4, 14, 15, 16, 17, 18]);
        assert!(v.contains(&QUEEN) && v.contains(&26));
    }

    #[test]
    fn comes_back() {
        let mut g = Hearts::new(true);
        g.demo(5);
        let b = Hearts::from_text(&g.to_text()).unwrap();
        assert_eq!(b.round, g.round);
        assert_eq!((b.scores, b.phase), (g.scores, g.phase));
        assert!(Hearts::from_text("1,2|3").is_none());
        assert!(Hearts::from_text(&g.to_text().replace('/', "|")).is_none());
        // One has a card of another's.
        let t = g.to_text();
        let (i, k) = (t.find('/').unwrap(), t.rfind('/').unwrap());
        for i in [i, k] {
            let comma = t[..i].rfind(',').unwrap();
            let mut t = t.clone().into_bytes();
            t.swap(i, comma);
            assert!(Hearts::from_text(std::str::from_utf8(&t).unwrap()).is_none());
        }
    }

    /// Whole games, put away and gone on with at every card.
    #[test]
    fn comes_back_at_any_time() {
        let mut g = Hearts::seeded(true, Rng(5));
        g.phase = Phase::Play;
        while !g.round.over() {
            for _ in 0..4 {
                assert_eq!(Hearts::from_text(&g.to_text()).unwrap().round, g.round);
                let c = g.round.quick(g.round.turn);
                g.round.play(c);
            }
            assert_eq!(Hearts::from_text(&g.to_text()).unwrap().round, g.round);
            g.round.take();
        }
        assert_eq!(Hearts::from_text(&g.to_text()).unwrap().round, g.round);
    }
}
