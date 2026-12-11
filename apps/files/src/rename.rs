//! Changing a name in place: what is being renamed and, for the desktop, the edit box under
//! the icon. As on Windows' desktop, the box is as wide as the name needs, up to the width of
//! the label, centered under the icon; longer names wrap and the box grows downward. Only
//! lengths are worked out here (the caller measures text), so it is unit tested.

use std::ops::Range;
use std::path::{Path, PathBuf};

use crow_render::Rect;

use crate::pathbar::PathEdit;

pub struct Rename {
    pub path: PathBuf,
    pub edit: PathEdit,
    /// The end of the file's name that is not shown (".lnk"), kept when it is renamed.
    hidden: String,
    /// Files that get the same name, with numbers.
    pub others: Vec<PathBuf>,
    /// The ending that was asked about.
    asked: Option<String>,
}

/// The endings of a file before and after, where they are different ones. Windows goes by
/// them, so a file with another one may not open any more. (Pure; unit tested.)
fn endings(from: &Path, name: &str) -> Option<(String, String)> {
    let of = |p: &Path| p.extension().map(|e| e.to_string_lossy().into_owned());
    let before = of(from)?;
    let after = of(Path::new(name.trim_end_matches([' ', '.']))).unwrap_or_default();
    (before.to_lowercase() != after.to_lowercase()).then_some((before, after))
}

impl Rename {
    /// The whole name, all of it selected.
    pub fn new(path: PathBuf, name: String) -> Self {
        Self {
            path,
            edit: PathEdit::new(name),
            hidden: String::new(),
            others: Vec::new(),
            asked: None,
        }
    }

    /// As in Explorer: the name as it is `shown` there, selected without its extension.
    pub fn shown_as(path: PathBuf, name: String, shown: &str, is_dir: bool) -> Self {
        let hidden = match name.strip_prefix(shown) {
            Some(rest) if rest.starts_with('.') => rest.to_string(),
            _ => String::new(),
        };
        let mut r = Self::new(path, name[..name.len() - hidden.len()].to_string());
        if !is_dir && hidden.is_empty() {
            // A name that is only an extension (".gitignore") is selected whole.
            let dot = r.edit.text.rfind('.').filter(|&i| i > 0);
            r.edit.select(0, dot.unwrap_or(r.edit.text.len()));
        }
        r.hidden = hidden;
        r
    }

    /// Whether the name that was typed can be taken as far as its ending goes. The first time
    /// it is another one it can't: that is asked.
    pub fn sure(&mut self) -> bool {
        if !self.others.is_empty() {
            return true; // each keeps its own
        }
        let Some((_, after)) = endings(&self.path, &self.name()) else {
            return true;
        };
        let after = after.to_lowercase();
        let sure = self.asked.as_ref() == Some(&after);
        self.asked = Some(after);
        sure
    }

    /// What is asked about the ending that stands there.
    pub fn asking(&self) -> Option<String> {
        let asked = self.asked.as_ref()?;
        let (before, after) = endings(&self.path, &self.name())?;
        let is = after.to_lowercase() == *asked;
        is.then(|| match after.as_str() {
            "" => format!("Enter again drops .{before}"),
            _ => format!("Enter again changes .{before} to .{after}"),
        })
    }

    /// The file name that was typed, with the end that was not shown.
    pub fn name(&self) -> String {
        let typed = self.edit.text.trim();
        if typed.is_empty() {
            return String::new();
        }
        format!("{typed}{}", self.hidden)
    }

    pub fn is(&self, p: &Path) -> bool {
        self.path == p
    }
}

/// Characters no file name has: they are not typed at all.
pub fn forbidden(c: char) -> bool {
    "\\/:*?\"<>|".contains(c)
}

/// Between the box's edge and the text.
const PAD_X: f32 = 4.0;
const PAD_Y: f32 = 2.0;
const MIN_W: f32 = 28.0;

/// Where the edit box and the lines in it are (DIPs).
pub struct EditBox {
    pub frame: Rect,
    /// The bytes on each line, and where each begins.
    lines: Vec<Range<usize>>,
    xs: Vec<f32>,
    /// Top of the first line (above the box when the text is scrolled).
    top: f32,
    line_h: f32,
}

/// Measures a piece of text on one line, trailing spaces included.
pub type Measure<'a> = &'a dyn Fn(&str) -> f32;

/// Splits `text` into lines no wider than `width`: after spaces and hyphens where that is
/// possible, otherwise inside the word. Spaces at the end of a line may stick out.
pub fn wrap(text: &str, width: f32, measure: Measure<'_>) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    loop {
        // The end of the line so far, and the last place in it where it can be broken.
        let (mut end, mut place) = (start, None);
        for (i, c) in text[start..].char_indices() {
            let next = start + i + c.len_utf8();
            let first = end == start;
            if !first && measure(text[start..next].trim_end_matches(' ')) > width {
                break;
            }
            end = next;
            if matches!(c, ' ' | '-') {
                place = Some(next);
            }
        }
        if end < text.len() {
            end = place.unwrap_or(end);
        }
        lines.push(start..end);
        if end >= text.len() {
            return lines;
        }
        start = end;
    }
}

impl EditBox {
    /// The box for the name `e` of an icon whose name is in `label`, on a `screen`.
    pub fn new(e: &PathEdit, label: Rect, screen: Rect, line_h: f32, measure: Measure<'_>) -> Self {
        let lines = wrap(&e.text, label.w - 2.0 * PAD_X, measure);
        let last = lines.len() - 1;
        let widths: Vec<f32> = lines
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let t = &e.text[r.clone()];
                // Spaces where the line was broken don't count; ones being typed do.
                measure(if i < last { t.trim_end_matches(' ') } else { t })
            })
            .collect();
        let widest = widths.iter().copied().fold(0.0, f32::max);
        let w = (widest + 2.0 * PAD_X).ceil().clamp(MIN_W, label.w);
        let h = (lines.len() as f32 * line_h + 2.0 * PAD_Y).min(screen.h);
        let x = (label.x + (label.w - w) / 2.0).round();
        let x = x.min(screen.right() - w).max(screen.x);
        // Moved up only where it would leave the screen.
        let y = (label.y - PAD_Y).min(screen.bottom() - h).max(screen.y);

        // Scrolled so that the caret's line shows, when there are more than fit.
        let fit = (((h - 2.0 * PAD_Y) / line_h) as usize).max(1);
        let skip = (line_of(&lines, e.caret) + 1).saturating_sub(fit);
        let middle = x + w / 2.0;
        Self {
            frame: Rect::new(x, y, w, h),
            xs: widths.iter().map(|w| middle - w / 2.0).collect(),
            lines,
            top: y + PAD_Y - skip as f32 * line_h,
            line_h,
        }
    }

    /// The part of the box lines are drawn in.
    pub fn inside(&self) -> Rect {
        self.frame.inset(1.0, PAD_Y)
    }

    /// The lines that show: their number, bytes and place.
    pub fn lines(&self) -> impl Iterator<Item = (usize, Range<usize>, Rect)> + '_ {
        let inside = self.inside();
        self.lines.iter().enumerate().filter_map(move |(i, r)| {
            let y = self.top + i as f32 * self.line_h;
            let at = Rect::new(self.xs[i], y, inside.right() - self.xs[i], self.line_h);
            let shown = y > inside.y - 1.0 && at.bottom() < inside.bottom() + 1.0;
            shown.then(|| (i, r.clone(), at))
        })
    }

    /// Where byte `at` of line `i` begins.
    fn x_of(&self, i: usize, at: usize, text: &str, measure: Measure<'_>) -> f32 {
        let r = &self.lines[i];
        self.xs[i] + measure(&text[r.start..at.clamp(r.start, r.end)])
    }

    /// What is highlighted of a selection: a box on each of its lines.
    pub fn selected(&self, sel: Range<usize>, text: &str, measure: Measure<'_>) -> Vec<Rect> {
        self.lines()
            .filter_map(|(i, r, at)| {
                let (from, to) = (r.start.max(sel.start), r.end.min(sel.end));
                if from >= to {
                    return None;
                }
                let x0 = self.x_of(i, from, text, measure);
                let x1 = self.x_of(i, to, text, measure);
                Some(Rect::new(x0, at.y, x1 - x0, at.h))
            })
            .collect()
    }

    /// Where the caret stands before byte `at`.
    pub fn caret(&self, at: usize, text: &str, measure: Measure<'_>) -> Rect {
        let i = line_of(&self.lines, at);
        let inside = self.inside();
        // A space typed at the edge doesn't push it out of the box.
        let x = self.x_of(i, at, text, measure);
        let x = x.min(inside.right() - 1.5).max(inside.x);
        Rect::new(x, self.top + i as f32 * self.line_h, 1.0, self.line_h)
    }

    /// The byte offset nearest to a point.
    pub fn at(&self, x: f32, y: f32, text: &str, measure: Measure<'_>) -> usize {
        let last = self.lines.len() - 1;
        let i = ((y - self.top) / self.line_h).floor().max(0.0) as usize;
        let i = i.min(last);
        let r = &self.lines[i];
        // Where a line was broken, its end is the start of the next one.
        let stops = text[r.clone()].char_indices().map(|(o, _)| o);
        let end = (i == last).then_some(r.len());
        let away = |at: usize| (self.x_of(i, at, text, measure) - x).abs();
        stops
            .chain(end)
            .map(|o| r.start + o)
            .min_by(|a, b| away(*a).total_cmp(&away(*b)))
            .unwrap_or(r.start)
    }

    /// One line up (`-1`) or down (`1`) from byte `at`.
    pub fn step(&self, at: usize, by: isize, text: &str, measure: Measure<'_>) -> usize {
        let i = line_of(&self.lines, at) as isize + by;
        if i < 0 {
            return 0;
        }
        if i as usize >= self.lines.len() {
            return text.len();
        }
        let x = self.caret(at, text, measure).x;
        let y = self.top + (i as f32 + 0.5) * self.line_h;
        self.at(x, y, text, measure)
    }
}

/// The line byte `at` is on; where a line was broken, the next one.
fn line_of(lines: &[Range<usize>], at: usize) -> usize {
    let found = lines.iter().position(|r| at < r.end);
    found.unwrap_or(lines.len() - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character is 6 wide.
    fn six(s: &str) -> f32 {
        s.chars().count() as f32 * 6.0
    }

    const SCREEN: Rect = Rect::new(0.0, 0.0, 2560.0, 1392.0);
    /// The label of the first icon of the first column.
    const LABEL: Rect = Rect::new(1.0, 55.0, 73.0, 34.0);

    fn boxed(text: &str, label: Rect) -> EditBox {
        EditBox::new(&PathEdit::new(text.into()), label, SCREEN, 16.0, &six)
    }

    fn texts(s: &str, width: f32) -> Vec<&str> {
        wrap(s, width, &six).into_iter().map(|r| &s[r]).collect()
    }

    #[test]
    fn names_wrap_at_words_and_in_long_ones() {
        assert_eq!(texts("New folder (2)", 66.0), ["New folder ", "(2)"]);
        assert_eq!(texts("Short", 66.0), ["Short"]);
        assert_eq!(texts("", 66.0), [""]);
        assert_eq!(
            texts("Donaudampfschifffahrt", 66.0),
            ["Donaudampfs", "chifffahrt"]
        );
        assert_eq!(
            texts("well-known thing", 36.0),
            ["well-", "known ", "thing"]
        );
        // Narrower than one character: still one on each line.
        assert_eq!(texts("äb", 1.0), ["ä", "b"]);
    }

    #[test]
    fn the_box_is_under_the_icon_and_on_the_screen() {
        let mid = LABEL.x + LABEL.w / 2.0;
        for name in ["a", "New folder", "New folder (2)", &"long name ".repeat(9)] {
            let b = boxed(name, LABEL).frame;
            assert!(
                b.x >= LABEL.x && b.right() <= LABEL.right(),
                "{name}: {b:?}"
            );
            assert!((b.x + b.w / 2.0 - mid).abs() <= 0.5, "{name}: {b:?}");
            assert_eq!(b.y, 53.0);
        }
        // It grows downward with the text...
        assert_eq!(boxed("New folder", LABEL).frame.h, 20.0);
        assert_eq!(boxed("New folder (2)", LABEL).frame.h, 36.0);
        // ...and up from the bottom of the screen.
        let low = Rect::new(1.0, 1360.0, 73.0, 34.0);
        let b = boxed(&"long name ".repeat(9), low).frame;
        assert_eq!(b.bottom(), SCREEN.bottom());
        // Never taller than the screen; then the caret's line shows.
        let small = Rect::new(0.0, 0.0, 200.0, 100.0);
        let long = "long name ".repeat(20);
        let b = EditBox::new(&PathEdit::new(long.clone()), LABEL, small, 16.0, &six);
        assert_eq!((b.frame.y, b.frame.h), (0.0, 100.0));
        assert_eq!(b.lines().last().map(|(_, r, _)| r.end), Some(long.len()));
    }

    #[test]
    fn lines_are_centered_and_the_caret_finds_its_line() {
        let text = "New folder (2)";
        let b = boxed(text, LABEL);
        let lines: Vec<Rect> = b.lines().map(|(_, _, r)| r).collect();
        assert_eq!(lines.len(), 2);
        let mid = LABEL.x + LABEL.w / 2.0;
        // "New folder" without its space, and "(2)".
        assert!((lines[0].x + 30.0 - mid).abs() <= 0.5);
        assert!((lines[1].x + 9.0 - mid).abs() <= 0.5);
        // The caret after the break stands on the second line.
        let c = b.caret(11, text, &six);
        assert_eq!((c.x, c.y), (lines[1].x, lines[1].y));
        // Both lines of the whole selection.
        let sel = b.selected(0..text.len(), text, &six);
        assert_eq!(sel.len(), 2);
        assert_eq!(sel[1].w, 18.0);
    }

    #[test]
    fn the_mouse_and_arrows_move_between_lines() {
        let text = "New folder (2)";
        let b = boxed(text, LABEL);
        let l: Vec<Rect> = b.lines().map(|(_, _, r)| r).collect();
        assert_eq!(b.at(l[0].x + 13.0, l[0].y + 3.0, text, &six), 2);
        assert_eq!(b.at(l[1].x + 7.0, l[1].y + 3.0, text, &six), 12);
        // Left and right of everything, above and below.
        assert_eq!(b.at(-50.0, -50.0, text, &six), 0);
        assert_eq!(b.at(500.0, 500.0, text, &six), text.len());
        // The end of the first line is before the space it was broken at.
        assert_eq!(b.at(500.0, l[0].y + 3.0, text, &six), 10);
        let down = b.step(6, 1, text, &six);
        assert_eq!(&text[..down], "New folder (2");
        assert_eq!(b.step(down, 1, text, &six), text.len());
        assert_eq!(b.step(3, -1, text, &six), 0);
    }

    #[test]
    fn another_ending_is_asked_about_once() {
        let of = |p: &str, name: &str| endings(Path::new(p), name);
        let two = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        assert_eq!(of("C:\\report.txt", "report.exe"), two("txt", "exe"));
        assert_eq!(of("C:\\a.tar.gz", "b.tar.gz"), None);
        assert_eq!(of("C:\\a.TXT", "b.txt"), None);
        assert_eq!(of("C:\\a.txt", "b. "), two("txt", ""));
        assert_eq!(of("C:\\README", "README.md"), None);
        assert_eq!(of("C:\\.gitignore", ".x"), None);

        let mut r = Rename::new("C:\\report.txt".into(), "report.txt".into());
        assert!(r.sure() && r.asking().is_none());
        r.edit.insert("report.exe");
        assert!(r.asking().is_none());
        assert!(!r.sure());
        let t = r.asking().unwrap();
        assert_eq!(t, "Enter again changes .txt to .exe");
        // The rest of the name is nothing to ask about; another ending is.
        r.edit.select_all();
        r.edit.insert("b.EXE");
        assert!(r.asking().is_some() && r.sure());
        r.edit.insert("cute");
        assert!(r.asking().is_none() && !r.sure());
        r.edit.select_all();
        r.edit.insert("b.");
        assert!(!r.sure());
        assert_eq!(r.asking().unwrap(), "Enter again drops .txt");
        r.others = vec!["C:\\b.txt".into()];
        assert!(r.sure());
        // An ending that isn't shown isn't changed.
        let mut r = Rename::shown_as("a.lnk".into(), "a.lnk".into(), "a", false);
        r.edit.insert("v2.0");
        assert!(r.sure());
    }

    #[test]
    fn extensions_stay_out_of_the_way() {
        let p = || PathBuf::from("x");
        let r = Rename::shown_as(p(), "notes.old.txt".into(), "notes.old.txt", false);
        assert_eq!(r.edit.copied(), "notes.old");
        let r = Rename::shown_as(p(), "v1.2".into(), "v1.2", true);
        assert_eq!(r.edit.copied(), "v1.2");
        let r = Rename::shown_as(p(), ".gitignore".into(), ".gitignore", false);
        assert_eq!(r.edit.copied(), ".gitignore");
        // Not shown: not edited, and kept.
        let mut r = Rename::shown_as(p(), "Brave.lnk".into(), "Brave", false);
        assert_eq!(r.edit.copied(), "Brave");
        r.edit.insert("Web 2.0");
        assert_eq!(r.name(), "Web 2.0.lnk");
        r.edit.select_all();
        r.edit.backspace();
        assert_eq!(r.name(), "");
        // A folder Windows shows under another name altogether.
        let r = Rename::shown_as(p(), "Desktop".into(), "Escritorio", true);
        assert_eq!(r.edit.text, "Desktop");
    }
}
