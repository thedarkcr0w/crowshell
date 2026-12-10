//! CrowShell Magnifier: makes the screen larger around the pointer, all of it or through a
//! lens, and filters the screen's colors.
//!
//! Started plainly it opens its window, where it is set; `--in` (Win+Plus, by the dock)
//! enlarges without one. What enlarges is a process of its own ([`engine`]), which ends when
//! it is turned off.
//!
//! ```text
//! crowshell-magnifier               # its window
//! crowshell-magnifier --in          # larger; also --out, --off
//! crowshell-magnifier --colors      # the color filter, as Settings' Accessibility page set it
//! crowshell-magnifier --snapshot out.png
//! ```
//!
//! Known gaps: touch and pen hit what was there before it was enlarged; the lock screen and
//! UAC's questions are not enlarged (both need a signed program with UIAccess).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod engine;

use std::process::ExitCode;

use crow_config::magnifier::{Filter, MOST, Magnifier, STEPS};
use crow_render::{Align, Backend, Color, Rect, Renderer, TextStyle, WEIGHT_SEMIBOLD};
use crow_theme::{AMBER, FONT_DISPLAY, MUTED, TEXT};
use crow_ui::app::{self, App, Cx, Ev, Id, Kind, Ui};
use crow_win32::magnify::{self, Command};
use crow_win32::{Hwnd, console, dpi};

pub const CLASS: &str = "CrowShell.Magnifier";
const SIZE: (f32, f32) = (500.0, 552.0);
const TITLE_H: f32 = 44.0;
const PAD: f32 = 22.0;

const SMALLER: Id = (1, 0);
const LARGER: Id = (1, 1);
const POWER: Id = (1, 2);
const VIEW: u16 = 2;
const SHAPE: u16 = 3;
const LENS_SIZE: u16 = 4;
const FOLLOW: u16 = 5;
const STEP: u16 = 6;
const SWITCH: u16 = 7;
const FILTER: u16 = 8;
const STRENGTH: u16 = 9;

const LENSES: [(&str, u32); 4] = [("S", 10), ("M", 40), ("L", 70), ("XL", 100)];
const STRENGTHS: [u32; 4] = [25, 50, 75, 100];

struct Window {
    s: Magnifier,
    /// Percent; 100: not enlarged.
    now: u32,
    big: TextStyle,
    state: u32,
    note: Option<String>,
}

impl Window {
    fn new(r: &Renderer, s: Magnifier) -> crow_win32::Result<Self> {
        Ok(Self {
            s,
            now: 100,
            big: r.text_style(FONT_DISPLAY, 40.0, WEIGHT_SEMIBOLD, Align::Center)?,
            state: crow_win32::msg::register(engine::STATE),
            note: None,
        })
    }

    /// Tells what enlarges, which is started when there is none yet.
    fn tell(&mut self, c: Command, argument: &str) {
        if magnify::tell(c) {
            return;
        }
        let exe = std::env::current_exe().unwrap_or_default();
        if let Err(e) = crow_win32::shell::run(&exe.to_string_lossy(), argument) {
            self.note = Some(format!("It didn't start: {}", e.message()));
        }
    }

    fn save(&mut self) {
        if let Err(e) = self.s.save() {
            self.note = Some(format!("Not saved: {e}"));
        }
    }

    fn click(&mut self, id: Id) {
        self.note = None;
        // The shortcuts change the file too.
        self.s = Magnifier::load();
        match id {
            LARGER => return self.tell(Command::In, "--in"),
            SMALLER => {
                if self.now > 100 {
                    self.tell(Command::Out, "--out");
                }
                return;
            }
            POWER if self.now > 100 => return self.tell(Command::Off, "--off"),
            POWER => return self.tell(Command::In, "--in"),
            (VIEW, i) => self.s.lens = i == 1,
            (SHAPE, i) => self.s.round = i == 0,
            (LENS_SIZE, i) => self.s.lens_size = LENSES[i].1,
            (FOLLOW, i) => self.s.centered = i == 1,
            (STEP, i) => self.s.step = STEPS[i],
            (SWITCH, 0) => self.s.inverted = !self.s.inverted,
            (SWITCH, 1) => self.s.typing = !self.s.typing,
            (SWITCH, _) => self.s.smooth = !self.s.smooth,
            (FILTER, 0) => self.s.filter_on = false,
            (FILTER, i) => {
                self.s.filter = Filter::ALL[i - 1].0;
                self.s.filter_on = true;
            }
            (STRENGTH, i) => self.s.strength = STRENGTHS[i],
            _ => return,
        }
        self.save();
        if self.s.filter_on || magnify::running() {
            self.tell(Command::Reload, "--colors");
        }
    }

    /// A line: what it is about, and choices at its right.
    fn row(ui: &mut Ui<'_, '_>, y: &mut f32, label: &str, choices: &[(&str, bool, Id)]) {
        const H: f32 = 30.0;
        let st = ui.st;
        let (w, _) = ui.size();
        let t = Rect::new(PAD, *y, 150.0, H);
        ui.text(label, &st.body, t, TEXT);
        let widths: Vec<f32> = choices.iter().map(|c| ui.button_w(c.0).max(44.0)).collect();
        let mut x = w - PAD - widths.iter().map(|w| w + 6.0).sum::<f32>() + 6.0;
        for ((text, on, id), bw) in choices.iter().zip(widths) {
            let r = Rect::new(x, *y, bw, H);
            ui.button(r, text, *id, Kind::Toggle(*on));
            x += bw + 6.0;
        }
        *y += H + 8.0;
    }

    fn heading(ui: &mut Ui<'_, '_>, y: &mut f32, text: &str) {
        let st = ui.st;
        let t = Rect::new(PAD, *y, 300.0, 26.0);
        ui.text(text, &st.strong, t, MUTED);
        *y += 30.0;
    }
}

impl App for Window {
    fn tabs(&self) -> bool {
        true
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let t = Rect::new(18.0, 4.0, 200.0, 36.0);
        ui.text("Magnifier", &st.heading, t, TEXT);

        let on = self.now > 100;
        let mut y = TITLE_H + 8.0;
        let white = |a| Color::rgba(255, 255, 255, a);
        let card = Rect::new(PAD, y, w - 2.0 * PAD, 96.0);
        ui.c.fill_round_rect(card, 14.0, white(0.06));
        let knob = |x: f32| Rect::new(x, y + 24.0, 48.0, 48.0);
        let lessened = if on { Kind::Normal } else { Kind::Off };
        ui.icon(knob(card.x + 20.0), '\u{E949}', SMALLER, lessened);
        let more = if self.now < MOST {
            Kind::Normal
        } else {
            Kind::Off
        };
        ui.icon(knob(card.x + 208.0), '\u{E948}', LARGER, more);
        let r = Rect::new(card.x + 68.0, y + 16.0, 140.0, 64.0);
        let text = match on {
            true => format!("{} %", self.now),
            false => "Off".into(),
        };
        ui.text(&text, &self.big, r, if on { TEXT } else { MUTED });
        let p = Rect::new(card.right() - 150.0, y + 28.0, 130.0, 40.0);
        let label = if on { "Turn off" } else { "Turn on" };
        let kind = if on { Kind::Normal } else { Kind::Primary };
        ui.button(p, label, POWER, kind);

        y += 96.0 + 16.0;
        let s = self.s.clone();
        Self::row(
            ui,
            &mut y,
            "Enlarge",
            &[
                ("Full screen", !s.lens, (VIEW, 0)),
                ("Lens", s.lens, (VIEW, 1)),
            ],
        );
        if s.lens {
            let mut choices = vec![
                ("Round", s.round, (SHAPE, 0)),
                ("Square", !s.round, (SHAPE, 1)),
            ];
            let sizes = LENSES.iter().enumerate();
            choices.extend(sizes.map(|(i, (n, v))| (*n, s.lens_size == *v, (LENS_SIZE, i))));
            Self::row(ui, &mut y, "Lens", &choices);
        } else {
            Self::row(
                ui,
                &mut y,
                "The pointer",
                &[
                    ("Moves to the edges", !s.centered, (FOLLOW, 0)),
                    ("Stays in the middle", s.centered, (FOLLOW, 1)),
                ],
            );
        }
        let steps: Vec<String> = STEPS.iter().map(|v| format!("{v} %")).collect();
        let choices: Vec<(&str, bool, Id)> = steps
            .iter()
            .zip(STEPS)
            .enumerate()
            .map(|(i, (t, v))| (t.as_str(), s.step == v, (STEP, i)))
            .collect();
        Self::row(ui, &mut y, "Each step", &choices);
        Self::row(
            ui,
            &mut y,
            "Besides",
            &[
                ("Inverted", s.inverted, (SWITCH, 0)),
                ("Follow typing", s.typing, (SWITCH, 1)),
                ("Glide", s.smooth, (SWITCH, 2)),
            ],
        );

        y += 6.0;
        Self::heading(ui, &mut y, "Color filter for the whole screen");
        let gap = 6.0;
        let third = (w - 2.0 * PAD - 2.0 * gap) / 3.0;
        let mut filters = vec![("Off", !s.filter_on)];
        let names = ["Grayscale", "Inverted", "Gray, inverted"];
        let eyes = ["Green weak", "Red weak", "Blue-yellow"];
        let all = names.into_iter().chain(eyes).zip(Filter::ALL);
        filters.extend(all.map(|(n, f)| (n, s.filter_on && s.filter == f.0)));
        for (i, (name, on)) in filters.into_iter().enumerate() {
            let (col, line) = (i % 3, i / 3);
            let r = Rect::new(
                PAD + col as f32 * (third + gap),
                y + line as f32 * 38.0,
                third,
                32.0,
            );
            ui.button(r, name, (FILTER, i), Kind::Toggle(on));
        }
        // Beside the last of them.
        let x = PAD + third + gap + 8.0;
        if s.filter_on && s.filter.graded() {
            let t = Rect::new(x, y + 76.0, 66.0, 32.0);
            ui.text("Strength", &st.body, t, MUTED);
            let bw = (w - PAD - x - 70.0 - 3.0 * 4.0) / 4.0;
            for (i, v) in STRENGTHS.into_iter().enumerate() {
                let r = Rect::new(x + 70.0 + i as f32 * (bw + 4.0), y + 76.0, bw, 32.0);
                let on = s.strength == v;
                ui.button(r, &v.to_string(), (STRENGTH, i), Kind::Toggle(on));
            }
        }
        y += 3.0 * 38.0 + 8.0;
        let foot = Rect::new(PAD, y, w - 2.0 * PAD, (h - y - 8.0).max(0.0));
        let (text, color) = match &self.note {
            Some(n) => (n.as_str(), AMBER),
            None => (
                "Win and + or \u{2212} enlarges from anywhere, Win and Esc ends it. Ctrl+Alt+I \
                 inverts, Ctrl+Alt+L is the lens, Ctrl+Alt+F the full screen. Win+Ctrl+C or \
                 Ctrl+Alt+Shift+C turns the color filter off.",
                MUTED,
            ),
        };
        ui.text(text, &st.wrap, foot, color);
    }

    fn on(&mut self, ev: Ev, _: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Start => {
                magnify::tell(Command::Ask);
            }
            Ev::Focus(true) => {
                self.s = Magnifier::load();
                if !magnify::tell(Command::Ask) {
                    self.now = 100;
                }
            }
            Ev::Posted(m) if m.id == self.state => {
                self.now = m.wparam as u32;
                self.s = Magnifier::load();
            }
            Ev::Click(id) => self.click(id),
            Ev::Wheel { notches, .. } => {
                self.click(if notches > 0.0 { LARGER } else { SMALLER });
            }
            Ev::Char('+') => self.click(LARGER),
            Ev::Char('-') => self.click(SMALLER),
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
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = app::snapshot_arg(&mut args);
    let go = || -> crow_win32::Result<()> {
        let first = match args.first().map(String::as_str) {
            Some("--in") => Some(Command::In),
            Some("--out") => Some(Command::Out),
            Some("--off") => Some(Command::Off),
            Some("--colors") => Some(Command::Reload),
            _ => None,
        };
        if let Some(c) = first.filter(|_| shot.is_none()) {
            return engine::run(c);
        }
        let _com = crow_win32::com::init_sta().ok();
        if shot.is_none()
            && let Some(h) = Hwnd::find_by_class(CLASS)
        {
            h.restore();
            h.activate();
            return Ok(());
        }
        let r = Renderer::new()?;
        if let Some(out) = shot {
            let on = args.first().is_some_and(|a| a == "on");
            let mut a = Window::new(
                &r,
                Magnifier {
                    lens: on,
                    filter_on: on,
                    strength: 75,
                    ..Default::default()
                },
            )?;
            a.now = if on { 300 } else { 100 };
            return app::snapshot(&out, SIZE, &r, &mut a, |_| ());
        }
        let a = Window::new(&r, Magnifier::load())?;
        let o = app::Options {
            class: CLASS,
            title: "Magnifier".into(),
            size: SIZE,
            min: SIZE,
            caption: TITLE_H,
            backend: Backend::Software,
        };
        app::run(o, r, a)
    };
    match go() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}
