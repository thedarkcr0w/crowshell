//! What else can be on the dock, all of it off until the user wants it (`crow_config::bar`,
//! Settings > Dock): the batteries of mouse, keyboard and headset, the network's speed
//! (`numbers.rs`), how long the PC is on, Caps and Num Lock, a timer to work by, a place to
//! search, names beside the icons. And the menu of the dock's empty part, which switches them.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use crow_config::Settings;
use crow_config::bar::{Card, ClockLook, NameWidth, Spacing};
use crow_peripherals::Info;
use crow_render::{Canvas, Rect};
use crow_ui::menu::Entry;
use crow_win32::{Win, clock, msg};

use crate::App;
use crate::apps;
use crate::batteries;
use crate::dock::{Dock, utf16};
use crate::layout::{Hit, Layout, Parts, Room};
use crate::theme::*;

/// The focus timer's next minute.
pub const TIMER_FOCUS: usize = 40;
/// One-shot: Windows knows by now whether Caps Lock is on.
pub const TIMER_LOCKS: usize = 41;
const LOCKS_MS: u32 = 60;

/// How many devices the battery card has room for.
const DEVICES: usize = 5;
const DEVICE_GLYPH_W: f32 = 20.0;
const DEVICE_GAP: f32 = 10.0;
const BOLT_W: f32 = 11.0;
const ROW_H: f32 = 17.0;
const SEARCH_W: f32 = 148.0;

/// The menu's entries: `MENU + index` into [`SWITCHES`], and then these.
const MENU: usize = 7000;
const NAMES: usize = 7050;
const DOCK_SETTINGS: usize = 7060;
const MENU_END: usize = 7100;

/// What the cards show, when they do.
#[derive(Default)]
pub struct More {
    /// Every device with a battery that answered, and the time it did.
    pub batteries: Vec<Info>,
    pub read_at: Vec<u16>,
    /// When the batteries were asked last.
    pub asked: Option<Instant>,
    uptime: String,
    /// Caps Lock, Num Lock.
    locks: (bool, bool),
    /// The focus timer: when it is over, and after how many minutes that is.
    focus: Option<(Instant, u8)>,
    /// The programs that use the microphone or the camera.
    pub in_use: crate::in_use::InUse,
}

/// Something the menu switches.
struct Switch {
    label: &'static str,
    get: fn(&Settings) -> bool,
    set: fn(&mut Settings, bool),
}

const SWITCHES: [Switch; 15] = [
    Switch {
        label: "PC info",
        get: |s| s.pc_info,
        set: |s, on| s.pc_info = on,
    },
    Switch {
        label: "Network speed",
        get: |s| s.bar.cards.shows(Card::Speed),
        set: |s, on| s.bar.cards.show(Card::Speed, on),
    },
    Switch {
        label: "Battery levels",
        get: |s| s.bar.cards.shows(Card::Batteries),
        set: |s, on| s.bar.cards.show(Card::Batteries, on),
    },
    Switch {
        label: "Time since the start",
        get: |s| s.bar.cards.shows(Card::Uptime),
        set: |s, on| s.bar.cards.show(Card::Uptime, on),
    },
    Switch {
        label: "Caps Lock and Num Lock",
        get: |s| s.bar.cards.shows(Card::Locks),
        set: |s, on| s.bar.cards.show(Card::Locks, on),
    },
    Switch {
        label: "Focus timer",
        get: |s| s.bar.cards.shows(Card::Focus),
        set: |s, on| s.bar.cards.show(Card::Focus, on),
    },
    Switch {
        label: "Microphone and camera in use",
        get: |s| s.bar.cards.shows(Card::InUse),
        set: |s, on| s.bar.cards.show(Card::InUse, on),
    },
    Switch {
        label: "Search",
        get: |s| s.bar.search,
        set: |s, on| s.bar.search = on,
    },
    Switch {
        label: "What's playing",
        get: |s| s.bar.cards.shows(Card::Media),
        set: |s, on| s.bar.cards.show(Card::Media, on),
    },
    Switch {
        label: "Network",
        get: |s| s.bar.network_icon && s.bar.cards.shows(Card::Status),
        set: |s, on| icons(s, Some(on), None),
    },
    Switch {
        label: "Volume",
        get: |s| s.bar.volume_icon && s.bar.cards.shows(Card::Status),
        set: |s, on| icons(s, None, Some(on)),
    },
    Switch {
        label: "HDR switch",
        get: |s| s.bar.cards.shows(Card::Hdr),
        set: |s, on| s.bar.cards.show(Card::Hdr, on),
    },
    Switch {
        label: "Date",
        get: |s| s.bar.cards.shows(Card::Date),
        set: |s, on| s.bar.cards.show(Card::Date, on),
    },
    Switch {
        label: "Seconds on the clock",
        get: |s| s.seconds,
        set: |s, on| s.seconds = on,
    },
    Switch {
        label: "Show desktop button",
        get: |s| s.show_desktop,
        set: |s, on| s.show_desktop = on,
    },
];

/// Switches one of the two on the network and volume card, which goes with both of them.
fn icons(s: &mut Settings, network: Option<bool>, volume: Option<bool>) {
    let was = s.bar.cards.shows(Card::Status);
    s.bar.network_icon = network.unwrap_or(was && s.bar.network_icon);
    s.bar.volume_icon = volume.unwrap_or(was && s.bar.volume_icon);
    let any = s.bar.network_icon || s.bar.volume_icon;
    s.bar.cards.show(Card::Status, any);
}

/// "Microsoft® Edge™" as people say it.
fn plain_name(name: &[u16]) -> Cow<'_, [u16]> {
    let odd = |c: &u16| matches!(*c, 0x00AE | 0x2122 | 0x00A9); // ® ™ ©
    match name.iter().any(odd) {
        true => Cow::Owned(name.iter().copied().filter(|c| !odd(c)).collect()),
        false => Cow::Borrowed(name),
    }
}

/// "3 d 4 h", "4 h 12 m", "12 min".
fn since(ms: u64) -> String {
    let minutes = ms / 60_000;
    let (d, h, m) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (d, h) {
        (0, 0) => format!("{m} min"),
        (0, _) => format!("{h} h {m} m"),
        _ => format!("{d} d {h} h"),
    }
}

/// How many whole minutes are left, the one that has begun included.
fn minutes_left(d: Duration) -> u64 {
    d.as_millis().div_ceil(60_000) as u64
}

impl Dock {
    /// How it looks, by the settings.
    pub fn look(&mut self, s: &Settings) {
        self.labels = s.labels;
        self.desktop_strip = s.show_desktop;
        self.apps.combine = s.combine;
        self.seconds = s.shows_seconds();
        self.zones = s.zones.clone();
        self.bar = s.bar.clone();
    }

    /// What is written beside an app's icon: the title of its window, or its name when it
    /// has several; or always its name.
    pub fn label<'a>(&'a self, app: &'a apps::App) -> Cow<'a, [u16]> {
        let name = || plain_name(&app.name);
        if self.bar.app_names {
            return name();
        }
        match app.windows.as_slice() {
            [one] => {
                let entry = self.list.entries.iter().find(|e| e.hwnd == *one);
                entry.map_or_else(name, |e| Cow::Borrowed(&e.title[..]))
            }
            _ => name(),
        }
    }

    /// Whether something is written beside this app's icon.
    pub fn labelled(&self, app: &apps::App, upright: bool) -> bool {
        self.labels && !upright && (!app.windows.is_empty() || self.bar.pinned_names)
    }

    /// How long that may get.
    pub fn label_max(&self) -> f32 {
        match self.bar.name_width {
            NameWidth::Short => 116.0,
            NameWidth::Medium => 176.0,
            NameWidth::Long => 260.0,
        }
    }

    /// The devices whose batteries are shown.
    fn devices(&self) -> impl Iterator<Item = &Info> {
        let wanted = |i: &&Info| {
            i.battery.is_some()
                && !self.bar.battery_hidden.contains(&i.name)
                && (!self.bar.battery_low || batteries::low(i) > 0)
        };
        self.more.batteries.iter().filter(wanted).take(DEVICES)
    }

    /// Adds what the user wants besides the usual, and takes away what not.
    pub fn more_parts(&self, p: &mut Parts, room: Room) {
        let (bar, st, r, up) = (&self.bar, &self.styles, &self.renderer, room.upright);
        let there = |c| bar.card(c, room.other);
        p.order = bar.cards.order().collect();
        p.apart = match bar.spacing {
            Spacing::Close => 0.0,
            Spacing::Normal => 4.0,
            Spacing::Wide => 10.0,
        };
        let pinned = self.apps.items.iter().take_while(|a| a.pinned).count();
        p.split = Some(pinned).filter(|n| bar.split && *n > 0 && *n < self.apps.items.len());
        p.no_start = !bar.start;
        p.no_tray = !there(Card::Tray);
        if !there(Card::Icons) {
            p.tray_icons = 0;
        }
        p.language &= there(Card::Language);
        if bar.search {
            p.search = if up { TILE } else { SEARCH_W };
        }
        if !there(Card::Media) {
            p.media = 0.0;
        } else if bar.media_buttons && p.media > 0.0 {
            p.media_buttons = true;
            p.media += if up {
                24.0
            } else {
                2.0 * crate::layout::MEDIA_BUTTON
            };
        }
        if !there(Card::Status) || !(bar.network_icon || bar.volume_icon) {
            p.volume = 0.0;
        } else if !up && !bar.network_icon {
            p.volume -= crate::layout::NETWORK_W - 8.0;
        } else if !up && !bar.volume_icon {
            p.volume = crate::layout::NETWORK_W + 4.0;
        }
        (p.no_network, p.no_volume) = (!bar.network_icon, !bar.volume_icon);
        if !there(Card::Hdr) {
            p.hdr = None;
        }
        if !there(Card::Date) {
            p.date = 0.0;
        }
        if !there(Card::Clock) {
            p.clock = 0.0;
        } else if !up && bar.clock_look != ClockLook::Both {
            let mut w = self.time_width() + 24.0;
            if bar.clock_look == ClockLook::Line {
                w += 10.0 + r.measure(&self.cal.date, &st.clock_date);
            }
            p.clock = w.max(64.0).ceil();
        }
        let of = |text: &str, style| r.measure(&utf16(text), style);
        for card in bar.cards.order().filter(|c| c.extra() && there(*c)) {
            let len = match card {
                Card::Speed => self.speed_len(up),
                Card::Batteries => match self.devices().count() {
                    0 => 0.0,
                    n if up => n as f32 * ROW_H + 6.0,
                    n => {
                        let text: f32 = self.devices().map(|d| self.percent_w(d)).sum();
                        let n = n as f32;
                        12.0 + n * DEVICE_GLYPH_W + text + (n - 1.0) * DEVICE_GAP + 12.0
                    }
                },
                Card::Uptime if up => TILE,
                Card::Uptime => of("888 d 22 h", &st.card_title) + 20.0,
                Card::Locks => TILE + 4.0,
                Card::Focus if up => TILE,
                Card::InUse => self.in_use_len(up),
                Card::Focus => 30.0 + of("120 min", &st.card_value) + 12.0,
                _ => 0.0,
            };
            p.extra.push((card, len.ceil()));
        }
    }

    /// The room for how full a battery is.
    fn percent_w(&self, d: &Info) -> f32 {
        let Some(b) = d.battery else { return 0.0 };
        let text = utf16(&format!("{}%", b.percent));
        let bolt = if b.charging { BOLT_W } else { 0.0 };
        self.renderer.measure(&text, &self.styles.card_value) + bolt
    }

    /// The color of a card.
    fn lit(&self, hit: Hit) -> crow_render::Color {
        if self.hover != Some(hit) {
            CARD
        } else if self.pressed == Some(hit) {
            CARD_PRESSED
        } else {
            CARD_HOVER
        }
    }

    /// Draws all of it.
    pub fn draw_more(
        &self,
        c: &mut Canvas<'_>,
        l: &Layout,
        origin: (f32, f32),
        shows: impl Fn(&Rect) -> bool,
    ) {
        let st = &self.styles;
        let at = |r: &Rect| r.offset(origin.0, origin.1);
        if let Some(line) = &l.split {
            c.fill_rect(at(line), BORDER);
        }
        if l.search.w > 0.0 && shows(&l.search) {
            let r = at(&l.search);
            c.fill_round_rect(r, CARD_RADIUS, self.lit(Hit::Search));
            let icon = match l.upright {
                true => r,
                false => Rect::new(r.x + 9.0, r.y, 22.0, r.h),
            };
            c.text(&utf16("\u{E721}"), &st.glyph, icon, MUTED);
            if !l.upright {
                let text = Rect::new(
                    icon.right() + 8.0,
                    r.y,
                    r.right() - icon.right() - 16.0,
                    r.h,
                );
                c.text(&utf16("Search"), &st.label, text, MUTED);
            }
        }
        if let Some(buttons) = l.media_buttons.filter(|b| shows(&b[0]) || shows(&b[1])) {
            let both = [("\u{E892}", Hit::MediaBack), ("\u{E893}", Hit::MediaNext)];
            for (r, (glyph, hit)) in buttons.iter().zip(both) {
                let r = at(r);
                let over = self.hover == Some(hit);
                if over {
                    c.fill_round_rect(r.inset(0.0, 4.0), 8.0, CARD_HOVER);
                }
                let color = if over { TEXT } else { MUTED };
                c.text(&utf16(glyph), &st.glyph_small, r, color);
            }
        }
        for (card, r) in l.extra.iter().filter(|(_, r)| shows(r)) {
            let r = at(r);
            c.fill_round_rect(r, CARD_RADIUS, self.lit(Hit::Extra(*card)));
            match card {
                Card::Speed => self.draw_speed(c, r, l.upright),
                Card::Batteries => self.draw_batteries(c, r, l.upright),
                Card::Uptime if l.upright => {
                    // In two lines: "3 d", "4 h".
                    let up = &self.more.uptime;
                    let parts: Vec<&str> = up.splitn(3, ' ').collect();
                    let (top, rest) = match parts[..] {
                        [a, b, rest] => (format!("{a} {b}"), rest.to_string()),
                        _ => (up.clone(), "up".into()),
                    };
                    self.two_lines(c, r, &top, &rest);
                }
                Card::Uptime => self.two_lines(c, r, &self.more.uptime, "since start"),
                Card::Locks => self.draw_locks(c, r),
                Card::Focus => self.draw_focus(c, r, l.upright),
                Card::InUse => self.draw_in_use(c, r, l.upright),
                _ => {}
            }
        }
    }

    fn two_lines(&self, c: &mut Canvas<'_>, r: Rect, top: &str, under: &str) {
        let st = &self.styles;
        let line = |dy: f32, h: f32| Rect::new(r.x, r.y + dy, r.w, h);
        c.text(&utf16(top), &st.time, line(3.0, 18.0), TEXT);
        c.text(&utf16(under), &st.date, line(19.0, 15.0), MUTED);
    }

    fn draw_batteries(&self, c: &mut Canvas<'_>, r: Rect, upright: bool) {
        let st = &self.styles;
        let mut x = r.x + 12.0;
        for (i, d) in self.devices().enumerate() {
            let Some(b) = d.battery else { continue };
            let color = match (b.charging, batteries::low(d)) {
                (true, _) => GREEN,
                (_, 2) => RED,
                (_, 1) => AMBER,
                _ => TEXT,
            };
            let glyph = utf16(batteries::glyph(d.kind));
            let icon = if color == TEXT { MUTED } else { color };
            let text = utf16(&format!("{}%", b.percent));
            if upright {
                let y = r.y + 3.0 + i as f32 * ROW_H;
                let row = Rect::new(r.x + 7.0, y, r.w - 14.0, ROW_H);
                let left = Rect::new(row.x, row.y, 14.0, row.h);
                c.text(&glyph, &st.glyph_tiny, left, icon);
                c.text(&text, &st.mini_value, row, color);
                continue;
            }
            let left = Rect::new(x - 2.0, r.y, 16.0, r.h);
            c.text(&glyph, &st.glyph_small, left, icon);
            x += DEVICE_GLYPH_W;
            let w = self.percent_w(d);
            let mut at = Rect::new(x, r.y, w + 2.0, r.h);
            if b.charging {
                let bolt = Rect::new(x - 2.0, r.y, BOLT_W, r.h);
                c.text(&utf16("\u{E945}"), &st.arrow, bolt, GREEN);
                at = Rect::new(x + BOLT_W, r.y, w + 2.0 - BOLT_W, r.h);
            }
            c.text(&text, &st.card_value, at, color);
            x += w + DEVICE_GAP;
        }
    }

    fn draw_locks(&self, c: &mut Canvas<'_>, r: Rect) {
        let (caps, num) = self.more.locks;
        let half = Rect::new(r.x + 4.0, r.y + 4.0, r.w - 8.0, (r.h - 11.0) / 2.0);
        let rows = [
            (half, "Caps", caps),
            (half.offset(0.0, half.h + 3.0), "Num", num),
        ];
        for (at, name, on) in rows {
            if on {
                c.fill_round_rect(at, half.h / 2.0, ACCENT.with_alpha(0.8));
            }
            let color = if on { TEXT } else { FAINT };
            c.text(&utf16(name), &self.styles.badge, at, color);
        }
    }

    /// The focus timer's minutes left, and how much of it is over, 0 to 1.
    fn focus(&self) -> Option<(u64, f32)> {
        let (end, minutes) = self.more.focus?;
        let left = end.saturating_duration_since(Instant::now());
        let all = f32::from(minutes) * 60.0;
        Some((minutes_left(left), 1.0 - left.as_secs_f32() / all))
    }

    fn draw_focus(&self, c: &mut Canvas<'_>, r: Rect, upright: bool) {
        let st = &self.styles;
        let (text, color) = match self.focus() {
            Some((n, _)) => (n.to_string(), TEXT),
            None => (self.bar.focus_minutes.to_string(), MUTED),
        };
        let icon = if color == TEXT { ACCENT } else { MUTED };
        if upright {
            let top = Rect::new(r.x, r.y + 3.0, r.w, 16.0);
            c.text(&utf16("\u{E916}"), &st.glyph_small, top, icon);
            let under = Rect::new(r.x, r.y + 18.0, r.w, 16.0);
            c.text(&utf16(&format!("{text} min")), &st.date, under, color);
        } else {
            let left = Rect::new(r.x + 8.0, r.y, 18.0, r.h);
            c.text(&utf16("\u{E916}"), &st.glyph_small, left, icon);
            let at = Rect::new(r.x + 31.0, r.y, r.w - 34.0, r.h);
            c.text(&utf16(&format!("{text} min")), &st.card_value, at, color);
        }
        if let Some((_, over)) = self.focus() {
            let bar = Rect::new(r.x + 12.0, r.bottom() - 4.0, r.w - 24.0, 2.0);
            c.fill_round_rect(bar, 1.0, BORDER);
            let full = Rect::new(bar.x, bar.y, bar.w * over.clamp(0.0, 1.0), bar.h);
            c.fill_round_rect(full, 1.0, ACCENT);
        }
    }

    pub fn extra_tooltip(&self, card: Card) -> Option<String> {
        Some(match card {
            Card::Speed => self.speed_tooltip(),
            Card::Batteries => {
                let at = String::from_utf16_lossy(&self.more.read_at);
                let mut s = format!("Batteries at {at}");
                for d in self.devices() {
                    let Some(b) = d.battery else { continue };
                    let about = if b.roughly { "about " } else { "" };
                    let charging = if b.charging { ", charging" } else { "" };
                    s.push_str(&format!("\n{}  {about}{}%{charging}", d.name, b.percent));
                }
                s
            }
            Card::Uptime => format!("This PC is on for {}", self.more.uptime),
            Card::InUse => self.in_use_tooltip(),
            Card::Locks => {
                let of = |on| if on { "on" } else { "off" };
                let (caps, num) = self.more.locks;
                format!("Caps Lock is {}, Num Lock is {}", of(caps), of(num))
            }
            Card::Focus => match self.focus() {
                Some((1, _)) => "One more minute  ·  click to stop".into(),
                Some((n, _)) => format!("{n} minutes left  ·  click to stop"),
                None => format!(
                    "Focus timer  ·  click to start {} minutes",
                    self.bar.focus_minutes
                ),
            },
            _ => return None,
        })
    }
}

impl App {
    fn shows(&self, card: Card) -> bool {
        self.settings.bar.cards.shows(card)
    }

    /// Starts and stops what the cards need, by the settings.
    pub(crate) fn apply_bar(&mut self, win: Win) {
        self.apply_numbers(win);
        crow_win32::winkey::set_lock_keys(self.shows(Card::Locks));
        self.look_at_locks(win);
        self.count_uptime();
        if !self.shows(Card::Focus) && self.dock.more.focus.take().is_some() {
            win.kill_timer(TIMER_FOCUS);
        }
        if !self.shows(Card::InUse) || self.measure.is_some() {
            self.in_use = None;
            self.dock.more.in_use = Default::default();
        } else if self.in_use.is_none() {
            self.in_use = crate::in_use::Watch::start(win)
                .inspect_err(|e| eprintln!("who uses the microphone isn't known: {e}"))
                .ok();
        }
        if !self.shows_batteries() {
            self.dock.more.batteries.clear();
            self.dock.more.asked = None;
        } else if self.dock.more.asked.is_none() {
            self.ask_batteries_soon(win, 500);
        }
    }

    /// Changes the settings, as Settings would.
    pub(crate) fn change_settings(&mut self, win: Win, f: impl FnOnce(&mut Settings)) {
        let mut s = Settings::load(); // others save them too
        f(&mut s);
        match s.save() {
            Ok(()) => self.on_settings_changed(win),
            Err(e) => eprintln!("settings not saved: {e}"),
        }
    }

    /// What a card shows changed: the dock is drawn anew, in another size if need be.
    fn card_changed(&mut self, win: Win, len: f32, card: Card) {
        if self.layout(win).len != len {
            self.place(win);
        } else {
            self.request_frame(win);
        }
        if self.dock.hover == Some(Hit::Extra(card)) {
            self.tip_for = None;
            self.update_tooltip(win);
        }
    }

    // --- Batteries -------------------------------------------------------------------------

    pub(crate) fn shows_batteries(&self) -> bool {
        self.shows(Card::Batteries)
    }

    /// Has the batteries read after `ms`, but not all the time.
    fn ask_batteries_soon(&mut self, win: Win, ms: u32) {
        const APART_MS: u32 = 20_000;
        let passed = (self.dock.more.asked).map_or(APART_MS, |t| t.elapsed().as_millis() as u32);
        let wait = ms.max(APART_MS.saturating_sub(passed));
        if self.measure.is_none() {
            win.set_timer(batteries::TIMER, wait);
        }
    }

    /// A device came or went.
    pub(crate) fn batteries_may_differ(&mut self, win: Win) {
        if self.shows_batteries() {
            self.ask_batteries_soon(win, 4_000);
        }
    }

    /// The batteries were read.
    pub(crate) fn show_batteries(&mut self, win: Win, all: &[Info]) {
        if !self.shows_batteries() {
            return;
        }
        let len = self.layout(win).len;
        let more = &mut self.dock.more;
        more.read_at = clock::now().time_short();
        let same = |(a, b): (&Info, &Info)| a.name == b.name && a.battery == b.battery;
        if more.batteries.len() == all.len() && more.batteries.iter().zip(all).all(same) {
            return;
        }
        more.batteries = all.to_vec();
        self.card_changed(win, len, Card::Batteries);
    }

    /// Others use the microphone or the camera now.
    pub(crate) fn in_use_changed(&mut self, win: Win) {
        let Some(now) = self.in_use.as_ref().map(|w| w.now()) else {
            return;
        };
        let len = self.layout(win).len;
        self.dock.more.in_use = now;
        self.card_changed(win, len, Card::InUse);
    }

    // --- The others ------------------------------------------------------------------------

    fn count_uptime(&mut self) {
        self.dock.more.uptime = match self.shows(Card::Uptime) {
            true => since(crow_win32::procs::uptime_ms()),
            false => String::new(),
        };
    }

    /// A minute has passed.
    pub(crate) fn minute_passed(&mut self, win: Win) {
        if self.shows(Card::Uptime) {
            let before = std::mem::take(&mut self.dock.more.uptime);
            self.count_uptime();
            if self.dock.more.uptime != before {
                self.request_frame(win);
            }
        }
        // In case a key was pressed where nobody heard it.
        self.look_at_locks(win);
    }

    /// Caps Lock or Num Lock was pressed: Windows may not have counted it yet.
    pub(crate) fn lock_key(&mut self, win: Win) {
        win.set_timer(TIMER_LOCKS, LOCKS_MS);
    }

    pub(crate) fn look_at_locks(&mut self, win: Win) {
        win.kill_timer(TIMER_LOCKS);
        if !self.shows(Card::Locks) {
            return;
        }
        let now = (msg::key_on(msg::CAPS_LOCK), msg::key_on(msg::NUM_LOCK));
        if now != self.dock.more.locks {
            self.dock.more.locks = now;
            let len = self.layout(win).len;
            self.card_changed(win, len, Card::Locks);
        }
    }

    fn toggle_focus(&mut self, win: Win) {
        let more = &mut self.dock.more;
        if more.focus.take().is_some() {
            win.kill_timer(TIMER_FOCUS);
        } else {
            let minutes = self.dock.bar.focus_minutes;
            let end = Instant::now() + Duration::from_secs(60 * u64::from(minutes));
            more.focus = Some((end, minutes));
            win.set_timer(TIMER_FOCUS, 60_000);
        }
        self.request_frame(win);
    }

    /// A minute of the focus timer is over.
    pub(crate) fn focus_tick(&mut self, win: Win) {
        win.kill_timer(TIMER_FOCUS);
        let Some((end, minutes)) = self.dock.more.focus else {
            return;
        };
        let left = end.saturating_duration_since(Instant::now());
        if left < Duration::from_millis(500) {
            self.dock.more.focus = None;
            let text = match minutes {
                1 => "A minute is over.".to_string(),
                n => format!("{n} minutes are over."),
            };
            self.device_banner(win, "Focus timer", "Time for a break".into(), text, None);
        } else {
            // Until the next whole minute.
            let ms = (left.as_millis() as u64 - 1) % 60_000 + 1;
            win.set_timer(TIMER_FOCUS, ms as u32);
        }
        let len = self.layout(win).len;
        self.card_changed(win, len, Card::Focus);
    }

    /// A click on something here; false when it isn't from here.
    pub(crate) fn click_more(&mut self, win: Win, hit: Hit) -> bool {
        let start = |target: &str| {
            if let Err(e) = crate::open_companion_args(target, "ms-settings:") {
                crate::failed(target, &e);
            }
        };
        match hit {
            Hit::Search => self.toggle_launcher(win),
            Hit::MediaBack | Hit::MediaNext => {
                if let Some(m) = &self.media {
                    match hit == Hit::MediaBack {
                        true => m.previous(),
                        false => m.next(),
                    }
                }
            }
            Hit::Extra(Card::Speed) => start("crowshell-settings.exe network"),
            Hit::Extra(Card::Batteries) => start("crowshell-settings.exe mouse"),
            Hit::Extra(Card::Uptime) => start("crowshell-tasks.exe"),
            Hit::Extra(Card::Focus) => self.toggle_focus(win),
            Hit::Extra(Card::InUse) => start("crowshell-settings.exe app-permissions"),
            Hit::Extra(_) => {}
            _ => return false,
        }
        true
    }

    // --- The menu --------------------------------------------------------------------------

    /// The menu of the dock's empty part and of cards without one, at a point of the bar.
    pub(crate) fn dock_menu(&mut self, win: Win, (x, y): (f32, f32)) {
        self.forget_window_menu();
        let entries = menu(&self.settings, self.arrange_entries());
        self.open_menu(win, Rect::new(x, y, 0.0, 0.0), entries);
    }

    /// Something of [`Self::dock_menu`] was picked; false when it is another menu's.
    pub(crate) fn dock_menu_pick(&mut self, win: Win, id: usize) -> bool {
        match id {
            DOCK_SETTINGS => {
                let dock = "crowshell-settings.exe dock";
                if let Err(e) = crate::open_companion_args(dock, "ms-settings:") {
                    crate::failed(dock, &e);
                }
            }
            NAMES.. if id < NAMES + 3 => self.change_settings(win, |s| {
                s.labels = id != NAMES;
                if s.labels {
                    s.bar.app_names = id == NAMES + 1;
                }
            }),
            MENU..MENU_END => {
                let Some(w) = SWITCHES.get(id - MENU) else {
                    return true;
                };
                self.change_settings(win, |s| {
                    let on = (w.get)(s);
                    (w.set)(s, !on);
                });
            }
            _ => return false,
        }
        true
    }
}

/// The menu of the dock's empty part; `windows` arrange the windows (`cascade`).
pub fn menu(s: &Settings, windows: Vec<Entry>) -> Vec<Entry> {
    let check = |id, label: &str, checked| Entry::Rich {
        id,
        glyph: '\0',
        picture: None,
        label: label.into(),
        checked,
        enabled: true,
    };
    let show = SWITCHES.iter().enumerate();
    let show = show.map(|(i, w)| check(MENU + i, w.label, (w.get)(s)));
    let names = [
        ("Icons only", !s.labels),
        ("App names", s.labels && s.bar.app_names),
        ("Window titles", s.labels && !s.bar.app_names),
    ];
    let names = names.into_iter().enumerate();
    let names = names.map(|(i, (label, on))| check(NAMES + i, label, on));
    let item = |id, glyph, label: &str| Entry::Item {
        id,
        glyph,
        label: label.into(),
        danger: id == crate::MI_QUIT,
    };
    let sub = |glyph, label: &str, entries| Entry::Sub {
        glyph,
        picture: None,
        label: label.into(),
        entries,
    };
    let mut entries = vec![
        Entry::Header("Dock".into()),
        sub('\u{E7B3}', "Show", show.collect()),
        sub('\u{E8D2}', "Beside the icons", names.collect()),
        Entry::Separator,
    ];
    entries.extend(windows);
    entries.extend([
        Entry::Separator,
        item(crate::MI_TASKS, '\u{E9D9}', "Tasks"),
        item(DOCK_SETTINGS, '\u{E713}', "Dock settings"),
    ]);
    // The clock's menu has it, where there is one.
    if !s.bar.cards.shows(Card::Clock) {
        entries.push(Entry::Separator);
        entries.push(item(crate::MI_QUIT, '\u{E711}', "Quit CrowShell"));
    }
    entries
}

/// Made-up things, for a picture.
pub fn demo(dock: &mut Dock) {
    use crow_peripherals::{Battery, Kind};
    let one = |name: &str, kind, percent, charging| Info {
        name: name.into(),
        kind,
        battery: Some(Battery {
            percent,
            roughly: false,
            charging,
        }),
        ..Default::default()
    };
    let more = &mut dock.more;
    more.batteries = vec![
        one("MCHOSE A7", Kind::Mouse, 82, false),
        one("MCHOSE Ace 68", Kind::Keyboard, 100, true),
        one("Arctis Nova Pro", Kind::Headset, 14, false),
    ];
    more.read_at = clock::now().time_short();
    more.uptime = since(crow_win32::procs::uptime_ms());
    more.in_use.microphone = vec!["Discord".into()];
    more.in_use.camera = vec!["OBS Studio".into()];
    more.locks = (true, false);
    let end = Instant::now() + Duration::from_secs(60 * 16 + 30);
    more.focus = Some((end, 25));
    dock.media = Some(crow_win32::media::NowPlaying {
        title: "Weightless".into(),
        artist: "Marconi Union".into(),
        playing: true,
        ..Default::default()
    });
    crate::numbers::demo(dock);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain() {
        let name = |s: &str| String::from_utf16_lossy(&plain_name(&utf16(s)));
        assert_eq!(name("Microsoft® Edge™"), "Microsoft Edge");
        assert_eq!(name("Brave Browser"), "Brave Browser");
    }

    #[test]
    fn times_are_short() {
        let minute = 60_000;
        assert_eq!(since(0), "0 min");
        assert_eq!(since(59 * minute), "59 min");
        assert_eq!(since(252 * minute), "4 h 12 m");
        assert_eq!(since((3 * 1440 + 4 * 60 + 5) * minute), "3 d 4 h");
        assert_eq!(minutes_left(Duration::from_secs(60)), 1);
        assert_eq!(minutes_left(Duration::from_millis(60_001)), 2);
        assert_eq!(minutes_left(Duration::ZERO), 0);
    }

    #[test]
    fn every_switch_goes_both_ways() {
        for w in &SWITCHES {
            let mut s = Settings::default();
            let was = (w.get)(&s);
            (w.set)(&mut s, !was);
            assert_eq!((w.get)(&s), !was, "{}", w.label);
            (w.set)(&mut s, was);
            assert_eq!(s, Settings::default(), "{}", w.label);
        }
        // With both its halves the card goes, and one of them brings it back alone.
        let mut s = Settings::default();
        icons(&mut s, Some(false), None);
        icons(&mut s, None, Some(false));
        assert!(!s.bar.cards.shows(Card::Status));
        icons(&mut s, None, Some(true));
        assert!(s.bar.cards.shows(Card::Status) && s.bar.volume_icon && !s.bar.network_icon);
    }

    #[test]
    fn extras_take_room_only_when_wanted() {
        let mut d = Dock::new().unwrap();
        let room = Room {
            len: 3000.0,
            ..Default::default()
        };
        let usual = d.layout(room, Some(false));
        assert!(usual.extra.is_empty());
        let more = |d: &Dock| d.layout(room, Some(false));
        demo(&mut d);
        d.media = None;
        (d.pc, d.pc_temp) = (None, None);
        assert_eq!(more(&d), usual);
        for card in Card::ALL.iter().filter(|c| c.extra()) {
            d.bar.cards.show(*card, true);
            let l = more(&d);
            let there = l.extra.iter().find(|e| e.0 == *card).expect("a card");
            assert!(there.1.w > 10.0 && l.len > usual.len, "{card:?}");
            let other = Room {
                other: true,
                ..room
            };
            assert_eq!(d.layout(other, Some(false)), usual);
            d.bar.cards.show(*card, false);
        }
        // Nobody answers: no card.
        d.bar.cards.show(Card::Batteries, true);
        d.more.batteries.clear();
        assert!(more(&d).extra.is_empty());
    }
}
