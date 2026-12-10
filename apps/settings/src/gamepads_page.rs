//! Settings > Game controllers: the controllers that are connected, each with a picture that
//! shows what is pressed, and a button that shakes it. What joy.cpl's "Test" page was.
//!
//! A thread reads them, only while this window is in front and shows this page: a game
//! played meanwhile has its controller for itself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, FONT, FONT_DISPLAY, FONT_ICONS, GREEN, MUTED, RED, TEXT};
use crow_win32::gamepad::{self, Battery, Id, Pad, Reading, button as b};
use crow_win32::{Win, hwnd};

use crate::page::{Group, ListPage, Note, Page, READY, Row, Source, button, primary};

const BLUETOOTH: usize = 1;
const POINTERS: usize = 2;
/// Shake controller `i`.
const SHAKE: usize = 100;
/// The X button's.
const BLUE: Color = Color::rgba(64, 156, 255, 1.0);

/// How often what is pressed is read, and how often what is connected.
const TICK: Duration = Duration::from_millis(16);
const LOOK: Duration = Duration::from_secs(2);

#[derive(Clone, Default, PartialEq)]
struct State {
    pads: Vec<Pad>,
    /// One for each; `None` when it did not answer.
    now: Vec<Option<Reading>>,
}

/// Reads the controllers until it is dropped.
struct Watch {
    end: Arc<AtomicBool>,
    /// What was read and not taken yet.
    news: Arc<Mutex<Option<State>>>,
}

impl Watch {
    fn start(win: Win) -> Option<Self> {
        let w = Self {
            end: Default::default(),
            news: Default::default(),
        };
        let (end, news) = (w.end.clone(), w.news.clone());
        std::thread::Builder::new()
            .name("game-controllers".into())
            .spawn(move || watch(win, &end, &news))
            .ok()?;
        Some(w)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.end.store(true, Ordering::SeqCst);
    }
}

fn watch(win: Win, end: &AtomicBool, news: &Mutex<Option<State>>) {
    let mut state = State::default();
    let mut looked: Option<Instant> = None;
    while !end.load(Ordering::SeqCst) {
        if looked.is_some() && hwnd::foreground() != Some(win.hwnd()) {
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        let mut new = state.clone();
        if looked.is_none_or(|t| t.elapsed() > LOOK) {
            new.pads = gamepad::connected();
            looked = Some(Instant::now());
        }
        new.now = new.pads.iter().map(|p| gamepad::read(p.id)).collect();
        if new != state {
            state = new;
            let Ok(mut n) = news.lock() else { return };
            // The window is told once for what it has not looked at yet.
            if n.replace(state.clone()).is_none() {
                win.post(READY, 0, 0);
            }
        }
        std::thread::sleep(match state.pads.is_empty() {
            true => Duration::from_millis(500),
            false => TICK,
        });
    }
}

/// Shakes a controller with one motor, then with the other.
fn shake(id: Id) {
    let _ = std::thread::Builder::new()
        .name("shake".into())
        .spawn(move || {
            for (heavy, light) in [(0.8, 0.0), (0.0, 0.8)] {
                gamepad::vibrate(id, heavy, light);
                std::thread::sleep(Duration::from_millis(400));
            }
            gamepad::vibrate(id, 0.0, 0.0);
        });
}

/// The rows under the controllers.
struct Rows {
    any: bool,
}

impl Source for Rows {
    fn groups(&mut self) -> Vec<Group> {
        let mut rows = Vec::new();
        if !self.any {
            rows.push(Row::new(
                '\u{E7FC}',
                "No controller is connected",
                "Plug one in, or turn on one that was paired: it shows up here by itself",
            ));
        }
        rows.push(
            Row::new(
                '\u{E702}',
                "Add a wireless controller",
                "Hold its pairing button, then look for it on the Bluetooth page",
            )
            .with(vec![if self.any {
                button("Bluetooth", BLUETOOTH)
            } else {
                primary("Bluetooth", BLUETOOTH)
            }]),
        );
        rows.push(
            Row::new(
                '\u{E962}',
                "Mouse & keyboard",
                "Pointer speed, buttons, key repeat",
            )
            .with(vec![button("Mouse & keyboard", POINTERS)]),
        );
        vec![Group::new("", rows)]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        crate::go(
            win,
            match id {
                BLUETOOTH => crate::SEC_BLUETOOTH,
                _ => crate::SEC_INPUT,
            },
        );
        None
    }
}

const CARD_H: f32 = 268.0;
const GAP: f32 = 10.0;
/// The picture's part of a card.
const PICTURE_W: f32 = 400.0;

pub struct GamepadsPage {
    rows: ListPage<Rows>,
    state: State,
    watch: Option<Watch>,
    title: TextStyle,
    sub: TextStyle,
    letter: TextStyle,
    small: TextStyle,
    glyph: TextStyle,
}

fn white(a: f32) -> Color {
    Color::rgba(255, 255, 255, a)
}

fn battery_text(b: Battery) -> Option<&'static str> {
    Some(match b {
        Battery::Unknown => return None,
        Battery::Wired => "With a cable",
        Battery::Level(0) => "Battery empty",
        Battery::Level(1) => "Battery low",
        Battery::Level(2) => "Battery half full",
        Battery::Level(_) => "Battery full",
    })
}

impl GamepadsPage {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as B};
        Ok(Self {
            rows: ListPage::new(r, Rows { any: false })?,
            state: State::default(),
            watch: None,
            title: r.text_style(FONT_DISPLAY, 16.0, B, Align::Leading)?,
            sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
            letter: r.text_style(FONT, 11.0, B, Align::Center)?,
            small: r.text_style(FONT, 9.5, B, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 12.0, N, Align::Center)?,
        })
    }

    fn take(&mut self, s: State) {
        self.state = s;
        let any = !self.state.pads.is_empty();
        if self.rows.source.any != any {
            self.rows.source.any = any;
            self.rows.reload();
        }
    }

    fn cards(&self, area: Rect) -> Vec<Rect> {
        (0..self.state.pads.len())
            .map(|i| {
                let y = area.y + i as f32 * (CARD_H + GAP);
                Rect::new(area.x, y, area.w, CARD_H)
            })
            .collect()
    }

    fn below(&self, area: Rect) -> Rect {
        let y = self
            .cards(area)
            .last()
            .map_or(area.y, |r| r.bottom() + 18.0);
        Rect::new(area.x, y, area.w, area.h)
    }

    /// The button that shakes the controller of a card.
    fn shake_button(card: Rect) -> Rect {
        let x = card.x + PICTURE_W + 24.0;
        Rect::new(x, card.bottom() - 56.0, 110.0, 32.0)
    }

    fn draw_card(&self, c: &mut Canvas<'_>, i: usize, r: Rect, hover: Option<usize>) {
        let pad = &self.state.pads[i];
        c.fill_round_rect(r, 12.0, CARD);
        let now = self.state.now.get(i).and_then(|n| n.as_ref());
        let pic = Rect::new(r.x + 12.0, r.y + 12.0, PICTURE_W - 24.0, r.h - 24.0);
        let mut lines: Vec<String> = Vec::new();
        lines.extend(battery_text(pad.battery).map(String::from));
        match now {
            Some(Reading::Xbox {
                buttons,
                triggers,
                left,
                right,
            }) => {
                self.draw_xbox(c, pic, *buttons, *triggers, *left, *right);
                let stick = |(x, y): (f32, f32)| format!("{x:+.2}, {y:+.2}");
                lines.push(format!("Left stick: {}", stick(*left)));
                lines.push(format!("Right stick: {}", stick(*right)));
                let (a, z) = (triggers.0 * 100.0, triggers.1 * 100.0);
                lines.push(format!("Triggers: {a:.0}% and {z:.0}%"));
            }
            Some(Reading::Other { buttons, axes, hat }) => {
                self.draw_other(c, pic, pad, *buttons, axes, *hat);
                lines.push(format!("{} buttons, {} axes", pad.buttons, pad.axes));
            }
            None => lines.push("It doesn't answer".into()),
        }
        let x = r.x + PICTURE_W + 24.0;
        let w = (r.right() - x - 16.0).max(0.0);
        let t = Rect::new(x, r.y + 24.0, w, 26.0);
        c.text(&utf16(&pad.name), &self.title, t, TEXT);
        for (k, l) in lines.iter().enumerate() {
            let at = Rect::new(x, r.y + 58.0 + k as f32 * 22.0, w, 20.0);
            c.text(&utf16(l), &self.sub, at, MUTED);
        }
        if matches!(pad.id, Id::Xbox(_)) {
            let at = Self::shake_button(r);
            let hot = hover == Some(SHAKE + i);
            c.fill_round_rect(at, 8.0, if hot { CARD_HOVER } else { CARD });
            c.text(&utf16("Vibrate"), &self.letter, at, TEXT);
        }
    }

    fn draw_xbox(
        &self,
        c: &mut Canvas<'_>,
        r: Rect,
        buttons: u16,
        triggers: (f32, f32),
        left: (f32, f32),
        right: (f32, f32),
    ) {
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0 + 18.0);
        let on = |bit: u16| buttons & bit != 0;
        let key = |bit: u16| if on(bit) { ACCENT } else { white(0.14) };
        // The body: a middle and two grips.
        let body = Color::rgba(74, 76, 86, 1.0);
        c.fill_ellipse(cx - 104.0, cy + 42.0, 46.0, 62.0, body);
        c.fill_ellipse(cx + 104.0, cy + 42.0, 46.0, 62.0, body);
        let middle = Rect::new(cx - 142.0, cy - 66.0, 284.0, 132.0);
        c.fill_round_rect(middle, 58.0, body);
        // Triggers fill up as they are pressed.
        for (side, v, shoulder) in [
            (-1.0, triggers.0, b::LEFT_SHOULDER),
            (1.0, triggers.1, b::RIGHT_SHOULDER),
        ] {
            let x = cx + side * 84.0 - 38.0;
            let t = Rect::new(x, cy - 112.0, 76.0, 14.0);
            c.fill_round_rect(t, 7.0, white(0.14));
            if v > 0.02 {
                let full = Rect::new(x, t.y, (76.0 * v).max(14.0), 14.0);
                c.fill_round_rect(full, 7.0, ACCENT);
            }
            c.fill_round_rect(Rect::new(x, cy - 90.0, 76.0, 14.0), 7.0, key(shoulder));
        }
        let mut stick = |x: f32, y: f32, at: (f32, f32), bit: u16| {
            c.fill_ellipse(x, y, 28.0, 28.0, Color::rgba(0, 0, 0, 0.3));
            let moved = at.0.hypot(at.1) > 0.2;
            let color = match (on(bit), moved) {
                (true, _) => ACCENT,
                (_, true) => ACCENT.with_alpha(0.65),
                _ => white(0.28),
            };
            c.fill_ellipse(x + at.0 * 13.0, y - at.1 * 13.0, 17.0, 17.0, color);
        };
        stick(cx - 86.0, cy - 20.0, left, b::LEFT_STICK);
        stick(cx + 44.0, cy + 34.0, right, b::RIGHT_STICK);
        let (px, py) = (cx - 44.0, cy + 34.0);
        c.fill_round_rect(Rect::new(px - 9.0, py - 9.0, 18.0, 18.0), 2.0, white(0.14));
        for (bit, dx, dy) in [
            (b::UP, 0.0, -18.0),
            (b::DOWN, 0.0, 18.0),
            (b::LEFT, -18.0, 0.0),
            (b::RIGHT, 18.0, 0.0),
        ] {
            let at = Rect::new(px + dx - 9.0, py + dy - 9.0, 18.0, 18.0);
            c.fill_round_rect(at, 4.0, key(bit));
        }
        for (bit, dx, dy, name, color) in [
            (b::Y, 0.0, -24.0, "Y", AMBER),
            (b::A, 0.0, 24.0, "A", GREEN),
            (b::X, -24.0, 0.0, "X", BLUE),
            (b::B, 24.0, 0.0, "B", RED),
        ] {
            let (x, y) = (cx + 86.0 + dx, cy - 20.0 + dy);
            let fill = if on(bit) {
                color
            } else {
                Color::rgba(0, 0, 0, 0.3)
            };
            c.fill_ellipse(x, y, 13.0, 13.0, fill);
            let at = Rect::new(x - 13.0, y - 13.0, 26.0, 26.0);
            c.text(
                &utf16(name),
                &self.letter,
                at,
                if on(bit) { TEXT } else { color },
            );
        }
        for (bit, dx, g) in [(b::BACK, -22.0, '\u{E8C4}'), (b::START, 22.0, '\u{E700}')] {
            let (x, y) = (cx + dx, cy - 30.0);
            c.fill_ellipse(x, y, 10.0, 10.0, key(bit));
            let at = Rect::new(x - 10.0, y - 10.0, 20.0, 20.0);
            c.text(&utf16(&g.to_string()), &self.glyph, at, TEXT);
        }
    }

    fn draw_other(
        &self,
        c: &mut Canvas<'_>,
        r: Rect,
        pad: &Pad,
        buttons: u32,
        axes: &[f32],
        hat: Option<f32>,
    ) {
        // The first two axes are a stick.
        let box_ = Rect::new(r.x + 8.0, r.y + 8.0, 104.0, 104.0);
        c.fill_round_rect(box_, 10.0, Color::rgba(0, 0, 0, 0.25));
        if let [x, y, ..] = axes {
            let (px, py) = (box_.x + 12.0 + x * 80.0, box_.y + 12.0 + y * 80.0);
            c.line(
                (box_.x + 52.0, box_.y),
                (box_.x + 52.0, box_.bottom()),
                white(0.1),
                1.0,
            );
            c.line(
                (box_.x, box_.y + 52.0),
                (box_.right(), box_.y + 52.0),
                white(0.1),
                1.0,
            );
            c.fill_ellipse(px, py, 8.0, 8.0, ACCENT);
        }
        for (k, v) in axes.iter().skip(2).enumerate() {
            let y = box_.y + k as f32 * 26.0;
            let name = ["Z", "R", "U", "V"].get(k).copied().unwrap_or_default();
            let label = Rect::new(box_.right() + 14.0, y, 20.0, 18.0);
            c.text(&utf16(name), &self.letter, label, MUTED);
            let bar = Rect::new(label.right() + 4.0, y + 5.0, 110.0, 8.0);
            c.fill_round_rect(bar, 4.0, white(0.14));
            let full = Rect::new(bar.x, bar.y, (bar.w * v).max(8.0), bar.h);
            c.fill_round_rect(full, 4.0, ACCENT);
        }
        if pad.hat {
            let (hx, hy) = (r.right() - 40.0, box_.y + 40.0);
            c.fill_ellipse(hx, hy, 32.0, 32.0, Color::rgba(0, 0, 0, 0.25));
            let (dx, dy) = match hat {
                Some(d) => (d.to_radians().sin() * 22.0, -d.to_radians().cos() * 22.0),
                None => (0.0, 0.0),
            };
            let color = if hat.is_some() { ACCENT } else { white(0.28) };
            c.fill_ellipse(hx + dx, hy + dy, 9.0, 9.0, color);
        }
        let per = ((r.w - 16.0) / 28.0) as u32;
        for k in 0..pad.buttons {
            let x = r.x + 20.0 + (k % per) as f32 * 28.0;
            let y = box_.bottom() + 30.0 + (k / per) as f32 * 28.0;
            let on = buttons & (1 << k) != 0;
            c.fill_ellipse(x, y, 12.0, 12.0, if on { ACCENT } else { white(0.14) });
            let at = Rect::new(x - 12.0, y - 12.0, 24.0, 24.0);
            c.text(&utf16(&(k + 1).to_string()), &self.small, at, TEXT);
        }
    }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Page for GamepadsPage {
    fn window(&mut self, win: Win) {
        self.watch = Watch::start(win);
    }

    fn settle(&mut self) {
        // CROWSHELL_SNAPSHOT_GAMEPADS: made-up ones, pressed here and there.
        if std::env::var_os("CROWSHELL_SNAPSHOT_GAMEPADS").is_none() {
            return;
        }
        let pad = |id, name: &str, battery, buttons, axes| Pad {
            id,
            name: name.into(),
            battery,
            buttons,
            axes,
            hat: true,
        };
        self.take(State {
            pads: vec![
                pad(Id::Xbox(0), "Xbox controller", Battery::Level(2), 14, 6),
                pad(Id::Other(1), "Flight Stick X", Battery::Unknown, 16, 4),
            ],
            now: vec![
                Some(Reading::Xbox {
                    buttons: b::A | b::UP | b::LEFT_SHOULDER,
                    triggers: (0.0, 0.6),
                    left: (0.7, 0.5),
                    right: (0.0, 0.0),
                }),
                Some(Reading::Other {
                    buttons: 0b1001,
                    axes: vec![0.3, 0.6, 0.8, 0.5],
                    hat: Some(45.0),
                }),
            ],
        });
    }

    fn woke(&mut self) -> Note {
        let news = self.watch.as_ref().and_then(|w| w.news.lock().ok()?.take());
        if let Some(s) = news {
            self.take(s);
        }
        None
    }

    fn height(&self, area: Rect) -> f32 {
        let below = self.below(area);
        below.y - area.y + self.rows.height(below)
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        let card = self.cards(area).iter().position(|r| r.contains(x, y));
        if let Some(i) = card {
            let at = Self::shake_button(self.cards(area)[i]);
            let xbox = matches!(self.state.pads[i].id, Id::Xbox(_));
            return (xbox && at.contains(x, y)).then_some(SHAKE + i);
        }
        self.rows.hit(self.below(area), x, y)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        match hit.checked_sub(SHAKE) {
            Some(i) => {
                shake(self.state.pads.get(i)?.id);
                None
            }
            None => self.rows.click(hit, win),
        }
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        for (i, card) in self.cards(area).into_iter().enumerate() {
            if card.bottom() >= view.y && card.y <= view.bottom() {
                self.draw_card(c, i, card, hover);
            }
        }
        self.rows.draw(c, r, self.below(area), view, hover);
    }
}
