//! Settings > Wi-Fi: the radio on or off, the networks in range with signal and security,
//! connecting (a saved network at once, a new one with its password typed here), disconnecting
//! and forgetting (two clicks). Work and school (802.1X) networks open Windows' own flyout,
//! which has the sign-in they need.
//!
//! The WLAN and radio calls wait on Windows services, so they run on a worker thread that
//! posts [`READY`]. After a scan or a connect the worker itself waits the few seconds Windows
//! needs before reading again: no timers on the window.

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, FONT, FONT_ICONS, GREEN, MUTED, RED, TEXT};
use crow_win32::Win;
use crow_win32::wifi::{self, Network, Security, Wifi};

/// Posted by the worker when a read or change finished.
pub const READY: u32 = crow_win32::msg::WM_APP + 44;

const ROW_H: f32 = 64.0;
const OPEN_H: f32 = 118.0;
const GAP: f32 = 8.0;
const HEAD: f32 = 40.0;
const CONFIRM: Duration = Duration::from_secs(4);

pub const LINKS: [(&str, &str); 3] = [
    ("Wi-Fi in Windows Settings", "ms-settings:network-wifi"),
    ("Known networks", "ms-settings:network-wifisettings"),
    ("Hidden network…", "ms-availablenetworks:"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Radio,
    Scan,
    /// The row's main button: Connect, Disconnect, or "Join in Windows".
    Main(usize),
    Forget(usize),
    Field,
    Show,
    Join,
    Cancel,
    Link(usize),
}

/// What the worker read.
struct State {
    radio: Result<Option<bool>, String>,
    adapter: Option<String>,
    networks: Result<Vec<Network>, String>,
    note: Option<(String, bool)>,
}

struct Styles {
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    glyph: TextStyle,
    small_glyph: TextStyle,
    button: TextStyle,
    field: TextStyle,
}

/// The network a password is being typed for.
struct Joining {
    ssid: String,
    password: String,
    show: bool,
}

pub struct WifiPage {
    state: Option<State>,
    busy: Option<&'static str>,
    armed: Option<(usize, Instant)>,
    joining: Option<Joining>,
    rx: Option<Receiver<State>>,
    win: Option<Win>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn connected_ssid(w: &Wifi) -> Option<String> {
    w.networks()
        .ok()?
        .into_iter()
        .find(|n| n.connected)
        .map(|n| n.ssid)
}

/// Reads everything, after doing `change` first (on the worker).
fn read_after(change: impl FnOnce() -> Option<(String, bool)>) -> State {
    let note = change();
    let radio = wifi::radio_on().map_err(|e| e.message());
    let (adapter, networks) = match Wifi::open() {
        Ok(Some(w)) => {
            let nets = if matches!(radio, Ok(Some(false))) {
                Ok(Vec::new()) // off: the adapter answers "powered down", not a list
            } else {
                w.networks().map_err(|e| e.message())
            };
            (Some(w.adapter.clone()), nets)
        }
        Ok(None) => (None, Ok(Vec::new())),
        Err(e) => (None, Err(e.message())),
    };
    State {
        radio,
        adapter,
        networks,
        note,
    }
}

/// Waits up to `limit` for the connection to `ssid` to come up; the result as a note.
fn wait_connected(w: &Wifi, ssid: &str, limit: Duration) -> (String, bool) {
    let start = Instant::now();
    while start.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(500));
        if connected_ssid(w).as_deref() == Some(ssid) {
            return (format!("Connected to {ssid}"), false);
        }
    }
    (
        format!("Couldn't connect to {ssid}: check the password and the signal"),
        true,
    )
}

impl WifiPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let mut p = Self {
            state: None,
            busy: None,
            armed: None,
            joining: None,
            rx: None,
            win,
            st: Styles {
                head: r.text_style(FONT, 13.0, S, Align::Leading)?,
                title: r.text_style(FONT, 13.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                glyph: r.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
                small_glyph: r.text_style(FONT_ICONS, 11.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
                field: r.text_style(FONT, 13.0, N, Align::Leading)?,
            },
        };
        p.refresh();
        Ok(p)
    }

    /// For snapshots: shows `networks` as read, with the radio on.
    pub fn set_demo(&mut self, adapter: &str, networks: Vec<Network>, joining: Option<&str>) {
        self.state = Some(State {
            radio: Ok(Some(true)),
            adapter: Some(adapter.into()),
            networks: Ok(networks),
            note: None,
        });
        self.busy = None;
        self.joining = joining.map(|s| Joining {
            ssid: s.into(),
            password: "hunter22".into(),
            show: false,
        });
    }

    /// Runs `change` then a fresh read on the worker (right away without a window).
    fn run(
        &mut self,
        what: &'static str,
        change: impl FnOnce() -> Option<(String, bool)> + Send + 'static,
    ) {
        match self.win {
            Some(win) => {
                let (tx, rx) = channel();
                self.rx = Some(rx);
                self.busy = Some(what);
                let _ = std::thread::Builder::new()
                    .name("settings-wifi".into())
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
        if self.busy.is_none() {
            self.run("Reading…", || None);
        }
    }

    /// Takes the worker's result; returns its message, if any.
    pub fn poll(&mut self) -> Option<(String, bool)> {
        let s = self.rx.as_ref()?.try_recv().ok()?;
        self.busy = None;
        let note = s.note.clone();
        self.state = Some(s);
        note
    }

    fn networks(&self) -> &[Network] {
        match &self.state {
            Some(State {
                networks: Ok(v), ..
            }) => v,
            _ => &[],
        }
    }

    fn radio(&self) -> Option<bool> {
        match &self.state {
            Some(State {
                radio: Ok(Some(on)),
                ..
            }) => Some(*on),
            _ => None,
        }
    }

    /// Whether keys go to the password field.
    pub fn typing(&self) -> bool {
        self.joining.is_some()
    }

    fn joining_index(&self) -> Option<usize> {
        let j = self.joining.as_ref()?;
        self.networks().iter().position(|n| n.ssid == j.ssid)
    }

    fn radio_row(area: Rect) -> Rect {
        Rect::new(area.x, area.y, area.w, ROW_H)
    }

    fn head_y(area: Rect) -> f32 {
        area.y + ROW_H + GAP
    }

    fn scan_button(area: Rect) -> Rect {
        Rect::new(area.right() - 96.0, Self::head_y(area) + 6.0, 96.0, 28.0)
    }

    fn rows(&self, area: Rect) -> Vec<Rect> {
        let open = self.joining_index();
        let mut y = Self::head_y(area) + HEAD;
        (0..self.networks().len().max(1))
            .map(|i| {
                let h = if open == Some(i) { OPEN_H } else { ROW_H };
                let r = Rect::new(area.x, y, area.w, h);
                y += h + GAP;
                r
            })
            .collect()
    }

    fn button(row: Rect, right: f32, w: f32) -> Rect {
        Rect::new(right - w, row.y + (ROW_H - 32.0) / 2.0, w, 32.0)
    }

    fn main_button(row: Rect) -> Rect {
        Self::button(row, row.right() - 14.0, 112.0)
    }

    fn forget_button(row: Rect) -> Rect {
        Self::button(row, Self::main_button(row).x - 8.0, 84.0)
    }

    fn field(row: Rect) -> Rect {
        Rect::new(
            row.x + 64.0,
            row.y + ROW_H + 2.0,
            row.w - 64.0 - 14.0 - 2.0 * 96.0 - 16.0,
            36.0,
        )
    }

    fn show_button(row: Rect) -> Rect {
        let f = Self::field(row);
        Rect::new(f.right() - 56.0, f.y + 4.0, 52.0, f.h - 8.0)
    }

    fn join_button(row: Rect) -> Rect {
        let f = Self::field(row);
        Rect::new(f.right() + 8.0, f.y + 2.0, 96.0, 32.0)
    }

    fn cancel_button(row: Rect) -> Rect {
        let j = Self::join_button(row);
        Rect::new(j.right() + 8.0, j.y, 96.0, 32.0)
    }

    fn link_rects(&self, area: Rect) -> Vec<Rect> {
        let y = self.rows(area).last().map_or(area.y, |r| r.bottom()) + 2.0 * GAP;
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
        if self.radio() == Some(true) && Self::scan_button(area).contains(x, y) {
            return Some(Hit::Scan);
        }
        let rows = self.rows(area);
        if let Some(i) = self.joining_index() {
            let r = rows[i];
            for (h, b) in [
                (Hit::Show, Self::show_button(r)),
                (Hit::Field, Self::field(r)),
                (Hit::Join, Self::join_button(r)),
                (Hit::Cancel, Self::cancel_button(r)),
            ] {
                if b.contains(x, y) {
                    return Some(h);
                }
            }
        }
        for (i, (n, r)) in self.networks().iter().zip(&rows).enumerate() {
            if Self::main_button(*r).contains(x, y) {
                return Some(Hit::Main(i));
            }
            if n.profile.is_some() && Self::forget_button(*r).contains(x, y) {
                return Some(Hit::Forget(i));
            }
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
        if self.busy.is_some() && !matches!(hit, Hit::Link(_) | Hit::Field | Hit::Show) {
            return (None, false);
        }
        match hit {
            Hit::Radio => {
                let Some(on) = self.radio() else {
                    return (None, false);
                };
                self.joining = None;
                self.run(
                    if on {
                        "Turning off…"
                    } else {
                        "Turning on…"
                    },
                    move || {
                        let r = wifi::set_radio(!on)
                            .err()
                            .map(|e| (format!("Couldn't change Wi-Fi: {}", e.message()), true));
                        if r.is_none() && !on {
                            // The adapter needs a moment after power-up before it lists anything.
                            std::thread::sleep(Duration::from_secs(3));
                        }
                        r
                    },
                );
                (None, false)
            }
            Hit::Scan => {
                self.run("Looking for networks…", || {
                    let w = match Wifi::open() {
                        Ok(Some(w)) => w,
                        Ok(None) => return None,
                        Err(e) => return Some((format!("Can't scan: {}", e.message()), true)),
                    };
                    match w.scan() {
                        Ok(()) => {
                            std::thread::sleep(Duration::from_secs(4));
                            None
                        }
                        Err(e) => Some((format!("Can't scan: {}", e.message()), true)),
                    }
                });
                (None, false)
            }
            Hit::Link(i) => (open(LINKS[i].1), false),
            Hit::Field => (None, false),
            Hit::Show => {
                if let Some(j) = &mut self.joining {
                    j.show = !j.show;
                }
                (None, false)
            }
            Hit::Cancel => {
                self.joining = None;
                (None, false)
            }
            Hit::Join => self.join(),
            Hit::Main(i) => {
                let Some(n) = self.networks().get(i).cloned() else {
                    return (None, false);
                };
                self.armed = None;
                if n.connected {
                    self.run("Disconnecting…", move || {
                        let w = Wifi::open().ok().flatten()?;
                        Some(match w.disconnect() {
                            Ok(()) => (format!("Disconnected from {}", n.ssid), false),
                            Err(e) => (format!("Couldn't disconnect: {}", e.message()), true),
                        })
                    });
                    return (None, false);
                }
                if let Some(profile) = n.profile.clone() {
                    self.run("Connecting…", move || {
                        let w = Wifi::open().ok().flatten()?;
                        Some(match w.connect(&profile) {
                            Ok(()) => wait_connected(&w, &n.ssid, Duration::from_secs(12)),
                            Err(e) => (format!("Couldn't connect: {}", e.message()), true),
                        })
                    });
                    return (None, false);
                }
                match n.security {
                    s if s.needs_password() => {
                        self.joining = Some(Joining {
                            ssid: n.ssid,
                            password: String::new(),
                            show: false,
                        });
                        (None, false)
                    }
                    Security::Open | Security::EnhancedOpen => {
                        self.run("Connecting…", move || {
                            let w = Wifi::open().ok().flatten()?;
                            Some(match w.connect_new(&n, "") {
                                Ok(()) => wait_connected(&w, &n.ssid, Duration::from_secs(12)),
                                Err(e) => (format!("Couldn't connect: {}", e.message()), true),
                            })
                        });
                        (None, false)
                    }
                    _ => (open("ms-availablenetworks:"), false),
                }
            }
            Hit::Forget(i) => {
                let Some(n) = self.networks().get(i).cloned() else {
                    return (None, false);
                };
                let Some(profile) = n.profile.clone() else {
                    return (None, false);
                };
                if !self.armed(i) {
                    self.armed = Some((i, Instant::now()));
                    return (None, true);
                }
                self.armed = None;
                self.run("Forgetting…", move || {
                    let w = Wifi::open().ok().flatten()?;
                    Some(match w.forget(&profile) {
                        Ok(()) => (format!("Forgot {}", n.ssid), false),
                        Err(e) => (format!("Couldn't forget {}: {}", n.ssid, e.message()), true),
                    })
                });
                (None, false)
            }
        }
    }

    /// Saves the typed password as a profile and connects.
    fn join(&mut self) -> (Option<(String, bool)>, bool) {
        let Some(j) = &self.joining else {
            return (None, false);
        };
        let Some(n) = self.networks().iter().find(|n| n.ssid == j.ssid).cloned() else {
            self.joining = None;
            return (None, false);
        };
        // Checked here first so a short password is a message, not a round trip.
        if let Err(m) = wifi::profile_xml(&n.ssid, n.security, &j.password) {
            return (Some((m, true)), false);
        }
        let password = std::mem::take(&mut self.joining.take().expect("checked").password);
        self.run("Connecting…", move || {
            let w = Wifi::open().ok().flatten()?;
            Some(match w.connect_new(&n, &password) {
                Ok(()) => wait_connected(&w, &n.ssid, Duration::from_secs(15)),
                Err(e) => (format!("Couldn't connect: {}", e.message()), true),
            })
        });
        (None, false)
    }

    /// A typed character for the password field (Backspace is 0x08). Returns whether the
    /// page changed.
    pub fn type_char(&mut self, ch: u32) -> bool {
        let Some(j) = &mut self.joining else {
            return false;
        };
        match ch {
            0x08 => j.password.pop().is_some(),
            c if c >= 0x20 && c != 0x7F => match char::from_u32(c) {
                Some(c) if j.password.chars().count() < 64 => {
                    j.password.push(c);
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// Pasted text for the password field (one line).
    pub fn paste(&mut self, text: &str) {
        if let Some(j) = &mut self.joining {
            for c in text.chars().filter(|c| !c.is_control()) {
                if j.password.chars().count() >= 64 {
                    break;
                }
                j.password.push(c);
            }
        }
    }

    /// Enter in the field joins, Esc cancels.
    pub fn key(&mut self, enter: bool) -> (Option<(String, bool)>, bool) {
        if enter {
            self.join()
        } else {
            self.joining = None;
            (None, false)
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

    fn pill(&self, c: &mut Canvas<'_>, b: Rect, label: &str, primary: bool, hover: bool) {
        let bg = match (primary, hover) {
            (true, true) => ACCENT,
            (true, false) => Color::rgba(10, 132, 255, 0.75),
            (false, true) => CARD_HOVER,
            (false, false) => Color::rgba(255, 255, 255, 0.08),
        };
        c.fill_round_rect(b, 8.0, bg);
        c.text(&utf16(label), &self.st.button, b, TEXT);
    }

    pub fn draw(&self, c: &mut Canvas<'_>, renderer: &Renderer, area: Rect, hover: Option<Hit>) {
        // Wi-Fi on/off.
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
        c.text(&utf16("\u{E701}"), &self.st.glyph, g, ACCENT);
        let sw = Rect::new(r.right() - 60.0, r.y + (ROW_H - 22.0) / 2.0, 44.0, 22.0);
        let adapter = self
            .state
            .as_ref()
            .and_then(|s| s.adapter.clone())
            .unwrap_or_default();
        let sub = match (&self.state, self.busy) {
            (_, Some(b)) => b.to_string(),
            (None, None) => "Reading…".into(),
            (Some(s), None) => match (&s.radio, &s.networks) {
                (_, Err(e)) => format!("Unavailable: {e}"),
                (Ok(Some(true)), _) => match self.networks().iter().find(|n| n.connected) {
                    Some(n) => format!("Connected to {}  ·  {adapter}", n.ssid),
                    None => format!("On, not connected  ·  {adapter}"),
                },
                (Ok(Some(false)), _) => format!("Off  ·  {adapter}"),
                (Ok(None), _) if s.adapter.is_none() => "This PC has no Wi-Fi adapter".into(),
                (Ok(None), _) => adapter.clone(),
                (Err(e), _) => format!("The radio is unavailable: {e}"),
            },
        };
        self.row_text(c, r, g.right() + 12.0, "Wi-Fi", &sub, sw.x);
        if let Some(on) = self.radio() {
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

        // Networks.
        let hy = Self::head_y(area);
        c.text(
            &utf16("Available networks"),
            &self.st.head,
            Rect::new(area.x + 4.0, hy, area.w - 120.0, HEAD),
            TEXT,
        );
        if self.radio() == Some(true) {
            let b = Self::scan_button(area);
            self.pill(c, b, "Refresh", false, hover == Some(Hit::Scan));
        }
        let rows = self.rows(area);
        if self.networks().is_empty() {
            let msg = match (&self.state, self.radio()) {
                (None, _) => "Reading…".to_string(),
                (
                    Some(State {
                        networks: Err(e), ..
                    }),
                    _,
                ) => format!("Networks are unavailable: {e}"),
                (_, Some(false)) => "Turn Wi-Fi on to see networks".into(),
                _ => "No networks found. Refresh to look again".into(),
            };
            c.fill_round_rect(rows[0], 12.0, CARD);
            c.text(
                &utf16(&msg),
                &self.st.sub,
                Rect::new(rows[0].x + 18.0, rows[0].y, rows[0].w - 36.0, ROW_H),
                FAINT,
            );
        }
        let joining = self.joining_index();
        for (i, (n, r)) in self.networks().iter().zip(&rows).enumerate() {
            c.fill_round_rect(*r, 12.0, CARD);
            let g = Rect::new(r.x + 14.0, r.y + 14.0, 36.0, 36.0);
            c.fill_round_rect(
                g,
                10.0,
                if n.connected {
                    Color::rgba(10, 132, 255, 0.18)
                } else {
                    Color::rgba(255, 255, 255, 0.08)
                },
            );
            // Signal: four steps of Segoe's Wi-Fi glyphs over a faint full one.
            let bars = match n.signal {
                0..=24 => "\u{E872}",
                25..=49 => "\u{E873}",
                50..=74 => "\u{E874}",
                _ => "\u{E701}",
            };
            c.text(&utf16("\u{E701}"), &self.st.glyph, g, FAINT);
            c.text(
                &utf16(bars),
                &self.st.glyph,
                g,
                if n.connected { ACCENT } else { TEXT },
            );
            if n.security != Security::Open {
                let l = Rect::new(g.right() - 12.0, g.bottom() - 13.0, 12.0, 12.0);
                c.text(&utf16("\u{E72E}"), &self.st.small_glyph, l, MUTED);
            }
            let mb = Self::main_button(*r);
            let fb = Self::forget_button(*r);
            let right = if n.profile.is_some() { fb.x } else { mb.x };
            let mut sub = String::new();
            if n.connected {
                sub.push_str("Connected  ·  ");
            } else if n.profile.is_some() {
                sub.push_str("Saved  ·  ");
            }
            sub.push_str(n.security.label());
            sub.push_str(&format!("  ·  {}% signal", n.signal));
            if n.access_points > 1 {
                sub.push_str(&format!("  ·  {} access points", n.access_points));
            }
            c.text(
                &utf16(&n.ssid),
                &self.st.title,
                Rect::new(g.right() + 12.0, r.y + 12.0, right - g.right() - 24.0, 22.0),
                TEXT,
            );
            c.text(
                &utf16(&sub),
                &self.st.sub,
                Rect::new(g.right() + 12.0, r.y + 34.0, right - g.right() - 24.0, 18.0),
                if n.connected { GREEN } else { MUTED },
            );
            let label = if n.connected {
                "Disconnect"
            } else if n.profile.is_some()
                || matches!(n.security, Security::Open | Security::EnhancedOpen)
                || n.security.needs_password()
            {
                "Connect"
            } else {
                "Join in Windows"
            };
            self.pill(
                c,
                mb,
                label,
                !n.connected && joining != Some(i),
                hover == Some(Hit::Main(i)),
            );
            if n.profile.is_some() {
                let armed = self.armed(i);
                let bg = if armed {
                    Color::rgba(255, 69, 58, 0.35)
                } else if hover == Some(Hit::Forget(i)) {
                    CARD_HOVER
                } else {
                    Color::rgba(255, 255, 255, 0.08)
                };
                c.fill_round_rect(fb, 8.0, bg);
                c.text(
                    &utf16(if armed { "Sure?" } else { "Forget" }),
                    &self.st.button,
                    fb,
                    if armed { RED } else { TEXT },
                );
            }
            if joining == Some(i)
                && let Some(j) = &self.joining
            {
                let f = Self::field(*r);
                c.fill_round_rect(f, 8.0, Color::rgba(0, 0, 0, 0.25));
                c.stroke_round_rect(f.inset(0.5, 0.5), 7.5, ACCENT, 1.0);
                let tr = Rect::new(f.x + 12.0, f.y, f.w - 76.0, f.h);
                if j.password.is_empty() {
                    c.text(&utf16("Network password"), &self.st.field, tr, FAINT);
                    c.fill_rect(Rect::new(tr.x, f.y + 9.0, 1.5, 18.0), ACCENT);
                } else {
                    let shown: String = if j.show {
                        j.password.clone()
                    } else {
                        "\u{2022}".repeat(j.password.chars().count())
                    };
                    let t = utf16(&shown);
                    c.clip(tr, |c| c.text(&t, &self.st.field, tr, TEXT));
                    let w = renderer.measure(&t, &self.st.field).min(tr.w);
                    c.fill_rect(Rect::new(tr.x + w + 1.0, f.y + 9.0, 1.5, 18.0), ACCENT);
                }
                let sb = Self::show_button(*r);
                self.pill(
                    c,
                    sb,
                    if j.show { "Hide" } else { "Show" },
                    false,
                    hover == Some(Hit::Show),
                );
                self.pill(
                    c,
                    Self::join_button(*r),
                    "Join",
                    true,
                    hover == Some(Hit::Join),
                );
                self.pill(
                    c,
                    Self::cancel_button(*r),
                    "Cancel",
                    false,
                    hover == Some(Hit::Cancel),
                );
            }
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
