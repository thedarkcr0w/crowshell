//! The picture puzzle of Windows 7: fifteen tiles and one gap. A click on a tile in line with
//! the gap pushes everything between them. The clock runs from the first move, stops when the
//! picture is whole, and by itself when the puzzle cannot be seen or is left alone.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crow_render::{Canvas, Image, Pixels, Rect};
use crow_ui::menu::Entry;
use crow_win32::{clipboard, monitor, wallpaper};

use crate::gadget::{
    Cx, FIRST_ID, Gadget, Grab, Kit, Look, Seen, TOLD, Type, black, button, card, choice, submenu,
    white, work,
};
use crate::pictures::{self, Scene};
use crate::slides::seed;
use crate::store::Opts;

const N: usize = 4;
const GAP_TILE: u8 = (N * N - 1) as u8;
const TILE: f32 = 46.0;
const BOARD: f32 = TILE * N as f32;
const PAD: f32 = 10.0;
const TOP: f32 = 34.0;
const W: f32 = BOARD + 2.0 * PAD;
const H: f32 = TOP + BOARD + PAD;

const T_CLOCK: usize = 1;
/// Left alone for so long, it stops the clock.
const ALONE: Duration = Duration::from_secs(120);
const LOADED: u32 = TOLD;

const SHUFFLE: u32 = 1;
const PAUSE: u32 = 2;
const HINT: u32 = 3;
/// Tiles start here.
const TILES: u32 = 100;

const M_COPIED: usize = FIRST_ID + 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Picture {
    Scene(Scene),
    Wallpaper,
    Numbers,
    /// A file of the user's.
    File,
}

const PICTURES: [(Picture, &str, &str); 5] = [
    (Picture::Scene(Scene::Hills), "hills", "Hills"),
    (Picture::Scene(Scene::Dusk), "dusk", "Dusk"),
    (Picture::Scene(Scene::Night), "night", "Night"),
    (Picture::Wallpaper, "wallpaper", "Your wallpaper"),
    (Picture::Numbers, "numbers", "Numbers"),
];

/// Where each tile is: the tile in each place, the gap among them.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Board([u8; N * N]);

impl Board {
    fn solved() -> Self {
        Self(core::array::from_fn(|i| i as u8))
    }

    fn is_solved(&self) -> bool {
        *self == Self::solved()
    }

    fn gap(&self) -> usize {
        self.0.iter().position(|t| *t == GAP_TILE).unwrap_or(0)
    }

    /// Pushes the tiles from `at` towards the gap. Whether there is a gap in line.
    fn push(&mut self, at: usize) -> bool {
        let gap = self.gap();
        let step: isize = if gap == at {
            return false;
        } else if gap / N == at / N {
            if at > gap { 1 } else { -1 }
        } else if gap % N == at % N {
            if at > gap { N as isize } else { -(N as isize) }
        } else {
            return false;
        };
        let mut g = gap;
        while g != at {
            let next = (g as isize + step) as usize;
            self.0.swap(g, next);
            g = next;
        }
        true
    }

    /// Mixed up by moves, so that it can be solved.
    fn shuffled(seed: u64) -> Self {
        let mut b = Self::solved();
        let mut x = seed | 1;
        let mut last = usize::MAX;
        for _ in 0..240 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let g = b.gap();
            let near: Vec<usize> = [
                (g >= N).then(|| g - N),
                (g + N < N * N).then_some(g + N),
                (!g.is_multiple_of(N)).then(|| g - 1),
                (g % N < N - 1).then_some(g + 1),
            ]
            .into_iter()
            .flatten()
            .filter(|p| *p != last)
            .collect();
            last = g;
            b.push(near[(x >> 33) as usize % near.len()]);
        }
        if b.is_solved() {
            Self::shuffled(seed + 1)
        } else {
            b
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    /// Mixed up, before the first move.
    Fresh,
    Running,
    Paused,
    Solved,
}

pub struct Puzzle {
    board: Board,
    state: State,
    picture: Picture,
    file: Option<PathBuf>,
    image: Option<Image>,
    loading: Option<Receiver<Option<Pixels>>>,
    spent: Duration,
    since: Option<Instant>,
    moved: Instant,
}

fn place(i: usize) -> Rect {
    let (x, y) = ((i % N) as f32, (i / N) as f32);
    Rect::new(PAD + x * TILE, TOP + y * TILE, TILE, TILE)
}

impl Puzzle {
    pub fn new(opts: &Opts) -> Self {
        let mut p = Self {
            board: Board::shuffled(seed()),
            state: State::Fresh,
            picture: PICTURES[0].0,
            file: None,
            image: None,
            loading: None,
            spent: Duration::ZERO,
            since: None,
            moved: Instant::now(),
        };
        p.read(opts);
        p
    }

    fn read(&mut self, opts: &Opts) {
        let key = opts.get("picture").unwrap_or_default();
        self.file = opts.get("file").map(PathBuf::from);
        self.picture = match (key, &self.file) {
            ("file", Some(_)) => Picture::File,
            _ => PICTURES
                .iter()
                .find(|p| p.1 == key)
                .map_or(PICTURES[0].0, |p| p.0),
        };
    }

    fn load(&mut self, cx: &Cx<'_>) {
        self.image = None;
        let file = match self.picture {
            Picture::File => self.file.clone(),
            Picture::Wallpaper => monitor::containing(cx.body.left, cx.body.top)
                .and_then(|m| wallpaper::for_monitor(m.monitor).ok())
                .and_then(|w| w.path)
                .map(PathBuf::from),
            Picture::Scene(_) | Picture::Numbers => None,
        };
        let Some(file) = file else { return };
        let px = (BOARD * cx.scale).round() as u32;
        self.loading = Some(work(cx.win, LOADED, move || {
            pictures::cover(&file, (px, px))
        }));
    }

    fn time(&self) -> Duration {
        self.spent + self.since.map_or(Duration::ZERO, |s| s.elapsed())
    }

    fn stop(&mut self, cx: &Cx<'_>, state: State) {
        self.spent = self.time();
        self.since = None;
        self.state = state;
        cx.win.kill_timer(T_CLOCK);
    }

    fn go(&mut self, cx: &Cx<'_>) {
        self.state = State::Running;
        self.since = Some(Instant::now());
        self.moved = Instant::now();
        cx.win.set_timer(T_CLOCK, 1000);
    }

    fn buttons() -> [(u32, Rect); 3] {
        [HINT, PAUSE, SHUFFLE].map(|id| {
            let i = (3 - id) as f32;
            let x = W - PAD - 26.0 - (2.0 - i) * 28.0;
            (id, Rect::new(x, 4.0, 26.0, 26.0))
        })
    }

    fn draw_picture(&self, c: &mut Canvas<'_>, kit: &Kit, tile: u8, r: Rect) {
        let home = place(tile as usize);
        let at = (home.x - PAD, home.y - TOP);
        match (self.picture, &self.image) {
            (_, Some(i)) => {
                let k = i.size().0 as f32 / BOARD;
                let src = Rect::new(at.0 * k, at.1 * k, TILE * k, TILE * k);
                c.image_part(i, src, r, 1.0);
            }
            (Picture::Scene(s), None) => {
                let whole = Rect::new(r.x - at.0, r.y - at.1, BOARD, BOARD);
                c.clip(r, |c| s.draw(c, whole));
            }
            (_, None) => {
                let odd = (tile as usize / N + tile as usize % N) % 2 == 1;
                let (a, b) = if odd {
                    ((214, 66, 52), (170, 36, 30))
                } else {
                    ((244, 238, 224), (214, 204, 184))
                };
                let c_ = |(r, g, b)| crow_render::Color::rgba(r, g, b, 1.0);
                c.fill_round_rect_vgradient(r, 0.0, c_(a), c_(b));
                let ink = if odd { white(1.0) } else { c_((70, 60, 48)) };
                let t = Type::display(20.0).semibold().center();
                kit.text(c, &(tile + 1).to_string(), t, r, ink);
            }
        }
    }
}

impl Gadget for Puzzle {
    fn size(&self) -> (f32, f32) {
        (W, H)
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        card(c, Rect::new(0.0, 0.0, W, H), 13.0);
        let s = self.time().as_secs();
        let text = match self.state {
            State::Solved => format!("Solved in {}:{:02}", s / 60, s % 60),
            _ => format!("{}:{:02}", s / 60, s % 60),
        };
        let t = Type::text(13.0).semibold();
        kit.text(
            c,
            &text,
            t,
            Rect::new(PAD + 2.0, 4.0, 110.0, 26.0),
            white(0.92),
        );
        for (id, r) in Self::buttons() {
            let glyph = match id {
                HINT => '\u{E890}',
                PAUSE if self.state == State::Paused => '\u{E768}',
                PAUSE => '\u{E769}',
                _ => '\u{E8B1}',
            };
            button(c, kit, r, glyph, 12.0, look.hot == Some(id));
        }
        let board = Rect::new(PAD, TOP, BOARD, BOARD);
        c.fill_rect(board, black(0.45));
        let whole = look.hot == Some(HINT) || self.state == State::Solved;
        if self.state == State::Paused && !whole {
            kit.text(c, "\u{E768}", Type::glyph(34.0), board, white(0.75));
        } else {
            for i in 0..N * N {
                let tile = if whole { i as u8 } else { self.board.0[i] };
                if tile == GAP_TILE && !whole {
                    continue;
                }
                let r = place(i);
                self.draw_picture(c, kit, tile, r);
                if whole {
                    continue;
                }
                if look.hot == Some(TILES + i as u32) {
                    c.fill_rect(r, white(0.14));
                }
                // Edges that catch the light.
                c.fill_rect(Rect::new(r.x, r.y, r.w, 1.0), white(0.45));
                c.fill_rect(Rect::new(r.x, r.y, 1.0, r.h), white(0.30));
                c.fill_rect(Rect::new(r.x, r.bottom() - 1.0, r.w, 1.0), black(0.50));
                c.fill_rect(Rect::new(r.right() - 1.0, r.y, 1.0, r.h), black(0.40));
            }
        }
        c.stroke_round_rect(board.inset(-0.5, -0.5), 0.0, black(0.5), 1.0);
    }

    fn hit(&self, x: f32, y: f32) -> Option<u32> {
        if let Some((id, _)) = Self::buttons().into_iter().find(|(_, r)| r.contains(x, y)) {
            return Some(id);
        }
        if matches!(self.state, State::Paused | State::Solved) {
            return None;
        }
        (0..N * N)
            .find(|i| place(*i).contains(x, y) && self.board.0[*i] != GAP_TILE)
            .map(|i| TILES + i as u32)
    }

    fn grab(&mut self, _cx: &mut Cx<'_>, hit: Option<u32>, _x: f32, _y: f32) -> Grab {
        match hit {
            Some(_) => Grab::Click,
            None => Grab::Move,
        }
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.load(cx);
    }

    fn told(&mut self, cx: &mut Cx<'_>, _msg: u32) {
        if let Some(p) = self.loading.as_ref().and_then(|r| r.try_recv().ok()) {
            self.loading = None;
            self.image = p.and_then(|p| cx.kit.r.image_from_pixels(&p, 96.0).ok());
            cx.redraw = true;
        }
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        if self.moved.elapsed() > ALONE || cx.seen() != Seen::Yes {
            self.stop(cx, State::Paused);
        }
        cx.redraw = true;
    }

    fn click(&mut self, cx: &mut Cx<'_>, hit: Option<u32>) {
        cx.redraw = true;
        match hit {
            Some(SHUFFLE) => {
                self.stop(cx, State::Fresh);
                self.spent = Duration::ZERO;
                self.board = Board::shuffled(seed());
            }
            Some(PAUSE) | None => match self.state {
                State::Running if hit.is_some() => self.stop(cx, State::Paused),
                State::Paused => self.go(cx),
                _ => {}
            },
            Some(tile) if tile >= TILES => {
                if !self.board.push((tile - TILES) as usize) {
                    return;
                }
                if self.state != State::Running {
                    self.go(cx);
                }
                self.moved = Instant::now();
                if self.board.is_solved() {
                    self.stop(cx, State::Solved);
                }
            }
            Some(_) => {}
        }
    }

    fn settings(&self, _opts: &Opts) -> Vec<Entry> {
        let mut v: Vec<Entry> = PICTURES
            .iter()
            .enumerate()
            .map(|(i, p)| choice(FIRST_ID + i, p.2, p.0 == self.picture))
            .collect();
        v.push(Entry::Separator);
        let file = self.picture == Picture::File;
        v.push(choice(M_COPIED, "The picture you copied", file));
        vec![submenu('\u{EB9F}', "Picture", v)]
    }

    fn pick(&mut self, cx: &mut Cx<'_>, id: usize) {
        if id == M_COPIED {
            let copied = clipboard::get_files(cx.win)
                .and_then(|(v, _)| v.into_iter().find(|p| pictures::is_picture(p)));
            let Some(p) = copied else { return };
            cx.opts.set("picture", "file");
            cx.opts.set("file", p.to_string_lossy());
        } else if let Some(p) = PICTURES.get(id - FIRST_ID) {
            cx.opts.set("picture", p.1);
        }
        cx.save = true;
        self.read(cx.opts);
        self.load(cx);
        cx.redraw = true;
    }

    fn show_sample(&mut self, _kit: &Kit) {
        self.board = Board::shuffled(7);
        self.spent = Duration::from_secs(83);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_move_towards_the_gap() {
        let mut b = Board::solved();
        assert!(!b.push(15), "the gap itself");
        assert!(!b.push(0), "not in line");
        assert!(b.push(12));
        assert_eq!(b.0[12..], [15, 12, 13, 14]);
        assert!(b.push(0));
        assert_eq!((b.0[0], b.0[4], b.0[8], b.0[12]), (15, 0, 4, 8));
        assert!(b.push(12) && b.push(15) && b.is_solved());
    }

    #[test]
    fn shuffled_boards_can_be_solved() {
        for seed in 1..40 {
            let b = Board::shuffled(seed);
            assert!(!b.is_solved());
            // Solvable when the swaps needed and the gap's row agree (four rows).
            let t: Vec<u8> = b.0.iter().copied().filter(|t| *t != GAP_TILE).collect();
            let swaps: usize = (0..t.len())
                .map(|i| t[i + 1..].iter().filter(|x| **x < t[i]).count())
                .sum();
            assert_eq!((swaps + (3 - b.gap() / N)) % 2, 0);
        }
    }
}
