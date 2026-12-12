//! What is below the resolution and the rest of Settings > Display: the chosen display's own
//! brightness and contrast (asked over its cable), its color profiles and calibration, how text
//! is smoothed, and what there is to know of it. What Windows' Color Management, Display Color
//! Calibration and ClearType windows did; and one scale for all displays (Windows 7's custom
//! size, `crow_win32::display::set_one_scale`).
//!
//! Calibrated colors are tried out at once and have to be kept like a resolution has
//! ([`crate::display_page`] counts down); the dock gives them to the displays from then on.

use std::collections::HashMap;

use crow_config::{ScreenColors, Settings};
use crow_win32::cleartype::{self, Look};
use crow_win32::colorprofile::{self, Profiles};
use crow_win32::ddc::{self, Knob, Screen};
use crow_win32::display::{self, About};
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::hw::monitor::{self as panel, Display};
use crow_win32::{Hwnd, Win, monitor, nightlight};

use crate::identify::Numbers;
use crate::page::{Armed, Group, Note, Row, Slider, Source, Worker, button, choice};

const BRIGHTNESS: usize = 1;
const CONTRAST: usize = 2;
const VOLUME: usize = 3;
const POWER: usize = 4;
const PROFILES: usize = 5;
const ADD_PROFILE: usize = 6;
const DROP_PROFILE: usize = 7;
const COLORS: usize = 8;
const PLAIN: usize = 9;
const GAMMA: usize = 10;
const BRIGHTER: usize = 11;
const MORE_CONTRAST: usize = 12;
const GAIN: usize = 13;
const SMOOTH: usize = 20;
const TEXT: usize = 21;
const ORDER: usize = 22;
const IDENTIFY: usize = 30;
const DETECT: usize = 31;
const KIND: usize = 40;
/// Scale `i` of [`SCALES`] for all displays is `SCALE + i`.
const SCALE: usize = 50;
const INPUT: usize = 100;
const PROFILE: usize = 1000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Open {
    Nothing,
    Profiles,
    Colors,
    Text,
}

/// How high the pictures are to set colors or text by.
const ROOM: f32 = 172.0;

/// What text can look like, from dark to light: the contrasts Windows' tuner let one choose.
pub const CONTRASTS: [u32; 6] = [1000, 1200, 1400, 1600, 1900, 2200];

enum Found {
    Panels(Vec<About>, Vec<Display>),
    /// What a display says it can be set to.
    Screen(String, Option<Screen>),
    Profiles(String, Profiles, Vec<String>),
    Done(Note),
}

pub struct More {
    /// The display that is chosen: its device.
    device: String,
    about: Vec<About>,
    panels: Vec<Display>,
    screens: HashMap<String, Option<Screen>>,
    profiles: HashMap<String, Profiles>,
    installed: Vec<String>,
    pub open: Open,
    /// The displays' colors as they are tried out; the settings have those that are kept.
    trying: Vec<ScreenColors>,
    /// They were changed and wait to be kept.
    pub tried: bool,
    pub look: Look,
    armed: Armed,
    numbers: Option<Numbers>,
    /// What to set a display to; only the last wish counts while it is slow to take one.
    setter: Worker<Found>,
    asker: Worker<Found>,
    worker: Worker<Found>,
}

fn failed(what: &str, e: crow_win32::Error) -> Note {
    Some((format!("{what}: {}", e.message()), true))
}

/// One scale for all displays (percent), or each display its own (`None`).
const SCALES: [(Option<u32>, &str); 7] = [
    (None, "Each its own"),
    (Some(100), "100%"),
    (Some(125), "125%"),
    (Some(150), "150%"),
    (Some(175), "175%"),
    (Some(200), "200%"),
    (Some(250), "250%"),
];

/// What the row of one scale says. (Pure; unit tested.)
fn scale_text(now: Option<u32>) -> String {
    match now {
        None => "Off: each has its own, as Windows sets it".into(),
        Some(p) if SCALES.iter().any(|s| s.0 == Some(p)) => {
            format!("{p}% everywhere, from the next sign-in")
        }
        Some(p) => format!("Your own {p}%, from the next sign-in"),
    }
}

/// A part of a range, 0 to 1.
fn part(v: f32, range: (f32, f32)) -> f32 {
    ((v - range.0) / (range.1 - range.0)).clamp(0.0, 1.0)
}

/// A value of a range, which stays at `home` easily.
fn value(part: f32, range: (f32, f32), home: f32) -> f32 {
    let v = range.0 + (range.1 - range.0) * part;
    match (v - home).abs() < (range.1 - range.0) * 0.02 {
        true => home,
        false => v,
    }
}

fn span<T: Copy + Into<f32>>(r: std::ops::RangeInclusive<T>) -> (f32, f32) {
    ((*r.start()).into(), (*r.end()).into())
}

/// How far Night light goes now, as the dock has it.
fn night(s: &Settings) -> f32 {
    let dock = Hwnd::find_by_class(crate::DOCK_CLASS).is_some();
    match s.night_on && dock {
        true => f32::from(s.night_warmth) / 100.0,
        false => 0.0,
    }
}

impl More {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            device: String::new(),
            about: Vec::new(),
            panels: Vec::new(),
            screens: HashMap::new(),
            profiles: HashMap::new(),
            installed: Vec::new(),
            open: Open::Nothing,
            trying: Settings::load().screen_colors,
            tried: false,
            look: cleartype::read(),
            armed: Armed::default(),
            numbers: None,
            setter: Worker::new(win),
            asker: Worker::new(win),
            worker: Worker::new(win),
        }
    }

    /// Another display is chosen, or the displays changed.
    pub fn choose(&mut self, device: &str) {
        if self.device != device {
            self.device = device.into();
            if self.open != Open::Text {
                self.open = Open::Nothing;
            }
        }
        self.read();
    }

    fn read(&mut self) {
        let device = self.device.clone();
        let asked = self.screens.contains_key(&device);
        self.worker.run(move |r| {
            let about = display::about();
            let mine = about.iter().find(|a| a.device == device).cloned();
            r.send(Found::Panels(about, panel::list()));
            if let Some(a) = mine {
                let p = colorprofile::of(&a);
                r.send(Found::Profiles(device, p, colorprofile::installed()));
            }
        });
        // A monitor takes a while to say what it can do: once is enough.
        if !asked && !self.asker.busy() {
            let device = self.device.clone();
            self.asker.then(move |r| {
                let all = display::about();
                let built_in = all.iter().any(|a| a.device == device && a.built_in);
                let s = ddc::any(&device, built_in);
                r.send(Found::Screen(device, s));
            });
        }
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        let found = self.worker.take().into_iter();
        let found = found.chain(self.asker.take()).chain(self.setter.take());
        for f in found.collect::<Vec<_>>() {
            match f {
                Found::Panels(about, panels) => {
                    self.about = about;
                    self.panels = panels;
                }
                Found::Screen(d, s) => {
                    self.screens.insert(d, s);
                }
                Found::Profiles(d, p, installed) => {
                    self.profiles.insert(d, p);
                    self.installed = installed;
                }
                Found::Done(n) => note = n.or(note),
            }
        }
        // Another display was chosen while one was asked.
        let asked = self.device.is_empty() || self.screens.contains_key(&self.device);
        if !asked && !self.asker.busy() {
            self.read();
        }
        note
    }

    fn mine(&self) -> Option<&About> {
        self.about.iter().find(|a| a.device == self.device)
    }

    /// The name by which the chosen display's colors are kept.
    fn stable(&self) -> Option<String> {
        let all = monitor::devices();
        all.into_iter()
            .find(|n| n.1 == self.device)
            .map(|n| n.0)
            // What parts the settings file's entries.
            .filter(|n| !n.contains([';', '|']))
    }

    // --- The display itself ---

    fn screen_rows(&self) -> Vec<Row> {
        let s = match self.screens.get(&self.device) {
            None => return vec![Row::new('\u{E706}', "Asking the display\u{2026}", "")],
            Some(None) => {
                return vec![
                    Row::new(
                        '\u{E706}',
                        "This display doesn't answer",
                        "Its brightness can only be set with its own buttons",
                    )
                    .detail("Some answer once \u{201C}DDC/CI\u{201D} is on in their own menu"),
                ];
            }
            Some(Some(s)) => s,
        };
        let mut rows = Vec::new();
        let knobs = [
            (s.brightness, '\u{E706}', "Brightness", BRIGHTNESS),
            (s.contrast, '\u{E793}', "Contrast", CONTRAST),
            (s.volume, '\u{E767}', "Volume of its speakers", VOLUME),
        ];
        for (range, glyph, title, id) in knobs {
            if let Some((now, most)) = range {
                let sub = if s.built_in {
                    ""
                } else {
                    "As its own buttons do"
                };
                let text = format!("{}%", (now * 100).div_ceil(most.max(1)));
                let slider = Slider::new(now as f32 / most.max(1) as f32, text, id);
                rows.push(Row::new(glyph, title, sub).slider(slider));
            }
        }
        if s.inputs.len() > 1 {
            let buttons = s
                .inputs
                .iter()
                .map(|&i| match s.input == Some(i) {
                    true => choice(ddc::input_name(i), true, INPUT + usize::from(i)),
                    false => self
                        .armed
                        .button(&ddc::input_name(i), INPUT + usize::from(i)),
                })
                .collect();
            rows.push(
                Row::new(
                    '\u{E8AB}',
                    "The plug it shows",
                    "Back again with its own buttons",
                )
                .with(buttons),
            );
        }
        if s.power {
            let sub = "Its own button turns it on again";
            let row = Row::new('\u{E7E8}', "Turn the display off", sub);
            rows.push(row.with(vec![self.armed.button("Turn off", POWER)]));
        }
        rows
    }

    /// Sets the display to something off this thread.
    fn turn(&mut self, k: Knob, value: u32) {
        let (device, built_in) = (self.device.clone(), self.mine().is_some_and(|a| a.built_in));
        self.setter.instead(move |r| {
            let e = match built_in {
                true => ddc::set_panel(value),
                false => ddc::set(&device, k, value),
            };
            if e.is_err() {
                r.send(Found::Done(Some((
                    "The display didn't take that".into(),
                    true,
                ))));
            }
        });
    }

    // --- Colors ---

    fn color_rows(&self) -> Vec<Row> {
        let used = self.profiles.get(&self.device);
        let name = match used.and_then(|p| p.used.as_deref()) {
            Some(f) => colorprofile::name(f).to_string(),
            None if used.is_none() => "Reading\u{2026}".into(),
            None => "None: as Windows expects any display to be".into(),
        };
        let open = self.open == Open::Profiles;
        let mut buttons = vec![choice("Choose", open, PROFILES)];
        if used.is_some_and(|p| p.used.is_some()) {
            buttons.push(self.armed.button("Remove", DROP_PROFILE));
        }
        let mut rows = vec![Row::new('\u{E790}', "Color profile", name).with(buttons)];
        if open {
            let now = used.and_then(|p| p.used.as_deref());
            for (i, f) in self.installed.iter().enumerate() {
                rows.push(Row::pick(
                    colorprofile::name(f),
                    now.is_some_and(|n| n.eq_ignore_ascii_case(f)),
                    PROFILE + i,
                ));
            }
            rows.push(
                Row::new(
                    '\u{E710}',
                    "Another profile",
                    "A file of the monitor's maker, .icc or .icm",
                )
                .with(vec![button("Choose\u{2026}", ADD_PROFILE)]),
            );
        }
        let colors = self.colors();
        let open = self.open == Open::Colors;
        let sub = match colors.plain() {
            true => "As the display shows them by itself",
            false => "Calibrated; the dock sets them when it starts",
        };
        let mut buttons = vec![choice("Calibrate", open, COLORS)];
        if !colors.plain() {
            buttons.push(button("As they were", PLAIN));
        }
        rows.push(Row::new('\u{E9E9}', "Colors", sub).with(buttons));
        if open {
            rows.push(Row::room(ROOM));
            rows.extend(self.calibration_rows(&colors));
        }
        rows
    }

    /// The chosen display's colors as they are tried out.
    fn colors(&self) -> ScreenColors {
        let name = self.stable().unwrap_or_default();
        let have = self.trying.iter().find(|c| c.display == name);
        have.cloned().unwrap_or_else(|| ScreenColors::of(&name))
    }

    fn calibration_rows(&self, c: &ScreenColors) -> Vec<Row> {
        let hdr = self.mine().is_some_and(|a| a.hdr);
        let mut rows = Vec::new();
        if hdr {
            rows.push(Row::new(
                '\u{E7F4}',
                "This display is in HDR",
                "These colors do not reach it until HDR is off",
            ));
        }
        let gamma = Slider::new(
            part(c.gamma.into(), span(ScreenColors::GAMMA)),
            format!("{:.2}", f32::from(c.gamma) / 100.0),
            GAMMA,
        );
        let bright = Slider::new(
            part(c.brightness.into(), span(ScreenColors::BRIGHTNESS)),
            format!("{:+}%", c.brightness),
            BRIGHTER,
        );
        let contrast = Slider::new(
            part(c.contrast.into(), span(ScreenColors::CONTRAST)),
            format!("{}%", c.contrast),
            MORE_CONTRAST,
        );
        rows.push(
            Row::new(
                '\u{E793}',
                "Gamma",
                "Until the striped and the plain gray look the same from afar",
            )
            .slider(gamma),
        );
        rows.push(
            Row::new(
                '\u{E706}',
                "Brightness",
                "Until the darkest bars can just be told apart",
            )
            .slider(bright),
        );
        rows.push(
            Row::new(
                '\u{E7A1}',
                "Contrast",
                "Until the lightest bars can just be told apart",
            )
            .slider(contrast),
        );
        for (i, name) in ["Red", "Green", "Blue"].into_iter().enumerate() {
            let g = c.gains[i];
            let s = Slider::new(
                part(g.into(), span(ScreenColors::GAIN)),
                format!("{g}%"),
                GAIN + i,
            );
            let sub = "Less of it, until the grays have no tint";
            rows.push(Row::new('\u{E790}', name, sub).slider(s));
        }
        rows
    }

    /// Shows the colors that are tried out.
    fn show_colors(&self) {
        let mut s = Settings::load();
        let strength = night(&s);
        s.screen_colors = self.trying.clone();
        nightlight::correct(crow_ui::screens::colors(&s));
        nightlight::set(strength);
    }

    fn try_colors(&mut self, c: ScreenColors) {
        if c.display.is_empty() || c == self.colors() {
            return;
        }
        self.trying.retain(|o| o.display != c.display);
        if !c.plain() {
            self.trying.push(c);
        }
        self.tried = true;
        self.show_colors();
    }

    /// The colors tried out are kept.
    pub fn keep_colors(&mut self) -> Note {
        self.tried = false;
        let mut s = Settings::load();
        s.screen_colors = self.trying.clone();
        if let Err(e) = s.save() {
            return Some((format!("Can't save: {e}"), true));
        }
        crate::tell_dock();
        match Hwnd::find_by_class(crate::DOCK_CLASS) {
            Some(_) => None,
            None => Some((
                "Kept. The dock sets them again after the next start, and it doesn't run.".into(),
                false,
            )),
        }
    }

    /// Goes back to the colors that were kept last.
    pub fn revert_colors(&mut self) {
        self.tried = false;
        self.trying = Settings::load().screen_colors;
        self.show_colors();
    }

    // --- Text ---

    fn text_rows(&self) -> Vec<Row> {
        let open = self.open == Open::Text;
        let l = self.look;
        let mut rows = vec![
            Row::new(
                '\u{E8D2}',
                "Smooth the edges of text",
                "In every app, for what it draws from now on",
            )
            .switched(l.smooth, SMOOTH),
        ];
        if !l.smooth {
            return rows;
        }
        let kinds = vec![
            choice("ClearType", l.cleartype, KIND),
            choice("Grays only", !l.cleartype, KIND + 1),
            choice("Sharper text", open, TEXT),
        ];
        let sub = "ClearType uses the colored parts of each dot: sharper, with a hint of color";
        rows.push(Row::new('\u{E8E9}', "How it is smoothed", sub).with(kinds));
        if open {
            rows.push(Row::room(ROOM));
        }
        if open && l.cleartype {
            let order = vec![
                choice("Red, green, blue", !l.bgr, ORDER),
                choice("Blue, green, red", l.bgr, ORDER + 1),
            ];
            let sub = "Wrong if letters have colored edges";
            rows.push(Row::new('\u{E7F4}', "The order of the colors in a dot", sub).with(order));
        }
        rows
    }

    fn set_look(&mut self, l: Look) -> Note {
        let r = cleartype::set(&l);
        self.look = cleartype::read();
        r.err().and_then(|e| failed("Not changed", e))
    }

    /// Text sample `i` was chosen.
    pub fn sample(&mut self, i: usize) -> Note {
        let contrast = *CONTRASTS.get(i)?;
        let look = Look {
            contrast,
            ..self.look
        };
        self.set_look(look).or(Some((
            "Text is drawn like that from now on; some apps look again when they start".into(),
            false,
        )))
    }

    /// The text sample nearest to what is set.
    pub fn sample_now(&self) -> usize {
        let off = |c: &u32| c.abs_diff(self.look.contrast);
        let all = CONTRASTS.iter().enumerate();
        all.min_by_key(|(_, c)| off(c)).map_or(0, |(i, _)| i)
    }

    // --- What it is ---

    fn about_rows(&self) -> Vec<Row> {
        let (Some(a), p) = (
            self.mine(),
            self.panels.iter().find(|p| p.device == self.device),
        ) else {
            return vec![Row::new('\u{E7F4}', "Reading\u{2026}", "")];
        };
        let e = p.and_then(|p| p.edid.as_ref());
        let mut what = vec![a.connection.to_string()];
        if let Some((w, h)) = e.and_then(|e| e.size_cm) {
            let inches = f64::from(w * w + h * h).sqrt() / 2.54;
            what.push(format!("{inches:.0} inches ({w} \u{D7} {h} cm)"));
        }
        if let Some(e) = e {
            what.push(format!("made in {}", e.year));
        }
        let title = match e {
            Some(e) if !e.name.is_empty() => format!("{} ({})", e.name, e.maker),
            _ => "This display".into(),
        };
        let mut rows = vec![Row::new('\u{E7F4}', title, what.join(" \u{B7} "))];

        let rate = e.and_then(|e| e.range_hz).map(|(least, most)| {
            let between = match e.is_some_and(|e| e.continuous) {
                true => "it can vary between",
                false => "it takes",
            };
            format!("; {between} {least} and {most} Hz")
        });
        rows.push(Row::new(
            '\u{E72C}',
            "Refresh rate",
            format!("{:.2} Hz{}", a.hz, rate.unwrap_or_default()),
        ));
        if let Some(p) = p {
            let mut color = vec![format!("{} bits a color", p.bits)];
            color.push(format!(
                "{:.0}% of sRGB's colors",
                panel::gamut_of_srgb(&p.primaries)
            ));
            if p.max_nits > 0.0 {
                color.push(format!("up to {:.0} nits", p.max_nits));
            }
            let mut row = Row::new('\u{E790}', "Colors and light", color.join(" \u{B7} "));
            if let Some(n) = a.white_nits {
                row = row.detail(format!(
                    "In HDR, what isn't HDR is as bright as {n} nits; only Windows' Settings change it"
                ));
            }
            rows.push(row);
        }
        rows
    }
}

impl Source for More {
    fn refresh(&mut self) {
        self.look = cleartype::read();
        if !self.tried {
            self.trying = Settings::load().screen_colors;
        }
        if !self.device.is_empty() {
            self.read();
        }
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn groups(&mut self) -> Vec<Group> {
        let all = vec![
            Row::new(
                '\u{E8A3}',
                "Which is which",
                "Shows each display's number on it",
            )
            .with(vec![button("Identify", IDENTIFY)]),
            Row::new(
                '\u{E721}',
                "Look for displays",
                "For one that was plugged in and stays dark",
            )
            .with(vec![button("Detect", DETECT)]),
        ];
        let now = display::one_scale();
        let scales = SCALES
            .iter()
            .enumerate()
            .map(|(i, (v, label))| choice(*label, *v == now, SCALE + i))
            .collect();
        let mut all = all;
        all.push(Row::new('\u{E740}', "One scale for all displays", scale_text(now)).with(scales));
        vec![
            Group::new("This display", self.screen_rows()),
            Group::new("Colors", self.color_rows()),
            Group::new("Text", self.text_rows()),
            Group::new("About this display", self.about_rows()),
            Group::new("All displays", all),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let toggle = |open: Open, to: Open| if open == to { Open::Nothing } else { to };
        match id {
            POWER => {
                if self.armed.click(id, win) {
                    self.turn(Knob::Power, 4);
                }
            }
            id if id >= PROFILE => {
                let file = self.installed.get(id - PROFILE)?.clone();
                let a = self.mine()?.clone();
                self.worker.then(move |r| {
                    if let Err(e) = colorprofile::choose(&a, &file) {
                        r.send(Found::Done(failed("The profile was not taken", e)));
                    }
                    let p = colorprofile::of(&a);
                    r.send(Found::Profiles(a.device, p, colorprofile::installed()));
                });
            }
            id if id >= INPUT => {
                let input = u8::try_from(id - INPUT).ok()?;
                let now = self.screens.get(&self.device)?.as_ref()?.input;
                if now != Some(input) && self.armed.click(id, win) {
                    self.turn(Knob::Input, input.into());
                }
            }
            PROFILES => self.open = toggle(self.open, Open::Profiles),
            COLORS => self.open = toggle(self.open, Open::Colors),
            TEXT => self.open = toggle(self.open, Open::Text),
            PLAIN => {
                let name = self.colors().display;
                self.try_colors(ScreenColors::of(&name));
            }
            ADD_PROFILE => {
                let a = self.mine()?.clone();
                self.worker.then(move |r| {
                    let picker = Picker {
                        what: Pick::File,
                        title: "Color profile".into(),
                        filters: vec![("Color profiles".into(), "*.icc;*.icm".into())],
                        ..Default::default()
                    };
                    let file = match filesapp::pick(&picker) {
                        Ok(f) => f,
                        Err(e) => {
                            let m = format!("Can't choose a file: {e}");
                            r.send(Found::Done(Some((m, true))));
                            return;
                        }
                    };
                    let Some(file) = file.first() else { return };
                    let done = colorprofile::install(file)
                        .and_then(|name| colorprofile::choose(&a, &name));
                    r.send(Found::Done(match done {
                        Ok(()) => Some(("The display uses the profile now".into(), false)),
                        Err(e) => failed("The profile was not taken", e),
                    }));
                    let p = colorprofile::of(&a);
                    r.send(Found::Profiles(a.device, p, colorprofile::installed()));
                });
            }
            DROP_PROFILE => {
                if self.armed.click(id, win) {
                    let file = self.profiles.get(&self.device)?.used.clone()?;
                    let a = self.mine()?.clone();
                    self.worker.then(move |r| {
                        if let Err(e) = colorprofile::remove(&a, &file) {
                            r.send(Found::Done(failed("The profile stays", e)));
                        }
                        let p = colorprofile::of(&a);
                        r.send(Found::Profiles(a.device, p, colorprofile::installed()));
                    });
                }
            }
            SMOOTH => {
                let smooth = !self.look.smooth;
                return self.set_look(Look {
                    smooth,
                    ..self.look
                });
            }
            ORDER => {
                return self.set_look(Look {
                    bgr: false,
                    ..self.look
                });
            }
            id if id == ORDER + 1 => {
                return self.set_look(Look {
                    bgr: true,
                    ..self.look
                });
            }
            id if (SCALE..SCALE + SCALES.len()).contains(&id) => {
                let to = SCALES[id - SCALE].0;
                if to == display::one_scale() {
                    return None;
                }
                if let Err(e) = display::set_one_scale(to) {
                    return failed("The scale stays", e);
                }
                let m = "Sign out and in again for it to count";
                return Some((m.into(), false));
            }
            id if (KIND..KIND + 2).contains(&id) => {
                let cleartype = id == KIND;
                return self.set_look(Look {
                    cleartype,
                    ..self.look
                });
            }
            IDENTIFY => match Numbers::show(win.dpi()) {
                Ok(n) => self.numbers = Some(n),
                Err(e) => return failed("Can't show the numbers", e),
            },
            DETECT => {
                self.worker.then(|r| {
                    let done = display::detect();
                    r.send(Found::Done(match done {
                        Ok(()) => Some(("Looked for displays".into(), false)),
                        Err(e) => failed("Can't look for displays", e),
                    }));
                });
            }
            _ => {}
        }
        None
    }

    fn slide(&mut self, id: usize, at: f32, _: bool) -> Note {
        if let BRIGHTNESS | CONTRAST | VOLUME = id {
            let s = self.screens.get_mut(&self.device)?.as_mut()?;
            let (k, range) = match id {
                BRIGHTNESS => (Knob::Brightness, &mut s.brightness),
                CONTRAST => (Knob::Contrast, &mut s.contrast),
                _ => (Knob::Volume, &mut s.volume),
            };
            let (now, most) = range.as_mut()?;
            let to = (at * *most as f32).round() as u32;
            if *now != to {
                *now = to;
                self.turn(k, to);
            }
            return None;
        }
        let mut c = self.colors();
        match id {
            GAMMA => c.gamma = value(at, span(ScreenColors::GAMMA), 100.0).round() as u8,
            BRIGHTER => {
                c.brightness = value(at, span(ScreenColors::BRIGHTNESS), 0.0).round() as i8;
            }
            MORE_CONTRAST => {
                c.contrast = value(at, span(ScreenColors::CONTRAST), 100.0).round() as u8;
            }
            id => {
                let g = c.gains.get_mut(id.checked_sub(GAIN)?)?;
                *g = value(at, span(ScreenColors::GAIN), 100.0).round() as u8;
            }
        }
        self.try_colors(c);
        None
    }

    fn window(&mut self, win: Win) {
        for w in [&mut self.setter, &mut self.asker, &mut self.worker] {
            if !w.busy() {
                *w = Worker::new(Some(win));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_the_scale_of_all_displays() {
        assert!(scale_text(None).starts_with("Off"));
        assert_eq!(
            scale_text(Some(150)),
            "150% everywhere, from the next sign-in"
        );
        assert_eq!(
            scale_text(Some(140)),
            "Your own 140%, from the next sign-in"
        );
    }

    #[test]
    fn sliders_go_there_and_back() {
        let range = span(ScreenColors::BRIGHTNESS);
        assert_eq!(range, (-20.0, 20.0));
        assert_eq!(part(0.0, range), 0.5);
        assert_eq!(value(0.5, range, 0.0), 0.0);
        assert_eq!(value(0.51, range, 0.0), 0.0); // stays in the middle
        assert_eq!(value(1.0, range, 0.0), 20.0);
        for g in ScreenColors::GAMMA {
            let r = span(ScreenColors::GAMMA);
            let back = value(part(g.into(), r), r, 100.0).round() as u8;
            assert!(back.abs_diff(g) <= 2);
        }
    }
}
