//! A font's file (`.ttf`, `.otf`, `.ttc`): how it looks in every size, which characters it
//! has, what it says about itself, and Install, for this user. Windows' own is `fontview.exe`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Align, Color, FontFile, Rect, Renderer, TextStyle};
use crow_theme::window::SELECTED;
use crow_theme::{AMBER, FAINT, MUTED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{App, Button, Cx, Ev, Id, Kind, Ui, utf16};
use crow_win32::{fonts, unicode};

use crate::{TITLE_H, model};

pub const SIZE: (f32, f32) = (860.0, 680.0);

const INSTALL: Id = (1, 0);
const TAB: u16 = 2;
const FACE: u16 = 3;
const SAMPLE: Id = (4, 0);
const CHAR: u16 = 5;
const BAR: Id = (6, 0);
const FACE_BAR: Id = (6, 1);

const M: f32 = 24.0;
const CELL: f32 = 50.0;
const SIZES: [f32; 9] = [12.0, 14.0, 18.0, 24.0, 30.0, 36.0, 48.0, 60.0, 72.0];
const PANGRAM: &str = "The quick brown fox jumps over the lazy dog. 0123456789";
const LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz";
const SIGNS: &str = "1234567890 .:,;'\"(!?) +-*/= \u{20AC}$%&@#";

struct Styles {
    title: TextStyle,
    sizes: Vec<TextStyle>,
    letters: TextStyle,
    cell: TextStyle,
    big: TextStyle,
}

/// The family that was installed, or why not.
type Added = Result<String, String>;

pub struct Viewer {
    path: PathBuf,
    file: FontFile,
    face: usize,
    styles: Option<(usize, Styles)>,
    chars: Vec<char>,
    tab: usize,
    sample: Field,
    typing: bool,
    scroll: f32,
    face_scroll: f32,
    /// How much of what is shown does not fit.
    most: f32,
    selected: usize,
    columns: usize,
    list: Rect,
    bar: bool,
    installed: bool,
    busy: bool,
    note: Option<String>,
    done: (Sender<Added>, Receiver<Added>),
}

impl Viewer {
    pub fn new(r: &Renderer, path: &Path) -> crow_win32::Result<Self> {
        let file = r.font_file(path)?;
        let have = r.font_families().unwrap_or_default();
        let has = |n: &str| have.iter().any(|f| f.0.eq_ignore_ascii_case(n));
        let installed = file.faces.iter().all(|f| has(&f.family));
        let sample = file.faces[0].sample.as_deref();
        let sample = sample.filter(|s| s.len() < 120).unwrap_or(PANGRAM);
        let mut v = Self {
            path: path.to_path_buf(),
            face: 0,
            styles: None,
            chars: Vec::new(),
            tab: 0,
            sample: Field::with(sample),
            typing: false,
            scroll: 0.0,
            face_scroll: 0.0,
            most: 0.0,
            selected: 0,
            columns: 1,
            list: Rect::new(0.0, 0.0, 0.0, 0.0),
            bar: false,
            installed,
            busy: false,
            note: None,
            done: channel(),
            file,
        };
        v.choose(0);
        Ok(v)
    }

    pub fn title(&self) -> String {
        let f = &self.file.faces[self.face];
        format!("{} {}", f.family, f.name)
    }

    fn choose(&mut self, face: usize) {
        self.face = face.min(self.file.faces.len() - 1);
        let ranges = self.file.characters(self.face).unwrap_or_default();
        self.chars = model::characters(&ranges);
        self.selected = self.chars.iter().position(|c| *c == 'A').unwrap_or(0);
        self.scroll = 0.0;
    }

    fn make(&mut self, r: &Renderer) {
        if self.styles.as_ref().is_some_and(|s| s.0 == self.face) {
            return;
        }
        let of = |size, align| self.file.style(r, self.face, size, align);
        let make = || -> crow_render::Result<Styles> {
            let sizes: crow_render::Result<Vec<_>> =
                SIZES.iter().map(|s| of(*s, Align::Leading)).collect();
            Ok(Styles {
                title: of(40.0, Align::Leading)?,
                sizes: sizes?,
                letters: of(26.0, Align::Leading)?.untrimmed()?.wrapped()?,
                cell: of(24.0, Align::Center)?.untrimmed()?,
                big: of(92.0, Align::Center)?.untrimmed()?,
            })
        };
        self.styles = make().ok().map(|s| (self.face, s));
    }

    fn install(&mut self, cx: &Cx<'_>) {
        if self.busy || cx.win.is_none() {
            return;
        }
        self.busy = true;
        self.note = None;
        let path = self.path.clone();
        cx.work(&self.done.0, move || {
            Some(fonts::add(&path).map_err(|e| e.message().trim().to_string()))
        });
    }

    // --- Drawing ---

    fn draw_samples(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let Some((_, s)) = &self.styles else { return };
        let w = area.w - 16.0;
        let field = Rect::new(area.x, area.y, w, 36.0);
        self.sample
            .draw(ui, field, SAMPLE, self.typing, "Type something to see it");
        let area = Rect::new(area.x, area.y + 48.0, area.w, area.h - 48.0);
        self.list = area;
        let text = match self.sample.text.trim() {
            "" => PANGRAM.to_string(),
            t => t.to_string(),
        };
        let scroll = self.scroll;
        let mut y = area.y - scroll;
        ui.clip(area, |ui| {
            for t in [LETTERS, SIGNS] {
                let h = ui.r.measure_height(&utf16(t), &s.letters, w);
                ui.text(t, &s.letters, Rect::new(area.x, y, w, h + 2.0), TEXT);
                y += h + 8.0;
            }
            y += 6.0;
            let line = Rect::new(area.x, y, w, 1.0);
            ui.c.fill_rect(line, Color::rgba(255, 255, 255, 0.1));
            y += 12.0;
            for (size, style) in SIZES.iter().zip(&s.sizes) {
                let h = (size * 1.5).max(24.0);
                let label = Rect::new(area.x, y, 34.0, h);
                ui.text(&format!("{size:.0}"), &st.small, label, FAINT);
                let at = Rect::new(area.x + 40.0, y, w - 40.0, h);
                ui.text(&text, style, at, TEXT);
                y += h + 4.0;
            }
            y += 12.0;
            for (label, fact) in &self.file.faces[self.face].facts {
                let short: String = fact.chars().take(600).collect();
                let tw = w - 100.0;
                let h = ui.r.measure_height(&utf16(&short), &st.wrap, tw);
                let at = Rect::new(area.x, y, 96.0, 18.0);
                ui.text(label, &st.small, at, MUTED);
                let at = Rect::new(area.x + 100.0, y, tw, h + 2.0);
                ui.text(&short, &st.wrap, at, TEXT);
                y += h + 8.0;
            }
        });
        let whole = y + scroll - area.y + 12.0;
        self.finish_scroll(ui, area, whole);
    }

    fn finish_scroll(&mut self, ui: &mut Ui<'_, '_>, area: Rect, whole: f32) {
        self.most = (whole - area.h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, self.most);
        let at = self.scroll / self.most.max(1.0);
        ui.scrollbar(area, at, area.h / whole.max(1.0), BAR);
    }

    fn draw_chars(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let Some((_, s)) = &self.styles else { return };
        const PANE: f32 = 190.0;
        let pane = Rect::new(area.right() - 14.0 - PANE, area.y, PANE, 190.0);
        let area = Rect::new(area.x, area.y, area.w - PANE - 28.0, area.h);
        self.list = area;
        let columns = (((area.w - 14.0) / CELL) as usize).max(1);
        self.columns = columns;
        let cell = (area.w - 14.0) / columns as f32;
        let first = (self.scroll / CELL) as usize * columns;
        let last = (((self.scroll + area.h) / CELL) as usize + 1) * columns;
        ui.clip(area, |ui| {
            for i in first..last.min(self.chars.len()) {
                let r = Rect::new(
                    area.x + (i % columns) as f32 * cell,
                    area.y + (i / columns) as f32 * CELL - self.scroll,
                    cell - 3.0,
                    CELL - 3.0,
                );
                ui.plate(r, 8.0, (CHAR, i), Kind::Flat(false));
                if i == self.selected {
                    ui.c.fill_round_rect(r, 8.0, SELECTED);
                }
                let mut b = [0u16; 2];
                let t = self.chars[i].encode_utf16(&mut b);
                ui.c.text(t, &s.cell, r, TEXT);
            }
        });
        if let Some(c) = self.chars.get(self.selected) {
            ui.c.fill_round_rect(pane, 14.0, Color::rgba(0, 0, 0, 0.22));
            let mut b = [0u16; 2];
            let t = c.encode_utf16(&mut b);
            ui.clip(pane, |ui| ui.c.text(t, &s.big, pane, TEXT));
            let mut y = pane.bottom() + 10.0;
            let name = unicode::name(*c as u32).map_or_else(
                || "A sign of this font's own".to_string(),
                |n| crate::readable(&n),
            );
            let h = ui.r.measure_height(&utf16(&name), &st.wrap, PANE).min(54.0);
            let at = Rect::new(pane.x, y, PANE, h + 2.0);
            ui.text(&name, &st.wrap, at, TEXT);
            y += h + 6.0;
            let code = format!("U+{:04X}", *c as u32);
            let at = Rect::new(pane.x, y, PANE, 20.0);
            ui.text(&code, &st.small, at, MUTED);
            let at = Rect::new(pane.x, y + 22.0, PANE, 20.0);
            ui.text("A double click copies it", &st.small, at, FAINT);
        }
        let whole = self.chars.len().div_ceil(columns) as f32 * CELL;
        self.finish_scroll(ui, area, whole);
    }

    /// The fonts of a file that has several. Returns how high they are.
    fn draw_faces(&mut self, ui: &mut Ui<'_, '_>, x: f32, y: f32, w: f32) -> f32 {
        if self.file.faces.len() < 2 {
            return 0.0;
        }
        let st = ui.st;
        let area = Rect::new(x, y, w, 32.0);
        let several = self
            .file
            .faces
            .iter()
            .any(|f| f.family != self.file.faces[0].family);
        let labels: Vec<String> = self
            .file
            .faces
            .iter()
            .map(|f| match several {
                true => format!("{} {}", f.family, f.name),
                false => f.name.clone(),
            })
            .collect();
        let widths: Vec<f32> = labels
            .iter()
            .map(|l| ui.width(l, &st.strong_c) + 26.0)
            .collect();
        let all: f32 = widths.iter().map(|w| w + 6.0).sum();
        self.face_scroll = self.face_scroll.clamp(0.0, (all - w).max(0.0));
        let mut x = x - self.face_scroll;
        let now = self.face;
        ui.hit(area, FACE_BAR);
        ui.clip(area, |ui| {
            for (i, (label, w)) in labels.iter().zip(&widths).enumerate() {
                let r = Rect::new(x, y, *w, 30.0);
                ui.button(r, label, (FACE, i), Kind::Toggle(i == now));
                x += w + 6.0;
            }
        });
        42.0
    }
}

impl App for Viewer {
    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        self.make(ui.r);
        let st = ui.st;
        let (w, h) = ui.size();
        let bar = Rect::new(18.0, 4.0, w - 200.0, 36.0);
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        ui.text(&name, &st.heading, bar, TEXT);

        let right = w - M;
        let button = Rect::new(right - 120.0, TITLE_H + 18.0, 120.0, 34.0);
        let (label, kind) = match (self.busy, self.installed) {
            (true, _) => ("Installing…", Kind::Off),
            (_, true) => ("Installed", Kind::Off),
            _ => ("Install", Kind::Primary),
        };
        ui.button(button, label, INSTALL, kind);
        let head = Rect::new(M, TITLE_H + 2.0, button.x - M - 16.0, 66.0);
        if let Some((_, s)) = &self.styles {
            ui.clip(head, |ui| ui.text(&self.title(), &s.title, head, TEXT));
        }
        let mut y = head.bottom() + 4.0;
        let f = &self.file.faces[self.face];
        let count = self.chars.len();
        let mut under = format!("{} {}, {count} characters", f.family, f.name);
        let mut color = MUTED;
        if let Some(n) = &self.note {
            under = n.clone();
            color = AMBER;
        }
        let at = Rect::new(M, y, w - 2.0 * M, 20.0);
        ui.text(&under, &st.body, at, color);
        y += 32.0;
        y += self.draw_faces(ui, M, y, w - 2.0 * M);
        let mut x = M;
        for (i, label) in ["Sample", "Characters"].into_iter().enumerate() {
            let bw = ui.button_w(label);
            let r = Rect::new(x, y, bw, 30.0);
            ui.button(r, label, (TAB, i), Kind::Flat(self.tab == i));
            x += bw + 6.0;
        }
        y += 42.0;
        let area = Rect::new(M, y, w - 2.0 * M + 14.0, (h - y - 10.0).max(60.0));
        match self.tab {
            0 => self.draw_samples(ui, area),
            _ => self.draw_chars(ui, area),
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Ready => {
                while let Ok(r) = self.done.1.try_recv() {
                    self.busy = false;
                    self.note = Some(match r {
                        Ok(name) => {
                            self.installed = true;
                            format!("{name} is installed, for you")
                        }
                        Err(e) => format!("Not installed: {e}"),
                    });
                }
            }
            Ev::Click(INSTALL) => self.install(cx),
            Ev::Click((TAB, i)) => {
                self.tab = i;
                self.scroll = 0.0;
                self.typing = false;
            }
            Ev::Click((FACE, i)) => {
                self.choose(i);
                cx.title(&self.title());
            }
            Ev::Down {
                x,
                y,
                id,
                button: Button::Left,
                clicks,
            } => {
                self.typing = id == Some(SAMPLE);
                match id {
                    Some(SAMPLE) => self.sample.press(x, clicks, cx),
                    Some(BAR) => {
                        self.bar = true;
                        self.drag(y);
                    }
                    Some((CHAR, i)) => {
                        self.selected = i;
                        if clicks == 2
                            && let Some(c) = self.chars.get(i)
                            && cx.copy(&c.to_string())
                        {
                            self.note = Some("Copied".into());
                        }
                    }
                    _ => return false,
                }
            }
            Ev::Move { x, y } => {
                if self.bar {
                    self.drag(y);
                    return true;
                }
                return self.sample.moved(x, cx);
            }
            Ev::Up { .. } | Ev::Leave => {
                self.bar = false;
                self.sample.release();
                return false;
            }
            Ev::Wheel {
                notches, across, ..
            } => {
                let on_faces = matches!(cx.hover, Some((FACE, _) | FACE_BAR));
                if across || on_faces {
                    self.face_scroll -= notches * 80.0;
                } else {
                    self.scroll = (self.scroll - crow_win32::wheel::by(notches, 90.0, self.list.h))
                        .clamp(0.0, self.most);
                }
            }
            Ev::Char(c) if self.typing => {
                self.sample.char(c, cx.win);
            }
            Ev::Key(vk) => return self.key(vk, cx),
            _ => return false,
        }
        true
    }
}

impl Viewer {
    fn drag(&mut self, y: f32) {
        let r = self.list;
        let h = (r.h * r.h / (self.most + r.h)).max(32.0);
        let part = ((y - r.y - h / 2.0) / (r.h - h).max(1.0)).clamp(0.0, 1.0);
        self.scroll = part * self.most;
    }

    fn key(&mut self, vk: u16, cx: &Cx<'_>) -> bool {
        use crow_win32::msg::*;
        if self.typing {
            if vk == VK_ESCAPE.0 {
                self.typing = false;
                return true;
            }
            return self.sample.key(vk, cx);
        }
        let (n, last) = (self.columns, self.chars.len().saturating_sub(1));
        match vk {
            k if k == VK_ESCAPE.0 => cx.close(),
            k if k == VK_TAB.0 => {
                self.tab = 1 - self.tab;
                self.scroll = 0.0;
            }
            k if k == VK_NEXT.0 => self.scroll += self.list.h * 0.9,
            k if k == VK_PRIOR.0 => self.scroll -= self.list.h * 0.9,
            k if k == VK_HOME.0 => self.scroll = 0.0,
            k if k == VK_END.0 => self.scroll = self.most,
            k if self.tab == 1 => {
                self.selected = match k {
                    _ if k == VK_LEFT.0 => self.selected.saturating_sub(1),
                    _ if k == VK_RIGHT.0 => (self.selected + 1).min(last),
                    _ if k == VK_UP.0 => self.selected.saturating_sub(n),
                    _ if k == VK_DOWN.0 => (self.selected + n).min(last),
                    0x43 if cx.mods.ctrl => {
                        if let Some(c) = self.chars.get(self.selected) {
                            cx.copy(&c.to_string());
                        }
                        return true;
                    }
                    _ => return false,
                };
                // Kept in sight.
                let y = (self.selected / n.max(1)) as f32 * CELL;
                self.scroll = self.scroll.min(y).max(y + CELL - self.list.h);
            }
            k if k == VK_UP.0 => self.scroll -= 60.0,
            k if k == VK_DOWN.0 => self.scroll += 60.0,
            _ => return false,
        }
        self.scroll = self.scroll.clamp(0.0, self.most);
        true
    }
}

/// Whether an argument is a font's file.
pub fn is_font(arg: &str) -> bool {
    let ext = Path::new(arg).extension().unwrap_or_default();
    let ext = ext.to_string_lossy().to_lowercase();
    ["ttf", "otf", "ttc", "otc"].contains(&ext.as_str())
}

/// For snapshots: the file an argument names, in the Fonts folder if it is nowhere else.
pub fn find(arg: &str) -> PathBuf {
    let p = std::path::absolute(arg).unwrap_or_else(|_| PathBuf::from(arg));
    let windows = std::env::var_os("SystemRoot").unwrap_or_default();
    let there = Path::new(&windows).join("Fonts").join(arg);
    if !p.is_file() && there.is_file() {
        return there;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_a_font() {
        let r = Renderer::new().unwrap();
        let mut v = Viewer::new(&r, &find("arial.ttf")).unwrap();
        assert!(v.installed && v.chars.len() > 500);
        assert!(v.title().starts_with("Arial"));
        v.make(&r);
        assert!(v.styles.is_some());
        assert!(is_font("a/B.TTF") && !is_font("a.txt"));
    }
}
