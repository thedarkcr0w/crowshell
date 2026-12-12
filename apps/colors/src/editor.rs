//! The editor: the colors that were picked, one of them to fine-tune, every way of writing it
//! (a click copies), and whether it can be read on another.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_config::colors::{Colors, FORMATS, OWN, Rgb};
use crow_render::{Align, Color, Rect, Renderer, TextStyle, WEIGHT_SEMIBOLD};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_DISPLAY, GREEN, MUTED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{App, Button, Cx, Ev, Id, Kind, Ui};
use crow_ui::menu::Entry;
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::msg::{self, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_TAB, VK_UP};

use crate::convert::{self, HELP};

pub const CLASS: &str = "CrowShell.Colors";
pub const SIZE: (f32, f32) = (884.0, 624.0);
pub const MIN: (f32, f32) = (820.0, 600.0);
pub const TITLE_H: f32 = 44.0;
/// Registered: colors were picked. `wparam`: 1 when there is a new one, 2 more to come forward.
pub const CHANGED: &str = "CrowShell.Colors.Changed";
/// From the editor: pick once it is out of the way.
pub const PICK_SOON: &str = "--pick-soon";

const PICK: Id = (1, 0);
const MORE: Id = (1, 1);
const KEEP: Id = (1, 2);
const USE_ACCENT: Id = (1, 3);
const WRITE: Id = (2, 0);
const NAME: Id = (2, 1);
const PATTERN: Id = (2, 2);
const ADD: Id = (3, 0);
const ADD_IT: Id = (3, 1);
const CANCEL: Id = (3, 2);
const AGAINST: Id = (4, 0);
const SQUARE: Id = (5, 0);
const HUE: Id = (5, 1);
const CHANNEL: u16 = 6;
const SHADE: u16 = 7;
const SWATCH: u16 = 8;
const FORMAT: u16 = 9;
const STAR: u16 = 10;
const REMOVE: u16 = 11;

// The menus.
const M_CLEAR: usize = 1;
const M_CLEAR_SURE: usize = 2;
const M_EXPORT: usize = 3;
const M_REMOVE: usize = 4;
const M_COPY: usize = 5;

const PAD: f32 = 16.0;
const TOP: f32 = 52.0;
const HISTORY_W: f32 = 96.0;
const MIDDLE_W: f32 = 320.0;
const CELL: f32 = 44.0;
const LINE: f32 = 27.0;
const CONTRAST_H: f32 = 136.0;
/// Shades on either side of the color.
const SHADES: usize = 4;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Focus {
    None,
    Write,
    Name,
    Pattern,
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Square,
    Hue,
    Channel(usize),
}

pub struct Editor {
    pub kept: Colors,
    color: Rgb,
    /// What is being chosen: gray and black have no hue of their own.
    hsv: [f64; 3],
    against: Rgb,
    write: Field,
    name: Field,
    pattern: Field,
    focus: Focus,
    adding: bool,
    note: Option<(String, bool)>,
    big: TextStyle,
    sample: TextStyle,
    /// Colors are saved, not only shown (in a picture).
    saves: bool,
    /// The color a menu is about.
    asked: usize,
    changed: u32,
    said: (Sender<String>, Receiver<String>),
    history_scroll: f32,
    scroll: f32,
    drag: Option<Drag>,
    // From the last frame:
    square: Rect,
    hue: Rect,
    channels: [Rect; 3],
    history: Rect,
    formats: Rect,
    /// The color shown, among those picked, where it is seen whole: where the menu key opens
    /// its menu.
    shown_at: Option<Rect>,
}

fn solid(c: Rgb) -> Color {
    Color::rgba(c.0, c.1, c.2, 1.0)
}

/// The colors as a file of the kind its name says.
pub fn exported(colors: &[Rgb], file: &Path) -> String {
    let kind = file.extension().map(|e| e.to_string_lossy().to_lowercase());
    let each = |f: &dyn Fn(Rgb) -> String| colors.iter().map(|c| f(*c)).collect::<Vec<_>>();
    match kind.as_deref() {
        Some("json") => {
            let all = each(&|c| {
                format!(
                    "  {{ \"name\": \"{}\", \"hex\": \"{}\", \"rgb\": [{}, {}, {}] }}",
                    convert::name(c),
                    convert::hex(c),
                    c.0,
                    c.1,
                    c.2
                )
            });
            format!("[\n{}\n]\n", all.join(",\n"))
        }
        // GIMP's palettes, which Inkscape and Krita read too.
        Some("gpl") => {
            let all = each(&|c| format!("{:3} {:3} {:3}\t{}\n", c.0, c.1, c.2, convert::name(c)));
            format!(
                "GIMP Palette\nName: CrowShell\nColumns: 8\n#\n{}",
                all.concat()
            )
        }
        Some("css") => {
            let mut n = 0;
            let all = colors.iter().map(|c| {
                n += 1;
                let name = convert::name(*c).to_lowercase().replace(' ', "-");
                format!("  --{name}-{n}: {};\n", convert::hex(*c).to_lowercase())
            });
            format!(":root {{\n{}}}\n", all.collect::<String>())
        }
        _ => each(&|c| format!("{}\t{}\n", convert::hex(c), convert::name(c))).concat(),
    }
}

impl Editor {
    pub fn new(r: &Renderer, kept: Colors, saves: bool) -> crow_win32::Result<Self> {
        let color = kept.picked.first().copied().unwrap_or((30, 144, 255));
        let mut e = Self {
            kept,
            color,
            hsv: convert::hsv(color),
            against: (30, 30, 34),
            write: Field::default(),
            name: Field::default(),
            pattern: Field::default(),
            focus: Focus::None,
            adding: false,
            note: None,
            big: r.text_style(FONT_DISPLAY, 20.0, WEIGHT_SEMIBOLD, Align::Leading)?,
            sample: r.text_style(FONT, 24.0, WEIGHT_SEMIBOLD, Align::Center)?,
            saves,
            asked: 0,
            changed: msg::register(CHANGED),
            said: channel(),
            history_scroll: 0.0,
            scroll: 0.0,
            drag: None,
            square: Rect::default(),
            hue: Rect::default(),
            channels: Default::default(),
            history: Rect::default(),
            formats: Rect::default(),
            shown_at: None,
        };
        e.show(color);
        Ok(e)
    }

    /// Another color.
    fn show(&mut self, c: Rgb) {
        self.color = c;
        self.hsv = convert::hsv(c);
        self.write.set(&convert::hex(c));
    }

    /// One that was chosen by its hue and how strong and bright it is.
    fn choose(&mut self, hsv: [f64; 3]) {
        self.hsv = hsv;
        self.color = convert::from_hsv(hsv);
        self.write.set(&convert::hex(self.color));
    }

    fn say(&mut self, what: impl Into<String>) {
        self.note = Some((what.into(), false));
    }

    /// Changes what is kept: other windows of this program may have, too.
    fn keep(&mut self, f: impl FnOnce(&mut Colors)) {
        if self.saves {
            self.kept = Colors::load();
        }
        f(&mut self.kept);
        if self.saves
            && let Err(e) = self.kept.save()
        {
            self.note = Some((format!("Not saved: {e}"), true));
        }
    }

    fn copy(&mut self, cx: &Cx<'_>, pattern: &str) {
        let text = convert::write(pattern, self.color);
        if cx.win.is_none() || cx.copy(&text) {
            self.say(format!("Copied {text}"));
        } else {
            self.note = Some(("The clipboard is busy".into(), true));
        }
    }

    fn move_to(&mut self, x: f32, y: f32) {
        let along = |v: f32, from: f32, length: f32| {
            f64::from(((v - from) / length.max(1.0)).clamp(0.0, 1.0))
        };
        let [h, s, v] = self.hsv;
        match self.drag {
            Some(Drag::Square) => {
                let r = self.square;
                self.choose([h, along(x, r.x, r.w), 1.0 - along(y, r.y, r.h)]);
            }
            Some(Drag::Hue) => {
                let r = self.hue;
                self.choose([along(x, r.x, r.w).min(0.9999) * 360.0, s, v]);
            }
            Some(Drag::Channel(i)) => {
                let to = (along(x, self.channels[i].x, self.channels[i].w) * 255.0).round() as u8;
                let mut c = self.color;
                *[&mut c.0, &mut c.1, &mut c.2][i] = to;
                let gray = convert::hsv(c)[1] == 0.0;
                self.show(c);
                if gray {
                    self.hsv[0] = h; // as it was
                }
            }
            None => {}
        }
    }

    fn pick(&mut self, cx: &Cx<'_>) {
        let exe = std::env::current_exe().unwrap_or_default();
        match crow_win32::shell::run(&exe.to_string_lossy(), PICK_SOON) {
            Ok(()) => {
                if let Some(w) = cx.win {
                    w.hwnd().minimize(); // out of the way
                }
            }
            Err(e) => self.note = Some((format!("It didn't start: {}", e.message()), true)),
        }
    }

    fn use_accent(&mut self) {
        if self.saves {
            let mut s = crow_config::Settings::load();
            s.accent = Some(self.color);
            if let Err(e) = s.save() {
                self.note = Some((format!("Not saved: {e}"), true));
                return;
            }
            crow_ui::glass::load();
            crow_ui::glass::tell();
        }
        self.say("It is CrowShell's accent color now; Settings > Themes has the others");
    }

    fn export(&mut self, cx: &Cx<'_>) {
        let colors = self.kept.picked.clone();
        cx.work(&self.said.0, move || {
            let kinds = [
                ("Text", "*.txt"),
                ("GIMP palette", "*.gpl"),
                ("CSS", "*.css"),
                ("JSON", "*.json"),
            ];
            let picker = Picker {
                what: Pick::Save,
                title: "Save the colors".into(),
                name: "Colors.txt".into(),
                filters: kinds.map(|(n, f)| (n.into(), f.into())).to_vec(),
                ..Default::default()
            };
            let f: PathBuf = match filesapp::pick(&picker) {
                Ok(f) => f.into_iter().next()?,
                Err(e) => return Some(format!("Can't choose a file: {e}")),
            };
            Some(match std::fs::write(&f, exported(&colors, &f)) {
                Ok(()) => format!("Saved as {}", f.display()),
                Err(e) => format!("Not saved: {e}"),
            })
        });
    }

    fn add_format(&mut self) {
        let (name, pattern) = (
            self.name.text.trim().to_string(),
            self.pattern.text.trim().to_string(),
        );
        let wrong = if name.is_empty() {
            "It needs a name"
        } else if pattern.is_empty() {
            "It needs a pattern, such as %ReX%GrX%BlX"
        } else if name.contains(['|', '=']) {
            "Its name can't have | or = in it"
        } else if self.kept.formats().any(|f| f.0.eq_ignore_ascii_case(&name)) {
            "There is one of that name"
        } else if self.kept.own.len() >= OWN {
            "There are as many as there can be"
        } else {
            self.keep(|k| k.own.push((name, pattern)));
            self.adding = false;
            self.focus = Focus::None;
            self.say("Added; a star makes it the one a click on the screen copies");
            return;
        };
        self.note = Some((wrong.into(), true));
    }

    fn click(&mut self, id: Id, cx: &mut Cx<'_>) {
        self.note = None;
        match id {
            PICK => self.pick(cx),
            MORE => {
                let n = self.kept.picked.len();
                let mut all = vec![Entry::Item {
                    id: M_EXPORT,
                    glyph: '\u{E74E}',
                    label: "Save the colors as a file".into(),
                    danger: false,
                }];
                if n > 0 {
                    all.push(Entry::Separator);
                    all.push(Entry::Item {
                        id: M_CLEAR,
                        glyph: '\u{E74D}',
                        label: "Remove all colors".into(),
                        danger: true,
                    });
                }
                cx.menu(all, cx.at);
            }
            KEEP => {
                let c = self.color;
                self.keep(|k| k.add(c));
            }
            USE_ACCENT => self.use_accent(),
            ADD => {
                self.adding = true;
                self.name.set("");
                self.pattern.set("rgb(%Re, %Gr, %Bl)");
                self.focus = Focus::Name;
            }
            ADD_IT => self.add_format(),
            CANCEL => {
                self.adding = false;
                self.focus = Focus::None;
            }
            AGAINST => {
                self.against = self.color;
                self.say("Compared with this one; choose another color now");
            }
            (SHADE, i) => {
                if let Some(c) = convert::shades(self.color, SHADES).get(i) {
                    self.show(*c);
                }
            }
            (SWATCH, i) => {
                if let Some(c) = self.kept.picked.get(i).copied() {
                    self.show(c);
                }
            }
            (FORMAT, i) => {
                let pattern = self.kept.formats().nth(i).map(|f| f.1.to_string());
                if let Some(p) = pattern {
                    self.copy(cx, &p);
                }
            }
            (STAR, i) => {
                let name = self.kept.formats().nth(i).map(|f| f.0.to_string());
                if let Some(n) = name {
                    self.say(format!("A click on the screen copies {n} from now on"));
                    self.keep(|k| k.format = n);
                }
            }
            (REMOVE, i) => {
                let n = i.wrapping_sub(FORMATS.len());
                self.keep(|k| {
                    if n < k.own.len() {
                        let (name, _) = k.own.remove(n);
                        if k.format == name {
                            k.format = FORMATS[0].0.into();
                        }
                    }
                });
            }
            _ => {}
        }
    }

    fn picked(&mut self, what: usize, cx: &mut Cx<'_>) {
        match what {
            M_EXPORT => self.export(cx),
            M_CLEAR => cx.menu(
                vec![
                    Entry::Header(format!("Remove all {} colors?", self.kept.picked.len())),
                    Entry::Item {
                        id: M_CLEAR_SURE,
                        glyph: '\u{E74D}',
                        label: "Remove them".into(),
                        danger: true,
                    },
                ],
                cx.at,
            ),
            M_CLEAR_SURE => self.keep(|k| k.picked.clear()),
            M_REMOVE => {
                if let Some(c) = self.kept.picked.get(self.asked).copied() {
                    self.keep(|k| k.picked.retain(|p| *p != c));
                }
            }
            M_COPY => {
                if let Some(c) = self.kept.picked.get(self.asked).copied() {
                    self.show(c);
                    let p = self.kept.pattern().to_string();
                    self.copy(cx, &p);
                }
            }
            _ => {}
        }
    }

    /// The color before or after in the list.
    fn step(&mut self, by: isize) {
        let now = self.kept.picked.iter().position(|c| *c == self.color);
        let to = match now {
            Some(i) => i.checked_add_signed(by),
            None => Some(0),
        };
        if let Some(c) = to.and_then(|i| self.kept.picked.get(i)).copied() {
            self.show(c);
        }
    }

    fn field(&mut self) -> Option<&mut Field> {
        match self.focus {
            Focus::None => None,
            Focus::Write => Some(&mut self.write),
            Focus::Name => Some(&mut self.name),
            Focus::Pattern => Some(&mut self.pattern),
        }
    }

    /// The field was typed in.
    fn written(&mut self) {
        if self.focus == Focus::Write
            && let Some(c) = convert::read(&self.write.text)
        {
            self.color = c;
            self.hsv = convert::hsv(c);
        }
    }

    fn key(&mut self, vk: u16, cx: &mut Cx<'_>) -> bool {
        let ctrl = cx.mods.ctrl;
        if vk == VK_ESCAPE.0 {
            match self.focus {
                _ if self.adding => self.click(CANCEL, cx),
                Focus::None => cx.close(),
                _ => self.focus = Focus::None,
            }
            return true;
        }
        if vk == VK_RETURN.0 {
            match self.focus {
                Focus::Write => {
                    if convert::read(&self.write.text).is_none() {
                        self.note = Some(("A color such as #1E90FF or 30, 144, 255".into(), true));
                    } else {
                        let c = self.color;
                        self.show(c);
                        self.keep(|k| k.add(c));
                    }
                }
                Focus::Name | Focus::Pattern => self.add_format(),
                Focus::None => {
                    let p = self.kept.pattern().to_string();
                    self.copy(cx, &p);
                }
            }
            return true;
        }
        if vk == VK_TAB.0 {
            self.focus = match self.focus {
                Focus::Name => Focus::Pattern,
                Focus::Pattern => Focus::Name,
                _ if self.adding => Focus::Name,
                Focus::Write => Focus::None,
                Focus::None => Focus::Write,
            };
            return true;
        }
        if let Some(f) = self.field()
            && f.key(vk, cx)
        {
            self.written();
            return true;
        }
        if self.focus != Focus::None {
            return false;
        }
        match vk {
            _ if vk == VK_DOWN.0 => self.step(1),
            _ if vk == VK_UP.0 => self.step(-1),
            0x43 if ctrl => {
                let p = self.kept.pattern().to_string(); // C
                self.copy(cx, &p);
            }
            0x56 if ctrl => {
                let text = cx.win.and_then(crow_win32::clipboard::get_text); // V
                match text.as_deref().and_then(convert::read) {
                    Some(c) => self.show(c),
                    None => self.note = Some(("That is no color".into(), true)),
                }
            }
            0x2E => {
                let c = self.color; // Delete
                self.keep(|k| k.picked.retain(|p| *p != c));
            }
            _ => return false,
        }
        true
    }

    // --- Drawing ---

    fn draw_history(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        let b = Rect::new(r.x, r.y, r.w, 36.0);
        ui.button(b, "Pick", PICK, Kind::Primary);
        let area = Rect::new(
            r.x,
            b.bottom() + 12.0,
            r.w,
            r.bottom() - b.bottom() - 12.0 - 40.0,
        );
        self.history = area;
        let n = self.kept.picked.len();
        let gap = r.w - 2.0 * CELL;
        let h = n.div_ceil(2) as f32 * (CELL + gap) - gap;
        let far = (h - area.h).max(0.0);
        self.history_scroll = self.history_scroll.clamp(0.0, far);
        if n == 0 {
            let t = Rect::new(area.x, area.y + 4.0, area.w, 90.0);
            ui.text("Colors you pick come here.", &st.wrap, t, FAINT);
        }
        let (picked, color, scroll) = (&self.kept.picked, self.color, self.history_scroll);
        let cell = |i: usize| {
            let x = area.x + (i % 2) as f32 * (CELL + gap);
            let y = area.y + (i / 2) as f32 * (CELL + gap) - scroll;
            Rect::new(x, y, CELL, CELL)
        };
        let shown = picked.iter().position(|c| *c == color).map(cell);
        self.shown_at = shown.filter(|r| r.y >= area.y && r.bottom() <= area.bottom());
        ui.clip(area.inset(-3.0, -3.0), |ui| {
            for (i, c) in picked.iter().enumerate() {
                let at = cell(i);
                ui.c.fill_round_rect(at, 10.0, solid(*c));
                let id = (SWATCH, i);
                if *c == color {
                    ui.c.stroke_round_rect(at.inset(-2.0, -2.0), 12.0, TEXT, 2.0);
                } else {
                    let a = if ui.hot(id) { 0.7 } else { 0.18 };
                    let edge = Color::rgba(255, 255, 255, a);
                    ui.c.stroke_round_rect(at.inset(0.5, 0.5), 9.5, edge, 1.0);
                }
                ui.hit(at, id);
            }
        });
        let m = Rect::new(r.x, r.bottom() - 30.0, r.w, 30.0);
        ui.icon(m, '\u{E712}', MORE, Kind::Flat(false));
    }

    fn knob(ui: &mut Ui<'_, '_>, x: f32, y: f32, fill: Color) {
        ui.c.fill_ellipse(x, y, 8.0, 8.0, fill);
        ui.c.stroke_ellipse(x, y, 8.0, 8.0, TEXT, 2.5);
        ui.c.stroke_ellipse(x, y, 9.5, 9.5, Color::rgba(0, 0, 0, 0.45), 1.0);
    }

    fn draw_color(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        let c = self.color;
        let card = Rect::new(r.x, r.y, r.w, 92.0);
        ui.c.fill_round_rect(card, 14.0, solid(c));
        let ink = solid(convert::on(c));
        let t = Rect::new(card.x + 18.0, card.y + 16.0, card.w - 36.0, 32.0);
        ui.text(convert::name(c), &self.big, t, ink);
        let t = Rect::new(card.x + 18.0, card.y + 50.0, card.w - 36.0, 22.0);
        ui.text(&convert::hex(c), &st.body, t, ink.with_alpha(0.85));

        // Darker and lighter.
        let mut y = card.bottom() + 10.0;
        let all = convert::shades(c, SHADES);
        let one = r.w / all.len() as f32;
        for (i, s) in all.iter().enumerate() {
            let at = Rect::new(r.x + i as f32 * one, y, one - 3.0, 34.0);
            ui.c.fill_round_rect(at, 7.0, solid(*s));
            if i == SHADES {
                let dot = solid(convert::on(*s));
                ui.c.fill_ellipse(at.x + at.w / 2.0, at.y + 17.0, 3.0, 3.0, dot);
            } else {
                let id = (SHADE, i);
                if ui.hot(id) {
                    ui.c.stroke_round_rect(at.inset(1.0, 1.0), 6.0, TEXT, 2.0);
                }
                ui.hit(at, id);
            }
        }
        y += 34.0 + 12.0;

        // The square, the hue and the three parts; what is left goes to the square.
        let below = 14.0 + 14.0 + 12.0 + 3.0 * 24.0 + 14.0 + 32.0 + 12.0 + 34.0;
        let h = (r.bottom() - y - below).max(60.0);
        let [hue, sat, val] = self.hsv;
        let full = solid(convert::from_hsv([hue, 1.0, 1.0]));
        let q = Rect::new(r.x, y, r.w, h);
        self.square = q;
        let (white, black) = (solid((255, 255, 255)), solid((0, 0, 0)));
        ui.c.fill_round_rects_linear(&[q], 8.0, (q.x, q.y), (q.right(), q.y), white, full);
        ui.c.fill_round_rect_vgradient(q, 8.0, black.with_alpha(0.0), black);
        ui.hit(q, SQUARE);
        let (kx, ky) = (q.x + sat as f32 * q.w, q.y + (1.0 - val as f32) * q.h);
        Self::knob(ui, kx, ky, solid(c));
        y = q.bottom() + 14.0;
        let bar = Rect::new(r.x, y, r.w, 14.0);
        self.hue = bar;
        let w = bar.w / 6.0;
        for i in 0..6 {
            let x = bar.x + i as f32 * w;
            let part = Rect::new(x, bar.y, if i < 5 { w + 1.0 } else { w }, bar.h);
            let at = |k: i32| solid(convert::from_hsv([f64::from(k) * 60.0, 1.0, 1.0]));
            ui.c.fill_round_rects_linear(
                &[part],
                0.0,
                (x, bar.y),
                (x + w, bar.y),
                at(i),
                at(i + 1),
            );
        }
        ui.hit(bar.inset(-4.0, -5.0), HUE);
        Self::knob(ui, bar.x + (hue / 360.0) as f32 * bar.w, bar.y + 7.0, full);
        y += 14.0 + 12.0;

        for (i, (label, v)) in [("R", c.0), ("G", c.1), ("B", c.2)].iter().enumerate() {
            let at = Rect::new(r.x, y, r.w, 24.0);
            ui.text(label, &st.small, Rect::new(at.x, y, 16.0, 24.0), MUTED);
            let line = Rect::new(at.x + 18.0, y + 8.0, at.w - 18.0 - 40.0, 8.0);
            self.channels[i] = line;
            let with = |v: u8| {
                let mut c = c;
                *[&mut c.0, &mut c.1, &mut c.2][i] = v;
                solid(c)
            };
            let (from, to) = ((line.x, line.y), (line.right(), line.y));
            ui.c.fill_round_rects_linear(&[line], 4.0, from, to, with(0), with(255));
            let x = line.x + f32::from(*v) / 255.0 * line.w;
            Self::knob(ui, x, y + 12.0, solid(c));
            ui.hit(line.inset(-8.0, -8.0), (CHANNEL, i));
            let t = Rect::new(at.right() - 34.0, y, 34.0, 24.0);
            ui.text(&v.to_string(), &st.small_r, t, TEXT);
            y += 24.0;
        }
        y += 14.0;
        let f = Rect::new(r.x, y, r.w, 32.0);
        let focused = self.focus == Focus::Write;
        self.write.draw(
            ui,
            f,
            WRITE,
            focused,
            "A color: #1E90FF, 30 144 255, tomato",
        );
        y += 32.0 + 12.0;
        let kept = self.kept.picked.contains(&c);
        let w = ui.button_w("Keep it").max(84.0);
        let b = Rect::new(r.x, y, w, 34.0);
        let kind = if kept { Kind::Off } else { Kind::Normal };
        ui.button(b, if kept { "Kept" } else { "Keep it" }, KEEP, kind);
        let b = Rect::new(b.right() + 8.0, y, r.right() - b.right() - 8.0, 34.0);
        ui.button(b, "Use as accent color", USE_ACCENT, Kind::Normal);
    }

    fn draw_formats(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        let t = Rect::new(r.x + 10.0, r.y, r.w - 120.0, 30.0);
        ui.text("Click one to copy it", &st.strong, t, MUTED);
        let w = ui.button_w("Your own");
        let b = Rect::new(r.right() - w, r.y, w, 30.0);
        ui.button(b, "Your own", ADD, Kind::Normal);
        let area = Rect::new(r.x, r.y + 38.0, r.w, r.h - 38.0);
        self.formats = area;
        let all: Vec<(String, String)> = self
            .kept
            .formats()
            .map(|(n, p)| (n.to_string(), convert::write(p, self.color)))
            .collect();
        let h = all.len() as f32 * LINE;
        let far = (h - area.h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, far);
        let (scroll, chosen) = (self.scroll, self.kept.format.clone());
        ui.clip(area, |ui| {
            for (i, (name, value)) in all.iter().enumerate() {
                let at = Rect::new(area.x, area.y + i as f32 * LINE - scroll, area.w, LINE);
                if at.bottom() < area.y || at.y > area.bottom() {
                    continue;
                }
                let (id, star, gone) = ((FORMAT, i), (STAR, i), (REMOVE, i));
                let over = ui.hot(id) || ui.hot(star) || ui.hot(gone);
                if over {
                    let a = if ui.held(id) { 0.06 } else { 0.1 };
                    let bg = Color::rgba(255, 255, 255, a);
                    ui.c.fill_round_rect(at.inset(0.0, 1.0), 7.0, bg);
                }
                ui.hit(at, id);
                let t = Rect::new(at.x + 10.0, at.y, 76.0, at.h);
                ui.text(name, &st.small, t, MUTED);
                let mut right = at.right() - 4.0;
                let usual = *name == chosen;
                let s = Rect::new(right - 26.0, at.y, 26.0, at.h);
                if usual {
                    ui.glyph('\u{E735}', &st.glyph_small, s, ACCENT);
                } else if over {
                    ui.glyph('\u{E734}', &st.glyph_small, s, MUTED);
                    ui.hit(s, star);
                }
                right -= 28.0;
                if i >= FORMATS.len() && over {
                    let s = Rect::new(right - 26.0, at.y, 26.0, at.h);
                    ui.glyph('\u{E74D}', &st.glyph_small, s, MUTED);
                    ui.hit(s, gone);
                    right -= 28.0;
                }
                let x = at.x + 90.0;
                ui.text(value, &st.body, Rect::new(x, at.y, right - x, at.h), TEXT);
            }
        });
        if far > 0.0 {
            ui.scrollbar(area, scroll / far, area.h / h, (u16::MAX - 1, 0));
        }
    }

    fn draw_adding(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        let t = Rect::new(r.x, r.y, r.w, 30.0);
        ui.text("A format of your own", &st.strong, t, MUTED);
        let mut y = r.y + 36.0;
        let f = Rect::new(r.x, y, r.w, 32.0);
        self.name
            .draw(ui, f, NAME, self.focus == Focus::Name, "Its name");
        y += 40.0;
        let f = Rect::new(r.x, y, r.w, 32.0);
        let focused = self.focus == Focus::Pattern;
        self.pattern
            .draw(ui, f, PATTERN, focused, "Its pattern, such as %ReX%GrX%BlX");
        y += 40.0;
        let t = Rect::new(r.x + 10.0, y, r.w - 20.0, 24.0);
        let sample = convert::write(&self.pattern.text, self.color);
        ui.text(&sample, &st.body, t, TEXT);
        y += 32.0;
        for (code, says) in HELP {
            let t = Rect::new(r.x + 10.0, y, 136.0, 20.0);
            ui.text(code, &st.small, t, ACCENT);
            let t = Rect::new(r.x + 150.0, y, r.w - 150.0, 20.0);
            ui.text(says, &st.small, t, MUTED);
            y += 21.0;
        }
        y += 10.0;
        let b = Rect::new(r.x, y, 90.0, 34.0);
        ui.button(b, "Add it", ADD_IT, Kind::Primary);
        let b = Rect::new(b.right() + 8.0, y, 90.0, 34.0);
        ui.button(b, "Cancel", CANCEL, Kind::Normal);
    }

    fn draw_contrast(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        ui.c.fill_round_rect(r, 12.0, Color::rgba(255, 255, 255, 0.05));
        let x = r.x + 14.0;
        let t = Rect::new(x, r.y + 8.0, 100.0, 20.0);
        ui.text("As text on", &st.strong, t, MUTED);
        let t = Rect::new(x + 90.0, r.y + 8.0, r.w - 118.0, 20.0);
        let says = "click the third to compare with this color";
        ui.text(says, &st.small_r, t, FAINT);
        let w = (r.w - 28.0 - 16.0) / 3.0;
        let all = [(255, 255, 255), (0, 0, 0), self.against];
        for (i, bg) in all.iter().enumerate() {
            let at = Rect::new(x + i as f32 * (w + 8.0), r.y + 34.0, w, 50.0);
            ui.c.fill_round_rect(at, 9.0, solid(*bg));
            let hot = i == 2 && ui.hot(AGAINST);
            let a = if hot { 0.8 } else { 0.16 };
            let edge = Color::rgba(255, 255, 255, a);
            ui.c.stroke_round_rect(at.inset(0.5, 0.5), 8.5, edge, 1.0);
            if i == 2 {
                ui.hit(at, AGAINST);
            }
            ui.text("Aa Text", &self.sample, at, solid(self.color));
            let k = convert::contrast(self.color, *bg);
            let t = Rect::new(at.x, at.bottom() + 4.0, at.w, 18.0);
            ui.text(&format!("{k:.2} : 1"), &st.small_c, t, TEXT);
            let t = Rect::new(at.x, at.bottom() + 21.0, at.w, 18.0);
            let color = match k {
                k if k >= 4.5 => GREEN,
                k if k >= 3.0 => AMBER,
                _ => MUTED,
            };
            ui.text(convert::grade(k), &st.small_c, t, color);
        }
    }
}

impl App for Editor {
    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let t = Rect::new(18.0, 4.0, 120.0, 36.0);
        ui.text("Colors", &st.heading, t, TEXT);
        if let Some((note, bad)) = &self.note {
            let t = Rect::new(120.0, 4.0, w - 300.0, 36.0);
            ui.text(note, &st.small, t, if *bad { AMBER } else { MUTED });
        }
        let bottom = h - PAD;
        let left = Rect::new(PAD, TOP, HISTORY_W, bottom - TOP);
        self.draw_history(ui, left);
        let middle = Rect::new(left.right() + 20.0, TOP, MIDDLE_W, bottom - TOP);
        self.draw_color(ui, middle);
        let x = middle.right() + 20.0;
        let right = Rect::new(x, TOP, w - PAD - x, bottom - TOP);
        if self.adding {
            self.draw_adding(ui, right);
            return;
        }
        let list = Rect::new(right.x, right.y, right.w, right.h - CONTRAST_H - 10.0);
        self.draw_formats(ui, list);
        let c = Rect::new(right.x, right.bottom() - CONTRAST_H, right.w, CONTRAST_H);
        self.draw_contrast(ui, c);
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Down {
                x,
                y,
                id,
                button: Button::Left,
                clicks,
            } => {
                self.drag = match id {
                    Some(SQUARE) => Some(Drag::Square),
                    Some(HUE) => Some(Drag::Hue),
                    Some((CHANNEL, i)) => Some(Drag::Channel(i)),
                    _ => None,
                };
                let focus = match id {
                    Some(WRITE) => Focus::Write,
                    Some(NAME) => Focus::Name,
                    Some(PATTERN) => Focus::Pattern,
                    _ => Focus::None,
                };
                if focus != Focus::None || !self.adding {
                    self.focus = focus;
                }
                if focus != Focus::None
                    && let Some(f) = self.field()
                {
                    f.press(x, clicks, cx);
                    return true;
                }
                if self.drag.is_some() {
                    self.note = None;
                    self.move_to(x, y);
                    return true;
                }
                false
            }
            Ev::Down {
                id: Some((SWATCH, i)),
                button: Button::Right,
                ..
            } => {
                self.asked = i;
                let item = |id, glyph, label: &str, danger| Entry::Item {
                    id,
                    glyph,
                    label: label.into(),
                    danger,
                };
                let all = vec![
                    item(M_COPY, '\u{E8C8}', "Copy", false),
                    item(M_REMOVE, '\u{E74D}', "Remove", true),
                ];
                cx.menu(all, cx.at);
                true
            }
            Ev::Move { x, y } => {
                if self.drag.is_some() {
                    self.move_to(x, y);
                    return true;
                }
                self.field().is_some_and(|f| f.moved(x, cx))
            }
            Ev::Up { .. } | Ev::Leave => {
                if let Some(f) = self.field() {
                    f.release();
                }
                self.drag.take().is_some()
            }
            Ev::Click(id) => {
                self.click(id, cx);
                true
            }
            Ev::Picked(what) => {
                self.picked(what, cx);
                true
            }
            Ev::Wheel { x, y, notches, .. } => {
                let by = crow_win32::wheel::by(notches, 60.0, self.formats.h);
                if self.history.contains(x, y) {
                    self.history_scroll -= by;
                } else if self.formats.contains(x, y) {
                    self.scroll -= by;
                } else {
                    return false;
                }
                true
            }
            Ev::Key(vk) => self.key(vk, cx),
            Ev::Char(c) => {
                let win = cx.win;
                let typed = self.field().is_some_and(|f| f.char(c, win));
                if typed {
                    self.written();
                }
                typed
            }
            Ev::Ready => {
                while let Ok(s) = self.said.1.try_recv() {
                    self.say(s);
                }
                true
            }
            Ev::Posted(m) if m.id == self.changed && m.id != 0 => {
                if self.saves {
                    self.kept = Colors::load();
                }
                if m.wparam & 1 != 0
                    && let Some(c) = self.kept.picked.first().copied()
                {
                    self.show(c);
                }
                if m.wparam & 2 != 0
                    && let Some(w) = cx.win
                {
                    w.hwnd().restore();
                    w.hwnd().activate();
                }
                true
            }
            _ => false,
        }
    }

    /// The menu of the color shown, among those picked.
    fn menu_at(&self) -> Option<(f32, f32)> {
        self.shown_at.map(|r| (r.x + r.w / 2.0, r.y + r.h / 2.0))
    }

    fn cursor(&self, _: f32, _: f32, over: Option<Id>) -> crow_win32::cursor::Cursor {
        use crow_win32::cursor::Cursor;
        match over {
            Some(WRITE | NAME | PATTERN) => Cursor::Text,
            Some(SQUARE) => Cursor::Cross,
            _ => Cursor::Arrow,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> Editor {
        let r = Renderer::new().unwrap();
        let kept = Colors {
            picked: vec![(255, 0, 0), (0, 128, 0)],
            ..Default::default()
        };
        Editor::new(&r, kept, false).unwrap()
    }

    #[test]
    fn colors_are_chosen() {
        let mut e = editor();
        assert_eq!(e.color, (255, 0, 0));
        e.step(1);
        assert_eq!((e.color, e.write.text.as_str()), ((0, 128, 0), "#008000"));
        e.step(1);
        assert_eq!(e.color, (0, 128, 0));
        e.square = Rect::new(100.0, 100.0, 200.0, 100.0);
        e.drag = Some(Drag::Square);
        // Down to black and up again keeps the hue.
        e.move_to(150.0, 300.0);
        assert_eq!(e.color, (0, 0, 0));
        e.move_to(900.0, 100.0);
        assert_eq!(e.color, (0, 255, 0));
        e.channels[2] = Rect::new(0.0, 0.0, 255.0, 8.0);
        e.drag = Some(Drag::Channel(2));
        e.move_to(51.0, 0.0);
        assert_eq!(e.color, (0, 255, 51));
        e.focus = Focus::Write;
        e.write.set("tomato");
        e.written();
        assert_eq!(e.color, (255, 99, 71));
    }

    #[test]
    fn formats_of_ones_own() {
        let mut e = editor();
        e.name.set("RGB");
        e.pattern.set("%Re");
        e.add_format();
        assert!(e.kept.own.is_empty()); // there is one of that name
        e.name.set("Mine");
        e.add_format();
        assert_eq!(e.kept.own, [("Mine".to_string(), "%Re".to_string())]);
        e.kept.format = "Mine".into();
        let n = FORMATS.len();
        e.keep(|k| {
            k.own.remove(0);
        });
        assert_eq!(e.kept.formats().count(), n);
        assert_eq!(e.kept.pattern(), FORMATS[0].1);
    }

    #[test]
    fn the_menu_key_opens_the_shown_colors_menu() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut e = editor();
        let out = std::env::temp_dir().join(format!("crow-colors-menu-{}.png", std::process::id()));
        let mut asked = Vec::new();
        crow_ui::app::snapshot(&out.to_string_lossy(), SIZE, &r, &mut e, |d| {
            // Red is shown: its Copy and Remove, and the menu is about it.
            asked.push(d.menu_key().map(|m| m.len()));
            asked.push(Some(d.app.asked));
            d.app.step(1);
            let _ = d.draw();
            d.menu_key();
            asked.push(Some(d.app.asked));
            // A color that was not picked has no menu.
            d.app.show((1, 2, 3));
            let _ = d.draw();
            asked.push(d.menu_key().map(|m| m.len()));
        })
        .unwrap();
        let _ = std::fs::remove_file(&out);
        assert_eq!(asked, [Some(2), Some(0), Some(1), None]);
    }

    #[test]
    fn files_of_colors() {
        let c = [(255, 0, 0), (30, 144, 255)];
        let of = |name: &str| exported(&c, Path::new(name));
        assert_eq!(of("a.txt"), "#FF0000\tRed\n#1E90FF\tDodger blue\n");
        assert!(of("a.JSON").contains("\"hex\": \"#1E90FF\", \"rgb\": [30, 144, 255] }\n]"));
        assert!(of("a.gpl").starts_with("GIMP Palette\n"));
        assert!(of("a.gpl").contains(" 30 144 255\tDodger blue\n"));
        assert!(of("a.css").contains("  --dodger-blue-2: #1e90ff;\n}"));
    }
}
