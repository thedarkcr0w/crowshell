//! The forms of the Disks tool: what one fills in before a partition is formatted, made,
//! resized or deleted. What deletes something also wants the drive's name typed, and two
//! clicks.

use crow_render::Rect;
use crow_theme::window::CARD;
use crow_theme::{ACCENT, AMBER, MUTED, RED, TEXT};
use crow_win32::Win;
use crow_win32::msg::VK_TAB;
use crow_win32::partition::{FILE_SYSTEMS, Target};

use crate::kit::{self, Armed, Button, Cx, Field, Id, Kind, Typed, Ui, button, utf16};

/// What a form is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    Format,
    Delete,
    Resize,
    New,
    /// A new virtual disk.
    Image,
}

impl What {
    /// Everything on it goes.
    fn deletes(self) -> bool {
        matches!(self, What::Format | What::Delete)
    }

    fn verb(self) -> &'static str {
        match self {
            What::Format => "Format",
            What::Delete => "Delete",
            What::Resize => "Resize",
            What::New => "Make it",
            What::Image => "Choose where\u{2026}",
        }
    }
}

/// The ids of a form's things, for clicks.
#[derive(Clone, Copy)]
pub struct Ids {
    /// Field `i`, file system `i`.
    pub field: u16,
    pub fs: u16,
    pub full: Id,
    pub go: Id,
    pub cancel: Id,
}

pub struct Form {
    pub what: What,
    /// None for a new virtual disk.
    pub target: Option<Target>,
    title: String,
    text: String,
    fields: Vec<(String, Field)>,
    focus: usize,
    /// Its place in [`FILE_SYSTEMS`].
    pub fs: usize,
    /// Looks for bad places too.
    pub full: bool,
    /// What has to be typed in the last field.
    word: Option<String>,
}

const NAME: &str = "Name";
const SIZE: &str = "Size, in GB";

impl Form {
    fn new(what: What, target: Option<Target>, title: String, text: String) -> Self {
        Self {
            what,
            target,
            title,
            text,
            fields: Vec::new(),
            focus: 0,
            fs: 0,
            full: false,
            word: None,
        }
    }

    fn with(mut self, label: impl Into<String>, text: &str) -> Self {
        self.fields.push((label.into(), Field::with(text)));
        self
    }

    /// The drive's name has to be typed.
    fn sure(self, word: &str) -> Self {
        let mut f = self.with(format!("Type {word} to go on"), "");
        f.word = Some(word.to_string());
        f
    }

    /// `name` is what the drive is called; `word` what is typed.
    pub fn format(t: Target, name: &str, label: &str, word: &str) -> Self {
        let text = "Everything on it is gone then, and nothing brings it back.";
        Self::new(What::Format, Some(t), format!("Format {name}"), text.into())
            .with(NAME, label)
            .sure(word)
    }

    pub fn delete(t: Target, name: &str, word: &str) -> Self {
        let text = "The partition and everything on it are gone then, and nothing brings \
                    them back.";
        Self::new(What::Delete, Some(t), format!("Delete {name}"), text.into()).sure(word)
    }

    pub fn resize(t: Target, name: &str, now: u64, limits: (u64, u64)) -> Self {
        let text = format!(
            "From {} to {}. What is on it stays.",
            kit::size(limits.0),
            kit::size(limits.1)
        );
        Self::new(What::Resize, Some(t), format!("Resize {name}"), text).with(SIZE, &gb(now))
    }

    pub fn make(t: Target, most: u64) -> Self {
        let text = format!("At most {}. It gets a letter.", kit::size(most));
        Self::new(What::New, Some(t), "New partition".into(), text)
            .with(SIZE, &gb(most))
            .with(NAME, "")
    }

    pub fn image() -> Self {
        let text = "A file that is a drive. It grows as it is filled, up to this size.";
        Self::new(What::Image, None, "New virtual disk".into(), text.into()).with(SIZE, "64")
    }

    fn get(&self, label: &str) -> &str {
        let f = self.fields.iter().find(|f| f.0 == label);
        f.map_or("", |f| f.1.text.trim())
    }

    pub fn name(&self) -> String {
        self.get(NAME).to_string()
    }

    /// The size typed, in bytes.
    pub fn size(&self) -> Option<u64> {
        bytes(self.get(SIZE))
    }

    pub fn file_system(&self) -> &'static str {
        FILE_SYSTEMS[self.fs.min(FILE_SYSTEMS.len() - 1)]
    }

    fn formats(&self) -> bool {
        matches!(self.what, What::Format | What::New)
    }

    /// All is filled in.
    pub fn ready(&self) -> bool {
        if let Some(w) = &self.word {
            return self
                .fields
                .last()
                .is_some_and(|f| f.1.text.trim().to_lowercase() == w.to_lowercase());
        }
        self.size().is_some()
    }

    /// A click on the button that does it: whether it was the last one needed.
    pub fn press(&self, armed: &mut Armed) -> bool {
        self.ready() && armed.press("form", if self.what.deletes() { 2 } else { 1 })
    }

    fn text_h(&self, ui: &Ui<'_, '_>, w: f32) -> f32 {
        let st = &ui.st.wrap_small;
        ui.r.measure_height(&utf16(&self.text), st, w).ceil()
    }

    pub fn height(&self, ui: &Ui<'_, '_>, w: f32) -> f32 {
        let fs = if self.formats() { 40.0 } else { 0.0 };
        let full = if self.what == What::Format { 40.0 } else { 0.0 };
        12.0 + 24.0
            + self.text_h(ui, w - 32.0)
            + 10.0
            + self.fields.len() as f32 * 60.0
            + fs
            + full
            + 44.0
    }

    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, r: Rect, armed: &Armed, ids: Ids) {
        let deletes = self.what.deletes();
        ui.c.fill_round_rect(r, 12.0, CARD);
        let edge = if deletes { RED } else { ACCENT };
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, edge, 1.0);
        let st = ui.st;
        let (x, w) = (r.x + 16.0, r.w - 32.0);
        let mut y = r.y + 12.0;
        ui.text(&self.title, &st.strong, Rect::new(x, y, w, 22.0), TEXT);
        y += 24.0;
        let h = self.text_h(ui, w);
        let tint = if deletes { AMBER } else { MUTED };
        ui.text(
            &self.text,
            &st.wrap_small,
            Rect::new(x, y, w, h + 2.0),
            tint,
        );
        y += h + 10.0;
        for (i, (label, f)) in self.fields.iter_mut().enumerate() {
            ui.text(label, &st.small, Rect::new(x, y, w, 18.0), MUTED);
            let at = Rect::new(x, y + 19.0, w, 34.0);
            let hint = if label == NAME { "None" } else { "" };
            f.draw(ui, at, Id::Ctl(ids.field, i), i == self.focus, None, hint);
            y += 60.0;
        }
        if self.formats() {
            let list: Vec<Button> = FILE_SYSTEMS
                .iter()
                .enumerate()
                .map(|(i, f)| button(None, *f, Id::Ctl(ids.fs, i), Kind::Toggle(i == self.fs)))
                .collect();
            ui.buttons_left(x, y, 32.0, &list);
            y += 40.0;
        }
        if self.what == What::Format {
            let label = "Look for bad places too (takes long)";
            let b = button(None, label, ids.full, Kind::Toggle(self.full));
            ui.buttons_left(x, y, 32.0, &[b]);
        }
        let (label, kind) = match (self.ready(), armed.level("form") > 0) {
            (false, _) => (self.what.verb(), Kind::Off),
            (true, true) => ("Really? It can't be undone", Kind::Danger),
            (true, false) if deletes => (self.what.verb(), Kind::Danger),
            _ => (self.what.verb(), Kind::Primary),
        };
        let list = [
            button(None, "Cancel", ids.cancel, Kind::Normal),
            button(None, label, ids.go, kind),
        ];
        ui.buttons_right(x + w, r.bottom() - 44.0, 32.0, &list);
    }

    pub fn click_field(&mut self, i: usize, cx: &Cx<'_>) {
        if let Some((_, f)) = self.fields.get_mut(i) {
            self.focus = i;
            f.click(cx);
        }
    }

    /// The field that is typed in.
    pub fn focus(&self) -> usize {
        self.focus
    }

    pub fn key(&mut self, vk: u16, shift: bool) -> bool {
        if vk == VK_TAB.0 {
            // From the last one on to the buttons, and back from the first one.
            let to = match shift {
                true => self.focus.checked_sub(1),
                false => Some(self.focus + 1).filter(|i| *i < self.fields.len()),
            };
            self.focus = to.unwrap_or(self.focus);
            return to.is_some();
        }
        match self.fields.get_mut(self.focus) {
            Some((_, f)) => f.key(vk, shift) != Typed::No,
            None => false,
        }
    }

    pub fn char(&mut self, c: char, win: Option<Win>) -> bool {
        match self.fields.get_mut(self.focus) {
            Some((_, f)) if c.is_control() || f.text.chars().count() < 32 => {
                f.char(c, win) != Typed::No
            }
            _ => false,
        }
    }
}

/// Bytes as gigabytes to edit: "931.5".
fn gb(b: u64) -> String {
    // Never more than there is.
    let v = (b as f64 / (1u64 << 30) as f64 * 100.0).floor() / 100.0;
    let t = format!("{v:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// What a number of gigabytes comes to, with a point or a comma.
fn bytes(t: &str) -> Option<u64> {
    let v: f64 = t.trim().replace(',', ".").parse().ok()?;
    (v.is_finite() && v > 0.0 && v < 1e6).then_some((v * (1u64 << 30) as f64) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_travel_as_gigabytes() {
        assert_eq!(gb(1 << 30), "1");
        assert_eq!(gb((1 << 30) * 3 / 2), "1.5");
        assert!(bytes(&gb(999_999_999_999)).unwrap() <= 999_999_999_999);
        assert_eq!(bytes("1,5"), Some((1 << 30) * 3 / 2));
        for bad in ["", "-1", "0", "x", "1e300", "NaN"] {
            assert_eq!(bytes(bad), None, "{bad}");
        }
    }

    #[test]
    fn what_deletes_wants_to_be_sure() {
        let mut f = Form::new(What::Delete, None, String::new(), String::new()).sure("Games");
        let mut armed = Armed::default();
        assert!(!f.ready() && !f.press(&mut armed) && !f.press(&mut armed));
        for c in "game".chars() {
            f.char(c, None);
        }
        assert!(!f.ready());
        f.char('s', None);
        assert!(f.ready());
        assert!(!f.press(&mut armed), "the first click only asks");
        assert!(!f.press(&mut armed), "a double click is one");
        armed.later();
        assert!(f.press(&mut armed));
    }
}
