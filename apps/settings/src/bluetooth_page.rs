//! Settings > Bluetooth & devices: Bluetooth on or off, the paired devices with whether each
//! is connected, and removing one (two clicks). Pairing a new device opens Windows' own Add
//! device flow (it needs Windows' pairing UI).
//!
//! The WinRT calls behind this wait for the radio and the devices, so they run on a worker
//! thread with its own apartment and post [`READY`]; the page never blocks.

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, FONT, FONT_ICONS, GREEN, MUTED, RED, TEXT};
use crow_win32::Win;
use crow_win32::bluetooth::{self, Device};

/// Posted by the worker when a read or change finished.
pub const READY: u32 = crow_win32::msg::WM_APP + 31;

const ROW_H: f32 = 64.0;
const GAP: f32 = 8.0;
const HEAD: f32 = 36.0;
const CONFIRM: Duration = Duration::from_secs(4);

pub const LINKS: [(&str, &str); 3] = [
    ("Bluetooth in Windows Settings", "ms-settings:bluetooth"),
    ("Devices and printers", "ms-settings:printers"),
    ("Mouse", "ms-settings:mousetouchpad"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Radio,
    Add,
    Remove(usize),
    Link(usize),
}

/// What the worker read.
struct State {
    radio: Result<Option<bool>, String>,
    devices: Result<Vec<Device>, String>,
    note: Option<(String, bool)>,
}

struct Styles {
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
}

pub struct BluetoothPage {
    state: Option<State>,
    busy: bool,
    armed: Option<(usize, Instant)>,
    rx: Option<Receiver<State>>,
    win: Option<Win>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Reads everything, after doing `change` first (on the worker).
fn read_after(change: impl FnOnce() -> Option<(String, bool)>) -> State {
    let note = change();
    State {
        radio: bluetooth::radio_on().map_err(|e| e.message()),
        devices: bluetooth::paired().map_err(|e| e.message()),
        note,
    }
}

impl BluetoothPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let mut p = Self {
            state: None,
            busy: false,
            armed: None,
            rx: None,
            win,
            st: Styles {
                head: r.text_style(FONT, 13.0, S, Align::Leading)?,
                title: r.text_style(FONT, 13.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                glyph: r.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
        };
        p.refresh();
        Ok(p)
    }

    /// Runs `change` then a fresh read on the worker (right away without a window).
    fn run(&mut self, change: impl FnOnce() -> Option<(String, bool)> + Send + 'static) {
        match self.win {
            Some(win) => {
                let (tx, rx) = channel();
                self.rx = Some(rx);
                self.busy = true;
                let _ = std::thread::Builder::new()
                    .name("settings-bluetooth".into())
                    .spawn(move || {
                        let _com = crow_win32::com::init_mta();
                        let _ = tx.send(read_after(change));
                        win.post(READY, 0, 0);
                    });
            }
            None => {
                let _com = crow_win32::com::init_mta();
                self.state = Some(read_after(change));
            }
        }
    }

    pub fn refresh(&mut self) {
        if !self.busy {
            self.run(|| None);
        }
    }

    /// Takes the worker's result; returns its message, if any.
    pub fn poll(&mut self) -> Option<(String, bool)> {
        let s = self.rx.as_ref()?.try_recv().ok()?;
        self.busy = false;
        let note = s.note.clone();
        self.state = Some(s);
        note
    }

    fn devices(&self) -> &[Device] {
        match &self.state {
            Some(State { devices: Ok(v), .. }) => v,
            _ => &[],
        }
    }

    fn radio_row(area: Rect) -> Rect {
        Rect::new(area.x, area.y, area.w, ROW_H)
    }

    fn add_row(area: Rect) -> Rect {
        Rect::new(area.x, area.y + ROW_H + GAP, area.w, ROW_H)
    }

    fn device_rows(&self, area: Rect) -> Vec<Rect> {
        let y = area.y + 2.0 * (ROW_H + GAP) + HEAD;
        (0..self.devices().len().max(1))
            .map(|i| Rect::new(area.x, y + i as f32 * (ROW_H + GAP), area.w, ROW_H))
            .collect()
    }

    fn button(row: Rect, w: f32) -> Rect {
        Rect::new(
            row.right() - 14.0 - w,
            row.y + (ROW_H - 32.0) / 2.0,
            w,
            32.0,
        )
    }

    fn switch(row: Rect) -> Rect {
        Rect::new(
            row.right() - 16.0 - 44.0,
            row.y + (ROW_H - 22.0) / 2.0,
            44.0,
            22.0,
        )
    }

    fn link_rects(&self, area: Rect) -> Vec<Rect> {
        let y = self.device_rows(area).last().map_or(area.y, |r| r.bottom()) + 2.0 * GAP;
        let w = (area.w - 2.0 * 8.0) / 3.0;
        (0..LINKS.len())
            .map(|i| Rect::new(area.x + i as f32 * (w + 8.0), y, w, 40.0))
            .collect()
    }

    pub fn content_height(&self, area: Rect) -> f32 {
        self.link_rects(area)
            .first()
            .map_or(0.0, |r| r.bottom() + 16.0 - area.y)
    }

    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        if Self::radio_row(area).contains(x, y) {
            return Some(Hit::Radio);
        }
        if Self::button(Self::add_row(area), 130.0).contains(x, y) {
            return Some(Hit::Add);
        }
        if !self.devices().is_empty()
            && let Some(i) = self
                .device_rows(area)
                .iter()
                .position(|r| Self::button(*r, 96.0).contains(x, y))
        {
            return Some(Hit::Remove(i));
        }
        self.link_rects(area)
            .iter()
            .position(|r| r.contains(x, y))
            .map(Hit::Link)
    }

    fn armed(&self, i: usize) -> bool {
        self.armed
            .is_some_and(|(a, t)| a == i && t.elapsed() < CONFIRM)
    }

    /// Applies a click. Returns (message, whether a disarm timer is needed).
    pub fn apply(&mut self, hit: Hit) -> (Option<(String, bool)>, bool) {
        let open = |t: &str| {
            crow_win32::shell::open(t)
                .err()
                .map(|e| (format!("Can't open it: {}", e.message()), true))
        };
        match hit {
            Hit::Radio => {
                let on = match &self.state {
                    Some(State {
                        radio: Ok(Some(on)),
                        ..
                    }) => *on,
                    _ => return (None, false),
                };
                if self.busy {
                    return (None, false);
                }
                self.run(move || {
                    bluetooth::set_radio(!on)
                        .err()
                        .map(|e| (format!("Couldn't change Bluetooth: {}", e.message()), true))
                });
                (None, false)
            }
            Hit::Add => (open("ms-settings:bluetooth"), false),
            Hit::Link(i) => (open(LINKS[i].1), false),
            Hit::Remove(i) => {
                let Some(d) = self.devices().get(i).cloned() else {
                    return (None, false);
                };
                if self.busy {
                    return (None, false);
                }
                if !self.armed(i) {
                    self.armed = Some((i, Instant::now()));
                    return (None, true);
                }
                self.armed = None;
                self.run(move || {
                    Some(match bluetooth::unpair(&d.id) {
                        Ok(true) => (format!("Removed {}", d.name), false),
                        Ok(false) => (format!("Windows didn't remove {}", d.name), true),
                        Err(e) => (format!("Couldn't remove {}: {}", d.name, e.message()), true),
                    })
                });
                (None, false)
            }
        }
    }

    fn row_text(&self, c: &mut Canvas<'_>, r: Rect, x: f32, title: &str, sub: &str, right: f32) {
        c.text(
            &utf16(title),
            &self.st.title,
            Rect::new(x, r.y + 12.0, right - x - 10.0, 22.0),
            TEXT,
        );
        c.text(
            &utf16(sub),
            &self.st.sub,
            Rect::new(x, r.y + 34.0, right - x - 10.0, 18.0),
            MUTED,
        );
    }

    pub fn draw(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>) {
        // Bluetooth on/off.
        let r = Self::radio_row(area);
        c.fill_round_rect(
            r,
            12.0,
            if hover == Some(Hit::Radio) {
                CARD_HOVER
            } else {
                CARD
            },
        );
        let g = Rect::new(r.x + 14.0, r.y + 14.0, 36.0, 36.0);
        c.fill_round_rect(g, 10.0, Color::rgba(10, 132, 255, 0.18));
        c.text(&utf16("\u{E702}"), &self.st.glyph, g, ACCENT);
        let sw = Self::switch(r);
        let (on, sub) = match &self.state {
            None => (None, "Reading…".to_string()),
            Some(State {
                radio: Ok(Some(true)),
                ..
            }) => (Some(true), "On: devices can connect".into()),
            Some(State {
                radio: Ok(Some(false)),
                ..
            }) => (Some(false), "Off".into()),
            Some(State {
                radio: Ok(None), ..
            }) => (None, "This PC has no Bluetooth".into()),
            Some(State { radio: Err(e), .. }) => (None, format!("Unavailable: {e}")),
        };
        let sub = if self.busy && self.state.is_some() {
            "Working…".to_string()
        } else {
            sub
        };
        self.row_text(c, r, g.right() + 12.0, "Bluetooth", &sub, sw.x);
        if let Some(on) = on {
            c.fill_round_rect(
                sw,
                11.0,
                if on {
                    ACCENT
                } else {
                    Color::rgba(255, 255, 255, 0.16)
                },
            );
            let kx = if on { sw.right() - 11.0 } else { sw.x + 11.0 };
            c.fill_ellipse(kx, sw.y + 11.0, 8.0, 8.0, TEXT);
        }

        // Add a device.
        let r = Self::add_row(area);
        c.fill_round_rect(r, 12.0, CARD);
        let b = Self::button(r, 130.0);
        self.row_text(
            c,
            r,
            r.x + 18.0,
            "Add a device",
            "Pair headphones, a controller, a phone and more, with Windows' pairing",
            b.x,
        );
        c.fill_round_rect(
            b,
            8.0,
            if hover == Some(Hit::Add) {
                ACCENT
            } else {
                Color::rgba(10, 132, 255, 0.75)
            },
        );
        c.text(&utf16("Add device"), &self.st.button, b, TEXT);

        // Paired devices.
        let y = area.y + 2.0 * (ROW_H + GAP);
        c.text(
            &utf16("Paired devices"),
            &self.st.head,
            Rect::new(area.x + 4.0, y, area.w, HEAD),
            TEXT,
        );
        let rows = self.device_rows(area);
        if self.devices().is_empty() {
            let msg = match &self.state {
                None => "Reading…".to_string(),
                Some(State {
                    devices: Err(e), ..
                }) => format!("Paired devices are unavailable: {e}"),
                _ => "No paired devices".into(),
            };
            c.fill_round_rect(rows[0], 12.0, CARD);
            c.text(
                &utf16(&msg),
                &self.st.sub,
                Rect::new(rows[0].x + 18.0, rows[0].y, rows[0].w - 36.0, ROW_H),
                FAINT,
            );
        }
        for (i, (d, r)) in self.devices().iter().zip(&rows).enumerate() {
            c.fill_round_rect(*r, 12.0, CARD);
            let g = Rect::new(r.x + 14.0, r.y + 14.0, 36.0, 36.0);
            c.fill_round_rect(g, 10.0, Color::rgba(255, 255, 255, 0.08));
            c.text(
                &utf16(if d.low_energy { "\u{E8EA}" } else { "\u{E702}" }),
                &self.st.glyph,
                g,
                TEXT,
            );
            let b = Self::button(*r, 96.0);
            let (status, color) = match d.connected {
                Some(true) => ("Connected", GREEN),
                Some(false) => ("Paired, not connected", MUTED),
                None => ("Paired", MUTED),
            };
            c.text(
                &utf16(&d.name),
                &self.st.title,
                Rect::new(g.right() + 12.0, r.y + 12.0, b.x - g.right() - 24.0, 22.0),
                TEXT,
            );
            c.text(
                &utf16(status),
                &self.st.sub,
                Rect::new(g.right() + 12.0, r.y + 34.0, b.x - g.right() - 24.0, 18.0),
                color,
            );
            let armed = self.armed(i);
            let bg = if armed {
                Color::rgba(255, 69, 58, 0.35)
            } else if hover == Some(Hit::Remove(i)) {
                CARD_HOVER
            } else {
                Color::rgba(255, 255, 255, 0.08)
            };
            c.fill_round_rect(b, 8.0, bg);
            c.text(
                &utf16(if armed { "Click again" } else { "Remove" }),
                &self.st.button,
                b,
                if armed { RED } else { TEXT },
            );
        }
        for (i, r) in self.link_rects(area).iter().enumerate() {
            c.fill_round_rect(
                *r,
                10.0,
                if hover == Some(Hit::Link(i)) {
                    CARD_HOVER
                } else {
                    CARD
                },
            );
            c.text(&utf16(LINKS[i].0), &self.st.button, *r, TEXT);
        }
    }
}
