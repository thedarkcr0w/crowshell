//! The pinball table without its looks: where the walls are, how the balls move, and what
//! counts. A thousand units high, y goes down; a step is a 1200th of a second, in which no
//! ball moves further than a fraction of its size.

use crate::cards::Rng;

pub type P = (f32, f32);

pub const H: f32 = 1000.0;
pub const BALL: f32 = 11.0;
pub const FLIPPER_R: f32 = 9.0;
const FLIPPER: f32 = 96.0;
pub const BUMPER: f32 = 30.0;
pub const BUMPERS: [P; 3] = [(210.0, 300.0), (346.0, 300.0), (278.0, 405.0)];
/// A round post with a moon on it.
pub const MOON: P = (430.0, 292.0);
pub const MOON_R: f32 = 16.0;
pub const NEST: P = (128.0, 292.0);
/// The middle of the top arch, and how far away it is.
pub const ARCH: P = (300.0, 300.0);
pub const ARCH_R: f32 = 260.0;
/// Where the letters C, R, O and W are rolled over.
pub const LETTERS: [P; 4] = [
    (203.0, 172.0),
    (253.0, 172.0),
    (303.0, 172.0),
    (353.0, 172.0),
];
pub const DIVIDERS: [f32; 5] = [178.0, 228.0, 278.0, 328.0, 378.0];
/// Where the ball waits.
pub const LANE: f32 = 538.0;
pub const FLOOR: f32 = 950.0;

const GRAVITY: f32 = 950.0;
const STEP: f32 = 1.0 / 1200.0;
const FASTEST: f32 = 2000.0;
/// How the flippers lie and stand.
const REST: f32 = 0.49;
const UP: f32 = -0.54;
const BALLS: u32 = 3;
const EXTRA_AT: u32 = 100_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    Plain,
    Sling(usize),
    /// Lanterns, which go out, and windows, which light up.
    Lantern(usize),
    Window(usize),
    /// Lets through from below only.
    Gate,
}

#[derive(Clone, Copy, Debug)]
pub struct Wall {
    pub a: P,
    pub b: P,
    pub what: What,
    bounce: f32,
}

pub fn mirror(p: P) -> P {
    (556.0 - p.0, p.1)
}

/// The left house, with the windows; the right one has the lanterns.
pub const HOUSE: [P; 3] = [(94.0, 440.0), (152.0, 464.0), (94.0, 560.0)];
pub const SLING: [P; 3] = [(128.0, 700.0), (178.0, 823.0), (128.0, 790.0)];
const GUIDE: [P; 3] = [(74.0, 704.0), (74.0, 808.0), (160.0, 862.0)];
/// Keeps what comes down along the sides out of the gutters, mostly.
const BUMP: [P; 3] = [(40.0, 600.0), (64.0, 648.0), (40.0, 690.0)];

/// One of three targets on the slanted side of a house.
fn target(i: usize, right: bool) -> (P, P) {
    let (a, b) = (HOUSE[1], HOUSE[2]);
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    let at = |t: f32| {
        // A little in front of the wall.
        let p = (a.0 + dx * t + dy / len * 8.0, a.1 + dy * t - dx / len * 8.0);
        if right { mirror(p) } else { p }
    };
    let t = i as f32 * 0.31 + 0.08;
    (at(t), at(t + 0.24))
}

pub fn walls() -> Vec<Wall> {
    let mut v = Vec::new();
    let mut add = |a: P, b: P, what, bounce| v.push(Wall { a, b, what, bounce });
    let on_arch = |i: usize| {
        let t = std::f32::consts::PI * (1.0 + i as f32 / 48.0);
        (ARCH.0 + ARCH_R * t.cos(), ARCH.1 + ARCH_R * t.sin())
    };
    for i in 0..48 {
        add(on_arch(i), on_arch(i + 1), What::Plain, 0.3);
    }
    add((40.0, 300.0), (40.0, 1040.0), What::Plain, 0.4);
    add((560.0, 300.0), (560.0, FLOOR), What::Plain, 0.4);
    add((516.0, 300.0), (516.0, 1040.0), What::Plain, 0.4);
    add((516.0, FLOOR), (560.0, FLOOR), What::Plain, 0.2);
    add((516.0, 300.0), (558.0, 268.0), What::Gate, 0.3);
    for x in DIVIDERS {
        add((x, 150.0), (x, 192.0), What::Plain, 0.5);
    }
    for right in [false, true] {
        let m = |p: P| if right { mirror(p) } else { p };
        add(m((94.0, 330.0)), m(HOUSE[0]), What::Plain, 0.4);
        for i in 0..3 {
            add(m(HOUSE[i]), m(HOUSE[(i + 1) % 3]), What::Plain, 0.4);
        }
        for i in 0..3 {
            let (a, b) = target(i, right);
            let what = match right {
                true => What::Lantern(i),
                false => What::Window(i),
            };
            add(a, b, what, 0.5);
        }
        add(m(GUIDE[0]), m(GUIDE[1]), What::Plain, 0.4);
        add(m(GUIDE[1]), m(GUIDE[2]), What::Plain, 0.3);
        add(m(BUMP[0]), m(BUMP[1]), What::Plain, 0.5);
        add(m(BUMP[1]), m(BUMP[2]), What::Plain, 0.4);
        let sling = What::Sling(usize::from(right));
        add(m(SLING[0]), m(SLING[1]), sling, 0.5);
        add(m(SLING[1]), m(SLING[2]), What::Plain, 0.3);
        add(m(SLING[2]), m(SLING[0]), What::Plain, 0.4);
    }
    v
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Ball {
    pub p: P,
    pub v: P,
    /// It sits in the nest for so long.
    pub held: f32,
    /// The nest let go of it, and does not take it back for so long.
    free: f32,
    /// For how long it has hardly moved, and since where.
    still: f32,
    was: P,
    /// Over which letter it is.
    over: Option<usize>,
}

impl Ball {
    fn new(p: P, v: P) -> Self {
        Self {
            p,
            v,
            held: 0.0,
            free: 0.0,
            still: 0.0,
            was: p,
            over: None,
        }
    }

    /// It is on the plunger.
    fn waits(&self) -> bool {
        self.p.0 > 516.0 && self.p.1 > FLOOR - BALL - 6.0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Flipper {
    pub pivot: P,
    right: bool,
    /// How far it is down, as for the left one.
    angle: f32,
    speed: f32,
    on: bool,
}

impl Flipper {
    fn new(right: bool) -> Self {
        let pivot = (168.0, 868.0);
        Self {
            pivot: if right { mirror(pivot) } else { pivot },
            right,
            angle: REST,
            speed: 0.0,
            on: false,
        }
    }

    pub fn tip(&self) -> P {
        let x = self.angle.cos() * FLIPPER;
        (
            self.pivot.0 + if self.right { -x } else { x },
            self.pivot.1 + self.angle.sin() * FLIPPER,
        )
    }

    fn step(&mut self) {
        let (to, speed) = if self.on { (UP, -14.0) } else { (REST, 9.0) };
        let next = self.angle + speed * STEP;
        let there = if self.on { next <= to } else { next >= to };
        let next = if there { to } else { next };
        self.speed = (next - self.angle) / STEP;
        self.angle = next;
    }

    /// How fast the place `q` of it moves.
    fn at(&self, q: P) -> P {
        let w = if self.right { -self.speed } else { self.speed };
        (-w * (q.1 - self.pivot.1), w * (q.0 - self.pivot.0))
    }
}

/// What lights up when it is hit: bumpers, slings, the moon, the spinner.
const F_SLING: usize = 3;
pub const F_MOON: usize = 5;
pub const F_SPIN: usize = 6;

pub struct Sim {
    walls: Vec<Wall>,
    pub balls: Vec<Ball>,
    pub flippers: [Flipper; 2],
    pub score: u32,
    /// Which ball it is, from 1, and how many more than three there are.
    pub number: u32,
    extra: u32,
    pub bonus: u32,
    pub times: u32,
    pub letters: [bool; 4],
    pub lanterns: [bool; 3],
    /// Seconds until they are lit again, and how often they went out.
    relight: f32,
    outs: u32,
    pub windows: [bool; 3],
    /// The nest is open: a ball in it brings out the flock.
    pub nest: bool,
    /// Several balls at once, and what the nest brings then.
    pub flock: bool,
    jackpot: u32,
    /// Balls that are still to come, and seconds until the next one does.
    coming: u32,
    soon: f32,
    /// A ball that is lost comes back, for so long.
    pub saving: f32,
    served: bool,
    tilt: f32,
    pub tilted: bool,
    /// How far the plunger is pulled.
    pub pull: f32,
    pulling: bool,
    pub over: bool,
    /// For how long still.
    pub flash: [f32; 7],
    /// Something to say, and for how long still.
    pub word: Option<(String, f32)>,
    rest: f32,
    rng: Rng,
}

fn between(a: P, b: P, p: P) -> P {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = ((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy);
    let t = t.clamp(0.0, 1.0);
    (a.0 + dx * t, a.1 + dy * t)
}

fn far(a: P, b: P) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// Pushes a ball that is too near to `q` away. Says in which direction, and how it came: below
/// zero when it hit.
fn touch(b: &mut Ball, q: P, r: f32, moving: P, bounce: f32) -> Option<(P, f32)> {
    let (dx, dy) = (b.p.0 - q.0, b.p.1 - q.1);
    let d = dx.hypot(dy);
    if d >= r || d < 1e-4 {
        return None;
    }
    let n = (dx / d, dy / d);
    b.p = (q.0 + n.0 * r, q.1 + n.1 * r);
    let hit = (b.v.0 - moving.0) * n.0 + (b.v.1 - moving.1) * n.1;
    if hit < 0.0 {
        // What only lies on it does not hop.
        let k = if hit > -30.0 { 1.0 } else { 1.0 + bounce };
        b.v.0 -= k * hit * n.0;
        b.v.1 -= k * hit * n.1;
    }
    Some((n, hit))
}

/// Away along `n`, at least this fast.
fn kick(b: &mut Ball, n: P, speed: f32) {
    let now = b.v.0 * n.0 + b.v.1 * n.1;
    if now < speed {
        b.v.0 += (speed - now) * n.0;
        b.v.1 += (speed - now) * n.1;
    }
}

impl Sim {
    pub fn new(seed: u64) -> Self {
        Self {
            walls: walls(),
            balls: vec![Ball::new((LANE, FLOOR - BALL), (0.0, 0.0))],
            flippers: [Flipper::new(false), Flipper::new(true)],
            score: 0,
            number: 1,
            extra: 0,
            bonus: 0,
            times: 1,
            letters: [false; 4],
            lanterns: [true; 3],
            relight: 0.0,
            outs: 0,
            windows: [false; 3],
            nest: false,
            flock: false,
            jackpot: 20_000,
            coming: 0,
            soon: 0.0,
            saving: 0.0,
            served: false,
            tilt: 0.0,
            tilted: false,
            pull: 0.0,
            pulling: false,
            over: false,
            flash: [0.0; 7],
            word: None,
            rest: 0.0,
            rng: Rng(seed),
        }
    }

    /// The ball waits to be shot.
    pub fn waiting(&self) -> bool {
        let here = |b: &Ball| b.waits() && b.v.1.abs() < 40.0;
        self.coming == 0 && self.balls.iter().any(here)
    }

    /// Balls left after this one.
    pub fn left(&self) -> u32 {
        (BALLS + self.extra).saturating_sub(self.number)
    }

    fn say(&mut self, s: impl Into<String>) {
        self.word = Some((s.into(), 2.4));
    }

    fn count(&mut self, n: u32) {
        if self.tilted {
            return;
        }
        let before = self.score;
        self.score += if self.flock { 2 * n } else { n };
        if before < EXTRA_AT && self.score >= EXTRA_AT {
            self.extra += 1;
            self.say("Another ball");
        }
    }

    pub fn flip(&mut self, right: bool, on: bool) {
        let on = on && !self.tilted && !self.over;
        let f = &mut self.flippers[usize::from(right)];
        if on && !f.on {
            // The letters that are lit move along.
            match right {
                true => self.letters.rotate_right(1),
                false => self.letters.rotate_left(1),
            }
        }
        f.on = on;
    }

    /// Pulls the plunger, or lets go of it. Whether a ball was shot.
    pub fn pull(&mut self, on: bool) -> bool {
        let shot = !on && self.pulling;
        if on {
            self.pulling = self.waiting();
        } else if std::mem::take(&mut self.pulling) {
            let speed = 1270.0 + 460.0 * self.pull;
            for b in self.balls.iter_mut().filter(|b| b.waits()) {
                b.v.1 = -speed;
            }
        }
        if !self.pulling {
            self.pull = 0.0;
        }
        shot
    }

    /// Pushes the table.
    pub fn nudge(&mut self, dx: f32) {
        if self.tilted || self.over {
            return;
        }
        self.tilt += 1.0;
        if self.tilt > 3.2 {
            self.tilted = true;
            self.flippers.iter_mut().for_each(|f| f.on = false);
            self.say("Tilt");
            return;
        }
        for b in self.balls.iter_mut().filter(|b| b.p.0 < 516.0) {
            b.v.0 += dx * 130.0;
            b.v.1 -= 90.0;
        }
    }

    /// Lets so many seconds pass.
    pub fn advance(&mut self, secs: f32) {
        self.rest += secs;
        while self.rest >= STEP && !self.over {
            self.rest -= STEP;
            self.step();
        }
        for f in &mut self.flash {
            *f = (*f - secs).max(0.0);
        }
        if let Some((_, t)) = &mut self.word {
            *t -= secs;
            if *t <= 0.0 {
                self.word = None;
            }
        }
        self.tilt = (self.tilt - secs * 0.6).max(0.0);
        if self.pulling {
            self.pull = (self.pull + secs / 1.3).min(1.0);
        }
        if self.served {
            self.saving = (self.saving - secs).max(0.0);
        }
        if self.relight > 0.0 {
            self.relight -= secs;
            if self.relight <= 0.0 {
                self.lanterns = [true; 3];
            }
        }
        // The balls of a flock come one after the other, by themselves.
        if self.coming > 0 {
            self.soon -= secs;
            let busy = self.balls.iter().any(|b| b.p.0 > 516.0);
            if self.soon <= 0.0 && !busy {
                self.coming -= 1;
                self.soon = 1.3;
                let speed = 1500.0 + 120.0 * self.rng.unit();
                let b = Ball::new((LANE, FLOOR - BALL), (0.0, -speed));
                self.balls.push(b);
            }
        }
    }

    fn step(&mut self) {
        for f in &mut self.flippers {
            f.step();
        }
        for i in 0..self.balls.len() {
            let mut b = self.balls[i];
            self.move_ball(&mut b);
            self.balls[i] = b;
        }
        for i in 0..self.balls.len() {
            for k in i + 1..self.balls.len() {
                let (a, b) = (self.balls[i], self.balls[k]);
                let d = far(a.p, b.p);
                if d >= 2.0 * BALL || d < 1e-4 || a.held > 0.0 || b.held > 0.0 {
                    continue;
                }
                let n = ((b.p.0 - a.p.0) / d, (b.p.1 - a.p.1) / d);
                let apart = (2.0 * BALL - d) / 2.0;
                let hit = (b.v.0 - a.v.0) * n.0 + (b.v.1 - a.v.1) * n.1;
                let push = (-hit * 0.95).max(0.0);
                for (b, s) in [(i, -1.0), (k, 1.0)] {
                    let b = &mut self.balls[b];
                    b.p = (b.p.0 + s * n.0 * apart, b.p.1 + s * n.1 * apart);
                    b.v = (b.v.0 + s * n.0 * push, b.v.1 + s * n.1 * push);
                }
            }
        }
        let n = self.balls.len();
        self.balls.retain(|b| b.p.1 < H + 25.0);
        if self.balls.len() < n {
            self.lost();
        }
    }

    fn move_ball(&mut self, b: &mut Ball) {
        if b.held > 0.0 {
            b.held -= STEP;
            if b.held <= 0.0 {
                b.v = (210.0 + 60.0 * self.rng.unit(), 330.0);
                b.free = 0.6;
            }
            return;
        }
        b.free = (b.free - STEP).max(0.0);
        let before = b.p;
        b.v.1 += GRAVITY * STEP;
        // Rolling takes a little away.
        let speed = b.v.0.hypot(b.v.1);
        let k = (1.0 - 0.12 * STEP) * (FASTEST / speed.max(1.0)).min(1.0);
        b.v = (b.v.0 * k, b.v.1 * k);
        b.p = (b.p.0 + b.v.0 * STEP, b.p.1 + b.v.1 * STEP);
        self.hit_walls(b);
        for (i, at) in BUMPERS.into_iter().enumerate() {
            if let Some((n, hit)) = touch(b, at, BUMPER + BALL, (0.0, 0.0), 0.5)
                && hit < 0.0
            {
                // Never quite the same way.
                let turn = (self.rng.unit() - 0.5) * 0.12;
                kick(b, (n.0 - n.1 * turn, n.1 + n.0 * turn), 760.0);
                self.flash[i] = 0.22;
                self.bonus += 20;
                self.count(250);
            }
        }
        if let Some((_, hit)) = touch(b, MOON, MOON_R + BALL, (0.0, 0.0), 0.8)
            && hit < -60.0
        {
            self.flash[F_MOON] = 0.3;
            self.count(750);
        }
        for f in &self.flippers {
            let q = between(f.pivot, f.tip(), b.p);
            touch(b, q, FLIPPER_R + BALL, f.at(q), 0.32);
        }
        self.roll_over(b, before);
        // A ball that lies somewhere for good is given a push.
        if far(b.p, b.was) > 12.0 {
            (b.was, b.still) = (b.p, 0.0);
        } else if b.p.0 < 516.0 {
            b.still += STEP;
            let held_up = self.flippers.iter().any(|f| f.on);
            if b.still > if held_up { 20.0 } else { 3.0 } {
                b.still = 0.0;
                b.v.0 += (self.rng.unit() - 0.5) * 500.0;
                b.v.1 -= 260.0;
            }
        }
    }

    fn hit_walls(&mut self, b: &mut Ball) {
        for i in 0..self.walls.len() {
            let w = self.walls[i];
            match w.what {
                What::Lantern(k) if !self.lanterns[k] => continue,
                // Below it, it is not there.
                What::Gate => {
                    let n = (w.b.1 - w.a.1, w.a.0 - w.b.0);
                    if (b.p.0 - w.a.0) * n.0 + (b.p.1 - w.a.1) * n.1 <= 0.0 {
                        continue;
                    }
                }
                _ => {}
            }
            let q = between(w.a, w.b, b.p);
            let Some((n, hit)) = touch(b, q, BALL, (0.0, 0.0), w.bounce) else {
                continue;
            };
            match w.what {
                What::Sling(k) if hit < -90.0 => {
                    kick(b, n, 640.0);
                    self.flash[F_SLING + k] = 0.18;
                    self.count(100);
                }
                What::Lantern(k) if hit < -40.0 => {
                    self.lanterns[k] = false;
                    self.bonus += 100;
                    self.count(1000);
                    if self.lanterns == [false; 3] {
                        self.outs += 1;
                        self.count(5000 * self.outs.min(5));
                        self.say("All lanterns out");
                        self.relight = 1.5;
                    }
                }
                What::Window(k) if hit < -40.0 => {
                    self.count(500);
                    self.windows[k] = true;
                    if self.windows == [true; 3] && !self.nest && !self.flock {
                        self.nest = true;
                        self.count(2500);
                        self.say("The nest is open");
                    }
                }
                _ => {}
            }
        }
    }

    fn roll_over(&mut self, b: &mut Ball, before: P) {
        // Out of the lane, the game is on.
        if b.p.0 < 510.0 && !self.served {
            self.served = true;
            self.saving = 9.0;
        }
        let over = LETTERS.iter().position(|l| far(b.p, *l) < 14.0);
        if over != b.over {
            b.over = over;
            if let Some(i) = over {
                self.letters[i] = true;
                self.bonus += 50;
                self.count(500);
                if self.letters == [true; 4] {
                    self.letters = [false; 4];
                    self.times = (self.times + 1).min(6);
                    self.count(5000);
                    self.say(format!("CROW!  Bonus × {}", self.times));
                }
            }
        }
        let crossed = (before.1 < 470.0) != (b.p.1 < 470.0);
        if crossed && b.p.0 < 94.0 {
            // The spinner.
            let n = (b.v.1.abs() / 120.0) as u32 + 1;
            self.flash[F_SPIN] = 0.6;
            self.bonus += 5 * n;
            self.count(100 * n);
        } else if crossed && (462.0..516.0).contains(&b.p.0) && b.v.1 < 0.0 {
            self.bonus += 100;
            self.count(1500);
        }
        let slow = b.v.0.hypot(b.v.1) < 1100.0;
        if far(b.p, NEST) < 13.0 && b.free <= 0.0 && slow && !self.tilted {
            (b.p, b.v, b.held) = (NEST, (0.0, 0.0), 1.0);
            self.home();
        }
    }

    /// A ball is in the nest.
    fn home(&mut self) {
        if self.flock {
            let n = self.jackpot;
            self.jackpot += 5000;
            self.count(n);
            self.say(format!("Jackpot  {}", number(2 * n)));
        } else if std::mem::take(&mut self.nest) {
            self.count(5000);
            self.flock = true;
            self.windows = [false; 3];
            (self.coming, self.soon) = (2, 1.2);
            self.jackpot = 20_000;
            self.say("The flock is out!");
        } else {
            self.bonus += 100;
            self.count(2000);
        }
    }

    /// A ball is gone.
    fn lost(&mut self) {
        if self.flock && self.balls.len() + self.coming as usize <= 1 {
            self.flock = false;
            self.say("The flock is home");
        }
        if !self.balls.is_empty() || self.coming > 0 {
            return;
        }
        if self.saving > 0.0 && !self.tilted {
            // Once only.
            self.saving = 0.0;
            self.say("Saved");
        } else {
            let n = self.bonus * self.times;
            if n > 0 && !self.tilted {
                self.count(n);
                self.say(format!("Bonus  {}", number(n)));
            }
            if self.left() == 0 {
                self.over = true;
                return;
            }
            self.number += 1;
            (self.bonus, self.times, self.served) = (0, 1, false);
            (self.tilted, self.tilt) = (false, 0.0);
            self.letters = [false; 4];
        }
        self.balls = vec![Ball::new((LANE, FLOOR - BALL), (0.0, 0.0))];
    }

    // --- Kept for the next time ---

    pub fn to_text(&self) -> String {
        let bits = |v: &[bool]| v.iter().rev().fold(0, |n, b| n * 2 + u32::from(*b));
        let v = [
            self.score,
            self.number,
            self.extra,
            self.bonus,
            self.times,
            bits(&self.letters),
            bits(&self.windows),
            u32::from(self.nest),
        ];
        v.map(|n| n.to_string()).join(" ")
    }

    /// The same game, with the ball where it is shot from.
    pub fn from_text(s: &str, seed: u64) -> Option<Self> {
        let n: Vec<u32> = s
            .split(' ')
            .map(|n| n.parse().ok())
            .collect::<Option<_>>()?;
        let [score, number, extra, bonus, times, letters, windows, nest] = n[..] else {
            return None;
        };
        let right = number > 0 && extra < 2 && number <= BALLS + extra;
        if !right || !(1..=6).contains(&times) || bonus > 10_000_000 {
            return None;
        }
        let mut g = Self::new(seed);
        (g.score, g.number, g.extra) = (score.min(1 << 30), number, extra);
        (g.bonus, g.times, g.nest) = (bonus, times, nest == 1);
        g.letters = std::array::from_fn(|i| letters >> i & 1 == 1);
        g.windows = std::array::from_fn(|i| windows >> i & 1 == 1);
        Some(g)
    }

    /// Plays by itself for a while (pictures and tests): a flipper goes up when a ball comes
    /// to it. `look` is asked after every step.
    pub fn play_alone(&mut self, secs: f32, mut look: impl FnMut(&Self)) {
        const T: f32 = 1.0 / 120.0;
        for _ in 0..(secs / T) as usize {
            if self.over {
                return;
            }
            if self.waiting() {
                self.pull(true);
                self.pull = self.rng.unit();
                self.pull(false);
            }
            for right in [false, true] {
                let near = |b: &Ball| {
                    let p = if right { mirror(b.p) } else { b.p };
                    let there = (206.0..271.0).contains(&p.0) && (850.0..915.0).contains(&p.1);
                    there && b.v.1 > -50.0
                };
                let up = self.balls.iter().any(near);
                let stays = self.flippers[usize::from(right)].on && self.rng.unit() < 0.93;
                self.flip(right, up || stays);
            }
            self.advance(T);
            look(self);
        }
    }
}

/// With a mark between the thousands.
pub fn number(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Games end, the balls stay on the table, and something counts.
    #[test]
    fn plays_to_the_end() {
        let mut all = Vec::new();
        let mut lost = [0; 3];
        for seed in 0..12 {
            let mut g = Sim::new(seed);
            let (mut secs, mut flocks, mut was) = (0.0f32, 0, false);
            g.play_alone(1800.0, |g| {
                secs += 1.0 / 120.0;
                flocks += u32::from(g.flock && !was);
                for b in &g.balls {
                    if b.p.1 > H {
                        lost[if b.p.0 < 100.0 {
                            0
                        } else if b.p.0 > 456.0 {
                            2
                        } else {
                            1
                        }] += 1;
                    }
                }
                was = g.flock;
                for b in &g.balls {
                    let (x, y) = b.p;
                    let inside = (45.0..556.0).contains(&x) && (45.0..H + 26.0).contains(&y);
                    assert!(inside, "seed {seed}: {x} {y}");
                    let up = y < ARCH.1 - 1.0;
                    let d = far(b.p, ARCH);
                    assert!(!up || d < ARCH_R - BALL + 4.0, "seed {seed}: {x} {y}");
                }
            });
            assert!(g.over, "seed {seed} does not end");
            all.push((secs as u32, g.score, flocks));
        }
        all.sort_unstable();
        println!("seconds, score, flocks: {all:?} {lost:?}");
        assert!(all[6].0 > 25 && all[6].1 > 2000, "{all:?}");
    }

    /// Every way of shooting ends on the table.
    #[test]
    fn the_plunger() {
        for k in 0..=10 {
            let mut g = Sim::new(k);
            g.pull(true);
            g.pull = k as f32 / 10.0;
            g.pull(false);
            for _ in 0..120 * 12 {
                g.advance(1.0 / 120.0);
                if g.served {
                    break;
                }
            }
            assert!(g.served, "pulled {k}: {:?}", g.balls[0]);
        }
    }

    /// A ball that a flipper strikes reaches the top.
    #[test]
    fn strong_enough() {
        let mut best = f32::MAX;
        for x in 0..12 {
            let mut g = Sim::new(1);
            g.balls[0] = Ball::new((205.0 + x as f32 * 4.0, 830.0), (0.0, 0.0));
            for _ in 0..600 {
                g.advance(1.0 / 240.0);
                let Some(b) = g.balls.first() else { break };
                best = best.min(b.p.1);
                let f = g.flippers[0];
                if far(b.p, between(f.pivot, f.tip(), b.p)) < FLIPPER_R + BALL + 1.0 {
                    g.flip(false, true);
                }
            }
        }
        assert!(best < 250.0, "no higher than {best}");
    }

    #[test]
    fn what_counts() {
        let mut g = Sim::new(1);
        // Over the letters, one by one.
        for l in LETTERS {
            let mut b = Ball::new(l, (0.0, 0.0));
            g.roll_over(&mut b, l);
        }
        assert_eq!((g.times, g.letters, g.score), (2, [false; 4], 7000));
        g.nest = true;
        let mut b = Ball::new(NEST, (0.0, 0.0));
        g.roll_over(&mut b, NEST);
        assert!(g.flock && b.held > 0.0);
        assert_eq!(number(1_234_567), "1,234,567");
        assert_eq!(number(12), "12");
        // Pushing too much.
        (0..4).for_each(|_| g.nudge(1.0));
        assert!(g.tilted);
        let n = g.score;
        g.count(100);
        assert_eq!(g.score, n);
    }

    #[test]
    fn comes_back() {
        let mut g = Sim::new(1);
        (g.score, g.number, g.windows) = (12_345, 2, [true, false, true]);
        let b = Sim::from_text(&g.to_text(), 1).unwrap();
        assert_eq!(b.to_text(), g.to_text());
        assert!(Sim::from_text("1 2 3", 1).is_none());
        assert!(Sim::from_text("1 9 0 0 1 0 0 0", 1).is_none());
    }
}
