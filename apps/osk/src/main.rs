//! CrowShell On-screen keyboard: types into the window in front with the mouse, a pen or a
//! finger.
//!
//! The keys are those of the keyboard layout of the window in front. Shift, Ctrl, Alt, AltGr
//! and the Windows key are held for the next key (a second click locks them, a third lets
//! go; the Windows key's second click is the key by itself). A key repeats while it is held;
//! the right button types it with Shift.
//!
//! ```text
//! crowshell-osk
//! crowshell-osk --snapshot out.png [pad] [shift]
//! ```
//!
//! Known gaps: Windows drops what is typed into a window with administrator rights, on the
//! lock screen and in UAC's questions (that needs a signed program with UIAccess);
//! Ctrl+Alt+Del can't be pressed; the extra keys of Japanese, Korean and Brazilian keyboards
//! are not there.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod keys;

use std::path::PathBuf;
use std::process::ExitCode;

use crow_render::{Align, Backend, Rect, Renderer, TextStyle, WEIGHT_NORMAL};
use crow_theme::{ACCENT, FAINT, FONT, FONT_ICONS, MUTED, TEXT};
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, Ui, utf16};
use crow_win32::msg::WM_APP;
use crow_win32::typing::{self, Layout, Press, With};
use crow_win32::winevent::{self, EVENT_SYSTEM_FOREGROUND, WinEventHook};
use crow_win32::{Hwnd, PxRect, Win, console, dpi, monitor};

use keys::{Key, Mod, Shape, What};

const CLASS: &str = "CrowShell.Osk";
const SIZE: (f32, f32) = (1000.0, 356.0);
const SMALLEST: (f32, f32) = (520.0, 200.0);
const TITLE_H: f32 = 36.0;

const KEY: u16 = 1;
const FUNCTIONS: Id = (2, 0);
const PAD: Id = (2, 1);

/// Another window came to the front: it may have another layout.
const FRONT: u32 = WM_APP + 70;
const T_REPEAT: usize = 1;
const REPEAT_AFTER: u32 = 420;
const REPEAT_EVERY: u32 = 35;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Held {
    #[default]
    No,
    /// For the next key.
    Once,
    Locked,
}

/// What is held for the next key.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Mods([Held; 5]);

impl Mods {
    fn get(&self, m: Mod) -> Held {
        self.0[m as usize]
    }

    fn on(&self, m: Mod) -> bool {
        self.get(m) != Held::No
    }

    /// A click on one; true: the Windows key by itself was meant.
    fn click(&mut self, m: Mod) -> bool {
        let h = &mut self.0[m as usize];
        *h = match *h {
            Held::No => Held::Once,
            Held::Once if m != Mod::Win => Held::Locked,
            _ => Held::No,
        };
        m == Mod::Win && *h == Held::No
    }

    /// A key was typed.
    fn used(&mut self) {
        for h in &mut self.0 {
            if *h == Held::Once {
                *h = Held::No;
            }
        }
    }

    fn presses(&self) -> Vec<Press> {
        [
            (Mod::Ctrl, Press::CTRL),
            (Mod::Alt, Press::ALT),
            (Mod::AltGr, Press::ALT_GR),
            (Mod::Win, Press::WIN),
            (Mod::Shift, Press::SHIFT),
        ]
        .into_iter()
        .filter(|(m, _)| self.on(*m))
        .map(|(_, p)| p)
        .collect()
    }
}

/// What is kept for the next time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Kept {
    at: Option<PxRect>,
    functions: bool,
    pad: bool,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            at: None,
            functions: true,
            pad: false,
        }
    }
}

impl Kept {
    fn path() -> Option<PathBuf> {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(local.join("CrowShell").join("osk.ini"))
    }

    fn parse(text: &str) -> Self {
        let mut k = Self::default();
        for (name, v) in text.lines().filter_map(|l| l.split_once('=')) {
            let v = v.trim();
            match name.trim() {
                "functions" => k.functions = v == "true",
                "pad" => k.pad = v == "true",
                "at" => {
                    let n: Vec<i32> = v.split(' ').filter_map(|n| n.parse().ok()).collect();
                    if let [left, top, right, bottom] = n[..]
                        && right - left > 100
                        && bottom - top > 60
                    {
                        k.at = Some(PxRect {
                            left,
                            top,
                            right,
                            bottom,
                        });
                    }
                }
                _ => {}
            }
        }
        k
    }

    fn to_text(self) -> String {
        let at = self.at.map_or(String::new(), |r| {
            format!("at = {} {} {} {}\n", r.left, r.top, r.right, r.bottom)
        });
        format!("functions = {}\npad = {}\n{at}", self.functions, self.pad)
    }
}

struct Fonts {
    /// For keys this high.
    height: u32,
    key: TextStyle,
    word: TextStyle,
    corner: TextStyle,
    sign: TextStyle,
}

impl Fonts {
    fn new(r: &Renderer, height: u32) -> crow_render::Result<Self> {
        let h = height as f32;
        let st = |font, size: f32, align| r.text_style(font, size, WEIGHT_NORMAL, align);
        Ok(Self {
            height,
            key: st(FONT, (h * 0.36).clamp(11.0, 30.0), Align::Center)?,
            word: st(FONT, (h * 0.25).clamp(9.0, 18.0), Align::Center)?,
            corner: st(FONT, (h * 0.21).clamp(8.0, 16.0), Align::Trailing)?,
            sign: st(FONT_ICONS, (h * 0.3).clamp(10.0, 24.0), Align::Center)?,
        })
    }
}

struct Window {
    kept: Kept,
    layout: Layout,
    mods: Mods,
    caps: bool,
    keys: Vec<Key>,
    /// The key under the pressed button, and whether Shift goes with it.
    down: Option<(usize, bool)>,
    fonts: Option<Fonts>,
    hook: Option<WinEventHook>,
    /// A check: nothing is typed.
    blind: bool,
}

impl Window {
    fn new(kept: Kept) -> Self {
        Self {
            kept,
            layout: Layout::current(),
            mods: Mods::default(),
            caps: typing::caps_lock(),
            keys: Vec::new(),
            down: None,
            fonts: None,
            hook: None,
            blind: std::env::var_os("CROWSHELL_TEST_MONITOR").is_some(),
        }
    }

    fn shape(&self) -> Shape {
        Shape {
            functions: self.kept.functions,
            pad: self.kept.pad,
            extra: self.layout.extra_key(),
            alt_gr: self.layout.alt_gr(),
        }
    }

    /// Looks which layout types now; whether something changed.
    fn look(&mut self) -> bool {
        let (layout, caps) = (Layout::current(), typing::caps_lock());
        let changed = (layout, caps) != (self.layout, self.caps);
        (self.layout, self.caps) = (layout, caps);
        changed
    }

    fn tap(&self, held: &[Press], key: Option<Press>) {
        if !self.blind {
            typing::tap(held, key);
        }
    }

    /// Key `i` is pressed, or repeats.
    fn press(&mut self, i: usize, shifted: bool, again: bool) {
        let Some(k) = self.keys.get(i).copied() else {
            return;
        };
        let key = match k.what {
            What::Hold(m) => {
                if !again && self.mods.click(m) {
                    self.tap(&[Press::WIN], None);
                }
                return;
            }
            What::Caps if again => return,
            What::Caps => {
                self.caps = !self.caps;
                Press::At(0x3A, false)
            }
            What::Char(scan) => Press::At(scan, false),
            What::Key(p) => p,
        };
        let mut held = self.mods.presses();
        if shifted && !held.contains(&Press::SHIFT) {
            held.push(Press::SHIFT);
        }
        self.tap(&held, Some(key));
    }

    fn let_go(&mut self, cx: &Cx<'_>) -> bool {
        cx.stop(T_REPEAT);
        let Some((i, _)) = self.down.take() else {
            return false;
        };
        let what = self.keys.get(i).map(|k| k.what);
        if !matches!(what, Some(What::Hold(_) | What::Caps)) {
            self.mods.used();
        }
        true
    }

    /// Where the window goes: where it was, or along the bottom of the display in use.
    fn place(&self, win: Win) {
        let seen = |r: &PxRect| {
            monitor::all().iter().any(|(m, _)| {
                let x = (r.left + r.right) / 2;
                m.work.left <= x
                    && x < m.work.right
                    && m.work.top <= r.top
                    && r.top + 20 < m.work.bottom
            })
        };
        if let Some(r) = self.kept.at.filter(seen) {
            return win.set_rect_px(r.left, r.top, r.right, r.bottom);
        }
        let front = crow_win32::hwnd::foreground();
        let Some(m) = front.and_then(monitor::of_window).or_else(monitor::primary) else {
            return;
        };
        let d = win.dpi();
        let (w, h) = (dpi::to_px(SIZE.0, d), dpi::to_px(SIZE.1, d));
        let w = w.min(m.work.width());
        let left = m.work.left + (m.work.width() - w) / 2;
        let top = m.work.bottom - h - dpi::to_px(12.0, d);
        win.set_rect_px(left, top, left + w, top + h);
    }

    fn save(&self) {
        let Some(p) = Kept::path().filter(|_| !self.blind) else {
            return;
        };
        if let Err(e) = std::fs::write(p, self.kept.to_text()) {
            eprintln!("not saved: {e}");
        }
    }

    fn draw_key(&self, ui: &mut Ui<'_, '_>, i: usize, k: Key, r: Rect, f: &Fonts) {
        let id = (KEY, i);
        let held = match k.what {
            What::Hold(m) => self.mods.get(m),
            What::Caps if self.caps => Held::Locked,
            _ => Held::No,
        };
        let pressed = self.down.is_some_and(|d| d.0 == i);
        let kind = if pressed || held == Held::Locked {
            Kind::Toggle(true)
        } else {
            Kind::Normal
        };
        let radius = (r.h * 0.16).clamp(4.0, 9.0);
        ui.plate(r, radius, id, kind);
        if held == Held::Once {
            let edge = r.inset(0.75, 0.75);
            ui.c.stroke_round_rect(edge, radius, ACCENT, 1.5);
        }
        let What::Char(scan) = k.what else {
            let sign = k
                .label
                .starts_with(|c| ('\u{E000}'..'\u{F900}').contains(&c));
            let st = match k.label.chars().count() {
                _ if sign => &f.sign,
                1 => &f.key,
                _ => &f.word,
            };
            return ui.text(k.label, st, r, TEXT);
        };
        if k.label == " " {
            return;
        }
        let with = With {
            shift: self.mods.on(Mod::Shift) || pressed && self.down.is_some_and(|d| d.1),
            alt_gr: self.mods.on(Mod::AltGr),
            caps: self.caps,
        };
        let types = |w: With| self.layout.types(scan, w);
        let Some((now, dead)) = types(with) else {
            return;
        };
        let color = if dead { MUTED } else { TEXT };
        ui.text(&now, &f.key, r, color);
        // In the corners, what it types with Shift and with AltGr.
        let corner = r.inset(r.w * 0.1, r.h * 0.07);
        let h = corner.h * 0.3;
        let other = With {
            shift: !with.shift,
            ..with
        };
        if let Some((t, _)) = types(other).filter(|(t, _)| {
            t.to_lowercase() != now.to_lowercase() && t.to_uppercase() != now.to_uppercase()
        }) {
            let top = Rect::new(corner.x, corner.y, corner.w, h);
            ui.text(&t, &f.corner, top, MUTED);
        }
        let gr = With {
            alt_gr: true,
            shift: false,
            caps: false,
        };
        if !with.alt_gr
            && let Some((t, _)) = types(gr)
        {
            let low = Rect::new(corner.x, corner.bottom() - h, corner.w, h);
            ui.text(&t, &f.corner, low, MUTED);
        }
    }
}

impl App for Window {
    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let name = "On-screen keyboard";
        let t = Rect::new(14.0, 0.0, 220.0, TITLE_H);
        ui.text(name, &st.small, t, MUTED);
        let x = t.x + ui.r.measure(&utf16(name), &st.small) + 14.0;
        let lang = Rect::new(x, 0.0, 120.0, TITLE_H);
        ui.text(&self.layout.language(), &st.small, lang, FAINT);
        let right = w - crow_ui::caption::WIDTH - 10.0;
        let b = Rect::new(right - 44.0, 5.0, 44.0, 26.0);
        ui.button(b, "123", PAD, Kind::Flat(self.kept.pad));
        let b = Rect::new(right - 94.0, 5.0, 44.0, 26.0);
        ui.button(b, "Fn", FUNCTIONS, Kind::Flat(self.kept.functions));

        let area = Rect::new(10.0, TITLE_H, w - 20.0, h - TITLE_H - 8.0);
        let keys = keys::lay_out(area, self.shape());
        let height = keys.first().map_or(0.0, |(_, r)| r.h) as u32;
        if self.fonts.as_ref().is_none_or(|f| f.height != height) {
            self.fonts = Fonts::new(ui.r, height).ok();
        }
        self.keys = keys.iter().map(|k| k.0).collect();
        if let Some(f) = &self.fonts {
            for (i, (k, r)) in keys.into_iter().enumerate() {
                self.draw_key(ui, i, k, r, f);
            }
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Start => {
                let Some(win) = cx.win else { return false };
                self.place(win);
                if !self.blind {
                    winevent::set_notify(win, FRONT);
                    self.hook =
                        WinEventHook::install(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND)
                            .ok();
                }
            }
            Ev::Posted(m) if m.id == FRONT => {
                winevent::drain();
                return self.look();
            }
            Ev::Move { .. } => return self.look(),
            Ev::Down {
                id: Some((KEY, i)),
                button,
                ..
            } if button != Button::Middle => {
                self.look();
                let shifted = button == Button::Right;
                self.down = Some((i, shifted));
                self.press(i, shifted, false);
                let what = self.keys.get(i).map(|k| k.what);
                if !matches!(what, Some(What::Hold(_) | What::Caps)) {
                    cx.timer(T_REPEAT, REPEAT_AFTER);
                }
            }
            Ev::Timer(T_REPEAT) => {
                if let Some((i, shifted)) = self.down {
                    self.press(i, shifted, true);
                    cx.timer(T_REPEAT, REPEAT_EVERY);
                } else {
                    cx.stop(T_REPEAT);
                }
                return false;
            }
            Ev::Up { .. } | Ev::Leave => return self.let_go(cx),
            Ev::Click(PAD) => {
                self.kept.pad = !self.kept.pad;
                self.save();
            }
            Ev::Click(FUNCTIONS) => {
                self.kept.functions = !self.kept.functions;
                self.save();
            }
            Ev::Close => {
                let at = cx.win.and_then(|w| w.hwnd().restored_rect());
                if let Some((r, _)) = at {
                    self.kept.at = Some(r);
                }
                self.save();
                return false;
            }
            Ev::End => {
                self.hook = None;
                return false;
            }
            _ => return false,
        }
        true
    }
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = app::snapshot_arg(&mut args);
    let go = || -> crow_win32::Result<()> {
        if shot.is_none()
            && let Some(h) = Hwnd::find_by_class(CLASS)
        {
            h.restore_behind(); // the one that is open, without the focus
            return Ok(());
        }
        let r = Renderer::new()?;
        if let Some(out) = shot {
            let mut a = Window::new(Kept {
                pad: args.iter().any(|a| a == "pad"),
                ..Default::default()
            });
            a.blind = true;
            a.caps = false;
            if args.iter().any(|a| a == "shift") {
                a.mods.click(Mod::Shift);
                a.mods.click(Mod::Ctrl);
                a.mods.click(Mod::Ctrl);
            }
            return app::snapshot(&out, SIZE, &r, &mut a, |_| ());
        }
        let text = Kept::path().and_then(|p| std::fs::read_to_string(p).ok());
        let a = Window::new(text.map(|t| Kept::parse(&t)).unwrap_or_default());
        let o = app::Options {
            class: CLASS,
            title: "On-screen keyboard".into(),
            size: SIZE,
            min: SMALLEST,
            caption: TITLE_H,
            backend: Backend::Software,
        };
        app::run_aside(o, r, a)
    };
    match go() {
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
    fn modifiers_are_held_for_a_key() {
        let mut m = Mods::default();
        assert!(!m.click(Mod::Shift));
        m.click(Mod::Ctrl);
        m.click(Mod::Ctrl);
        assert_eq!(m.presses(), [Press::CTRL, Press::SHIFT]);
        m.used();
        assert_eq!(m.presses(), [Press::CTRL]); // locked
        m.click(Mod::Ctrl);
        assert!(m.presses().is_empty());
        // The Windows key: for the next key, or by itself.
        assert!(!m.click(Mod::Win));
        assert_eq!(m.presses(), [Press::WIN]);
        assert!(m.click(Mod::Win));
        assert!(m.presses().is_empty());
    }

    #[test]
    fn keeps_its_place() {
        let k = Kept {
            at: Some(PxRect {
                left: -1200,
                top: 700,
                right: -200,
                bottom: 1050,
            }),
            functions: false,
            pad: true,
        };
        assert_eq!(Kept::parse(&k.to_text()), k);
        assert_eq!(Kept::parse("at = 1 2 3 4\nnonsense"), Kept::default());
    }

    #[test]
    fn keys_press_nothing_in_a_check() {
        let r = Renderer::new().unwrap();
        let mut w = Window::new(Kept::default());
        w.blind = true;
        w.caps = false;
        let area = Rect::new(0.0, 0.0, 900.0, 300.0);
        w.keys = keys::lay_out(area, w.shape()).iter().map(|k| k.0).collect();
        let caps = w.keys.iter().position(|k| k.what == What::Caps).unwrap();
        w.press(caps, false, false);
        assert!(w.caps);
        w.press(caps, false, true); // held: once is enough
        assert!(w.caps);
        assert!(Fonts::new(&r, 40).is_ok());
    }
}
