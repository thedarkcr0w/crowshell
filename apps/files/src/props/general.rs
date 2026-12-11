//! The General page: what it is, where, how big (counted on a worker, shown as it grows),
//! its dates and attributes; for a drive, how full it is.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crow_render::{Canvas, Color, Rect};
use crow_theme::{ACCENT, FAINT, MUTED, RED, TEXT};
use crow_ui::kit::{Cx, Kind as Look, Ui, button};
use crow_win32::fileinfo::{self, ARCHIVE, HIDDEN, READ_ONLY, Volume};
use crow_win32::files::{self, ATTR_DIRECTORY, ATTR_REPARSE_POINT, DirReader};

use super::{Id as Place, Jobs, LABEL_W, M, News, Props, Thing, bytes_text, fact, failed, rule};
use crate::listing;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    Copy,
    Open,
    Change,
    Attr(usize),
    Inside,
    Unblock,
    Cleanup,
    Disks,
    Errors,
    Optimize,
}

/// What is in folders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    pub on_disk: u64,
    /// Folders Windows doesn't let us into.
    pub closed: u64,
    pub done: bool,
}

/// The attributes there are boxes for.
const BITS: [(u32, &str); 3] = [
    (READ_ONLY, "Read-only"),
    (HIDDEN, "Hidden"),
    (ARCHIVE, "To be archived"),
];

#[derive(Default)]
pub struct General {
    /// "Text document".
    pub kind: String,
    pub app: Option<String>,
    place: String,
    /// Created, modified and used last.
    dates: Option<[Option<u64>; 3]>,
    pub count: Count,
    /// The boxes as they are and as they were; `None` is "some of them".
    boxes: [Option<bool>; 3],
    before: [Option<bool>; 3],
    /// Also for everything in the folder.
    inside: bool,
    words: Vec<&'static str>,
    internet: bool,
    /// Where an internet shortcut goes.
    address: Option<String>,
    volume: Option<Volume>,
    /// (free, total)
    space: Option<(u64, u64)>,
}

/// The type of one thing, in words.
fn kind_of(p: &Path, is_dir: bool) -> String {
    let name = crate::fileops::file_name(p);
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
    let known = files::type_name(&name, is_dir);
    match (known, ext) {
        (Some(t), Some(e)) if !is_dir => format!("{t} (.{e})"),
        (Some(t), _) => t,
        (None, _) if is_dir => "File folder".into(),
        (None, Some(e)) => format!("{} file (.{e})", e.to_uppercase()),
        (None, None) => "File".into(),
    }
}

/// Whether all of them have it, or some.
fn of_all(mut all: impl Iterator<Item = bool>) -> Option<bool> {
    let first = all.next()?;
    all.all(|b| b == first).then_some(first)
}

/// How big a folder is, with everything in it.
pub fn folder_size(p: &Path) -> u64 {
    count(&[p.to_path_buf()], &|_| true).bytes
}

/// Counts files and what is in folders; `tell` hears how it goes now and then, and may stop
/// it. Links to folders are not followed.
fn count(items: &[PathBuf], tell: &dyn Fn(Count) -> bool) -> Count {
    let mut c = Count::default();
    let mut todo: Vec<PathBuf> = Vec::new();
    let mut reader = DirReader::new();
    let mut told = Instant::now();
    for p in items {
        match std::fs::symlink_metadata(p) {
            Ok(_) if p.is_dir() => {
                c.folders += 1;
                todo.push(fileinfo::long(p));
            }
            Ok(m) => {
                c.files += 1;
                c.bytes += m.len();
                // The folder says how much of the disk it takes.
                let mut on_disk = m.len();
                if let (Some(dir), Some(name)) = (p.parent(), p.file_name()) {
                    let name: Vec<u16> = name.to_string_lossy().encode_utf16().collect();
                    let dir = crow_win32::wide(&fileinfo::long(dir).to_string_lossy());
                    let _ = reader.read(&dir, |e| {
                        if e.name == name {
                            on_disk = e.allocated;
                        }
                    });
                }
                c.on_disk += on_disk;
            }
            Err(_) => {}
        }
    }
    while let Some(dir) = todo.pop() {
        let w = crow_win32::wide(&dir.to_string_lossy());
        let r = reader.read(&w, |e| {
            if e.attributes & ATTR_DIRECTORY == 0 {
                c.files += 1;
                c.bytes += e.size;
                c.on_disk += e.allocated;
                return;
            }
            c.folders += 1;
            let path = dir.join(String::from_utf16_lossy(e.name));
            let link = e.attributes & ATTR_REPARSE_POINT != 0
                && std::fs::symlink_metadata(&path).map_or(true, |m| m.is_symlink());
            if !link {
                todo.push(path);
            }
        });
        c.closed += u64::from(r.is_err());
        if told.elapsed() > Duration::from_millis(120) {
            told = Instant::now();
            if !tell(c) {
                return c;
            }
        }
    }
    if items.len() == 1 {
        // The folder asked about isn't in itself.
        c.folders = c.folders.saturating_sub(1);
    }
    c.done = true;
    c
}

/// Sets attributes, of everything in folders too with `inside`: how many didn't take them,
/// and why the first one didn't.
fn set_all(
    items: &[PathBuf],
    on: u32,
    off: u32,
    inside: bool,
) -> Option<(usize, crow_win32::Error)> {
    let mut bad: Option<(usize, crow_win32::Error)> = None;
    let mut todo: Vec<PathBuf> = items.to_vec();
    while let Some(p) = todo.pop() {
        let Ok(m) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if inside && m.is_dir() && !m.is_symlink() {
            let dir = std::fs::read_dir(&p).into_iter().flatten().flatten();
            todo.extend(dir.map(|e| e.path()));
        }
        // "Read-only" means something else for folders.
        let not = if m.is_dir() { READ_ONLY } else { 0 };
        if let Err(e) = fileinfo::set_attributes(&p, on & !not, off & !not) {
            match &mut bad {
                Some((n, _)) => *n += 1,
                None => bad = Some((1, e)),
            }
        }
    }
    bad
}

impl General {
    pub fn read(items: &[PathBuf], thing: Thing) -> Self {
        let mut g = Self::default();
        let Some(first) = items.first() else { return g };
        let metas: Vec<_> = items
            .iter()
            .filter_map(|p| std::fs::symlink_metadata(p).ok())
            .collect();
        g.kind = match thing {
            Thing::Drive => {
                let root = first.to_string_lossy();
                g.volume = fileinfo::volume(&root);
                g.space = files::free_space(&root);
                g.volume.as_ref().map_or("Drive", |v| v.kind).into()
            }
            Thing::Several => {
                let one = |p: &PathBuf| kind_of(p, p.is_dir());
                let name = one(first);
                if items.iter().all(|p| one(p) == name) {
                    format!("All of type {name}")
                } else {
                    "Several types".into()
                }
            }
            _ => kind_of(first, thing == Thing::Folder),
        };
        let parent = first.parent().unwrap_or(first);
        g.place = if items.iter().all(|p| p.parent() == first.parent()) {
            parent.display().to_string()
        } else {
            "Several folders".into()
        };
        if let [m] = metas.as_slice() {
            let ft = |t: u64| (t > 0).then_some(t);
            let (c, w, a) = (m.creation_time(), m.last_write_time(), m.last_access_time());
            g.dates = (thing != Thing::Drive).then(|| [ft(c), ft(w), ft(a)]);
            g.words = fileinfo::attribute_words(m.file_attributes());
        }
        if thing != Thing::Drive {
            g.boxes =
                BITS.map(|(bit, _)| of_all(metas.iter().map(|m| m.file_attributes() & bit != 0)));
            // For folders it is about the files in them, which are not asked.
            if items.iter().any(|p| p.is_dir()) {
                g.boxes[0] = None;
            }
            g.before = g.boxes;
        }
        if thing == Thing::File {
            g.internet = fileinfo::from_internet(first);
            let ext = first.extension().map(|e| e.to_ascii_lowercase());
            if ext.is_some_and(|e| e == "url") {
                let text = std::fs::read(first).unwrap_or_default();
                let text = String::from_utf8_lossy(&text);
                let mut lines = text.lines().filter_map(|l| l.trim().strip_prefix("URL="));
                g.address = lines.next().map(str::to_string);
            }
        }
        g
    }

    /// A drive's name.
    pub fn label(&self) -> &str {
        self.volume.as_ref().map_or("", |v| &v.label)
    }

    /// Whether it is a drive of this PC's that can be looked after: not another PC's, nor a
    /// disc.
    pub fn has_tools(&self) -> bool {
        let ours = |v: &Volume| matches!(v.kind, "Local disk" | "Removable drive");
        self.volume.as_ref().is_some_and(ours)
    }

    pub fn start(&mut self, jobs: &Jobs, items: &[PathBuf]) {
        let list = items.to_vec();
        if self.volume.is_none() && self.space.is_none() {
            jobs.run(move |tell| {
                let c = count(&list, &|c| tell(News::Count(c)));
                tell(News::Count(c));
            });
        }
        let ext = match items {
            [one] if !one.is_dir() => one.extension().map(|e| e.to_string_lossy().into_owned()),
            _ => None,
        };
        if let Some(ext) =
            ext.filter(|e| !matches!(e.to_lowercase().as_str(), "exe" | "lnk" | "url"))
        {
            jobs.run(move |tell| {
                let app = crate::openwith::app_for(&format!(".{}", ext.to_lowercase()));
                tell(News::App(app));
            });
        }
    }

    pub fn dirty(&self) -> bool {
        self.boxes != self.before
    }

    /// The attributes were set: what they are now.
    pub fn applied(&mut self, items: &[PathBuf], thing: Thing) {
        let new = General::read(items, thing);
        (self.boxes, self.before, self.words) = (new.boxes, new.before, new.words);
        self.inside = false;
    }

    pub fn apply(&mut self, jobs: &Jobs, items: &[PathBuf]) {
        let (mut on, mut off) = (0, 0);
        for (i, (bit, _)) in BITS.iter().enumerate() {
            match self.boxes[i] {
                now if now == self.before[i] => {}
                Some(true) => on |= bit,
                Some(false) => off |= bit,
                None => {}
            }
        }
        let inside = self.inside || (on | off) & READ_ONLY != 0;
        let list = items.to_vec();
        jobs.run(move |tell| {
            let r = match set_all(&list, on, off, inside) {
                None => Ok(()),
                Some((1, e)) => Err(failed("Can't change the attributes", &e)),
                Some((n, e)) => Err(failed(&format!("{n} attributes didn't change"), &e)),
            };
            tell(News::Applied(r));
        });
    }
}

/// A part of a ring, in turns from the top.
fn ring(
    c: &mut Canvas<'_>,
    (cx, cy): (f32, f32),
    (outer, inner): (f32, f32),
    from: f32,
    to: f32,
    color: Color,
) {
    if to - from < 0.002 {
        return;
    }
    let n = ((to - from) * 96.0).ceil().max(2.0) as usize;
    let at = |turn: f32, r: f32| {
        let a = turn * std::f32::consts::TAU;
        (cx + r * a.sin(), cy - r * a.cos())
    };
    let step = |i: usize| from + (to - from) * i as f32 / n as f32;
    let mut points: Vec<(f32, f32)> = (0..=n).map(|i| at(step(i), outer)).collect();
    points.extend((0..=n).rev().map(|i| at(step(i), inner)));
    c.fill_polygon(&points, color);
}

fn date_text(t: u64) -> Option<String> {
    let t = crow_win32::clock::from_file_time(t)?;
    let day = String::from_utf16_lossy(&t.date_words("dddd, d MMMM yyyy"));
    Some(format!(
        "{day}, {}",
        String::from_utf16_lossy(&t.time_short())
    ))
}

impl Props {
    pub(super) fn draw_general(&mut self, ui: &mut Ui<'_, '_, Place>, top: f32) -> f32 {
        if self.thing == Thing::Drive {
            return self.draw_drive(ui, top);
        }
        let (w, _) = ui.size();
        let right = w - M;
        let x = M + LABEL_W;
        let mut y = top;
        let place = |i| Place::General(i);
        let g = &self.general;
        if let Some(app) = &g.app {
            let wide = ui.button_w(&button(None, "Change…", place(Id::Change), Look::Normal));
            let h = fact(ui, y + 4.0, "Opens with", app, right - wide - 10.0);
            let b = button(None, "Change…", place(Id::Change), Look::Normal);
            ui.button(Rect::new(right - wide, y, wide, 28.0), &b);
            y += h.max(28.0) + 10.0;
        }
        if let Some(a) = &g.address {
            y += fact(ui, y, "Address", a, right);
        }
        let h = fact(ui, y, "Location", &g.place, right - 64.0);
        for (i, (glyph, id)) in [('\u{E8C8}', Id::Copy), ('\u{E838}', Id::Open)]
            .into_iter()
            .enumerate()
        {
            let at = Rect::new(right - 58.0 + i as f32 * 30.0, y - 6.0, 28.0, 28.0);
            ui.button(at, &button(Some(glyph), "", place(id), Look::Quiet));
        }
        y += h.max(28.0);
        let c = g.count;
        let more = if c.done { "" } else { " so far…" };
        y += fact(
            ui,
            y,
            "Size",
            &format!("{}{more}", bytes_text(c.bytes)),
            right,
        );
        y += fact(ui, y, "On the disk", &bytes_text(c.on_disk), right);
        if self.thing != Thing::File {
            let many = |n: u64, one: &str, all: &str| {
                format!("{} {}", listing::group(n), if n == 1 { one } else { all })
            };
            let mut t = format!(
                "{}, {}",
                many(c.files, "file", "files"),
                many(c.folders, "folder", "folders")
            );
            if c.closed > 0 {
                t.push_str(&format!(
                    " ({} that can't be opened)",
                    many(c.closed, "folder", "folders")
                ));
            }
            y += fact(ui, y, "Contains", &t, right);
        }
        rule(ui, y);
        y += 13.0;
        if let Some(dates) = g.dates {
            for (label, t) in ["Created", "Modified", "Last opened"].iter().zip(dates) {
                if let Some(t) = t.and_then(date_text) {
                    y += fact(ui, y, label, &t, right);
                }
            }
            rule(ui, y);
            y += 13.0;
        }
        ui.wrapped(
            "Attributes",
            &ui.st.wrap,
            Rect::new(M, y + 5.0, LABEL_W, 20.0),
            MUTED,
        );
        let folders = self.items.iter().any(|p| p.is_dir());
        for (i, (_, label)) in BITS.iter().enumerate() {
            let label = match i {
                0 if folders => "Read-only (the files inside)",
                _ => label,
            };
            ui.check(x, y, label, g.boxes[i], true, place(Id::Attr(i)));
            y += 28.0;
        }
        if folders && g.boxes[1..] != g.before[1..] {
            ui.check(
                x,
                y,
                "Also for everything inside",
                Some(g.inside),
                true,
                place(Id::Inside),
            );
            y += 28.0;
        }
        if !g.words.is_empty() {
            let t = format!("It is {}.", g.words.join(" and "));
            ui.text(&t, &ui.st.small, Rect::new(x, y, right - x, 22.0), FAINT);
            y += 24.0;
        }
        if g.internet {
            y += 8.0;
            let card = Rect::new(M, y, w - 2.0 * M, 66.0);
            ui.card(card);
            let b = button(None, "Unblock", place(Id::Unblock), Look::Normal);
            let bw = ui.button_w(&b);
            ui.button(Rect::new(card.right() - bw - 14.0, y + 18.0, bw, 30.0), &b);
            let at = Rect::new(card.x + 14.0, y + 14.0, card.w - bw - 44.0, 50.0);
            let t = "This file came from the internet. Windows asks before it runs or shows it.";
            ui.wrapped(t, &ui.st.wrap_small, at, TEXT);
            y += 70.0;
        }
        y
    }

    fn draw_drive(&mut self, ui: &mut Ui<'_, '_, Place>, top: f32) -> f32 {
        let (w, _) = ui.size();
        let right = w - M;
        let mut y = top;
        let g = &self.general;
        if let Some(v) = &g.volume {
            y += fact(ui, y, "File system", &v.system, right);
            let serial = format!("{:04X}-{:04X}", v.serial >> 16, v.serial & 0xFFFF);
            y += fact(ui, y, "Serial number", &serial, right);
        }
        let Some((free, total)) = g.space else {
            return y + fact(ui, y, "Space", "There is nothing in this drive.", right);
        };
        rule(ui, y);
        y += 20.0;
        let used = total.saturating_sub(free);
        let part = used as f32 / total.max(1) as f32;
        let full = if part > 0.9 { RED } else { ACCENT };
        let mid = (w / 2.0, y + 92.0);
        ring(
            ui.c,
            mid,
            (88.0, 62.0),
            0.0,
            1.0,
            Color::rgba(255, 255, 255, 0.14),
        );
        ring(ui.c, mid, (88.0, 62.0), 0.0, part, full);
        let at = Rect::new(mid.0 - 60.0, mid.1 - 22.0, 120.0, 26.0);
        let t = format!("{:.0} %", part * 100.0);
        let tw = ui.width(&t, &ui.st.title);
        ui.text(
            &t,
            &ui.st.title,
            Rect::new(mid.0 - tw / 2.0, at.y, tw + 4.0, 26.0),
            TEXT,
        );
        ui.text(
            "used",
            &ui.st.small_c,
            Rect::new(at.x, at.y + 26.0, 120.0, 18.0),
            MUTED,
        );
        y += 204.0;
        let line = |ui: &mut Ui<'_, '_, Place>, y: f32, color, label: &str, n: u64| {
            ui.c.fill_round_rect(Rect::new(M, y + 5.0, 10.0, 10.0), 3.0, color);
            ui.text(
                label,
                &ui.st.body,
                Rect::new(M + 20.0, y, 120.0, 20.0),
                TEXT,
            );
            let at = Rect::new(M + 100.0, y, w - 2.0 * M - 100.0, 20.0);
            ui.text(&bytes_text(n), &ui.st.body_r, at, MUTED);
        };
        line(ui, y, full, "Used", used);
        line(ui, y + 28.0, Color::rgba(255, 255, 255, 0.25), "Free", free);
        line(
            ui,
            y + 56.0,
            Color::rgba(255, 255, 255, 0.0),
            "Capacity",
            total,
        );
        y += 96.0;
        ui.buttons_left(
            M,
            y,
            32.0,
            &[
                button(
                    Some('\u{EA99}'),
                    "Clean up",
                    Place::General(Id::Cleanup),
                    Look::Normal,
                ),
                button(
                    Some('\u{EDA2}'),
                    "Manage disks",
                    Place::General(Id::Disks),
                    Look::Normal,
                ),
            ],
        );
        y + 40.0
    }

    /// The Tools page of a drive: each opens what CrowShell has for it.
    pub(super) fn draw_tools(&mut self, ui: &mut Ui<'_, '_, Place>, top: f32) -> f32 {
        const TOOLS: [(&str, &str, &str, Id); 4] = [
            (
                "Errors",
                "Looks for errors on the drive, and mends them.",
                "Check…",
                Id::Errors,
            ),
            (
                "Optimizing",
                "Keeps the drive quick. Windows does it by itself now and then, too.",
                "Optimize…",
                Id::Optimize,
            ),
            (
                "Cleaning up",
                "Files nobody needs any more, and how much room they take.",
                "Clean up…",
                Id::Cleanup,
            ),
            (
                "Partitions",
                "How the disk is divided, and how healthy it is.",
                "Manage disks",
                Id::Disks,
            ),
        ];
        let (w, _) = ui.size();
        let mut y = top;
        for (title, what, label, id) in TOOLS {
            let card = Rect::new(M, y, w - 2.0 * M, 74.0);
            ui.card(card);
            let b = button(None, label, Place::General(id), Look::Normal);
            let bw = ui.button_w(&b);
            ui.button(Rect::new(card.right() - bw - 14.0, y + 21.0, bw, 32.0), &b);
            let room = card.w - bw - 44.0;
            let at = Rect::new(card.x + 14.0, y + 11.0, room, 20.0);
            ui.text(title, &ui.st.strong, at, TEXT);
            let at = Rect::new(card.x + 14.0, y + 31.0, room, 38.0);
            ui.wrapped(what, &ui.st.wrap_small, at, MUTED);
            y += 82.0;
        }
        y
    }

    pub(super) fn click_general(&mut self, id: Id, cx: &Cx<'_>) {
        let first = self.first().to_path_buf();
        let g = &mut self.general;
        match id {
            Id::Attr(i) => {
                g.boxes[i] = match (g.boxes[i], g.before[i]) {
                    (Some(true), _) => Some(false),
                    // Back to "some of them" after yes and no.
                    (Some(false), None) => None,
                    _ => Some(true),
                };
            }
            Id::Inside => g.inside = !g.inside,
            Id::Unblock => match fileinfo::unblock(&first) {
                Ok(()) => {
                    g.internet = false;
                    self.note = Some(("Unblocked".into(), false));
                }
                Err(e) => self.note = Some((failed("Can't unblock it", &fileinfo::error(e)), true)),
            },
            Id::Copy => {
                let text = if self.items.len() == 1 {
                    first.display().to_string()
                } else {
                    self.general.place.clone()
                };
                if let Some(win) = cx.win {
                    self.note = Some(match crow_win32::clipboard::set_text(win, &text) {
                        Ok(()) => ("The path is copied".into(), false),
                        Err(e) => (failed("Can't copy", &e), true),
                    });
                }
            }
            Id::Open => {
                let dir = first.parent().unwrap_or(&first).to_path_buf();
                if let Err(e) = crate::reveal_in_files(&dir, &first) {
                    self.note = Some((e, true));
                }
            }
            Id::Change => {
                if let Err(e) = crow_win32::filesapp::choose_app(&first) {
                    self.note = Some((e.to_string(), true));
                }
            }
            Id::Cleanup | Id::Disks | Id::Errors | Id::Optimize => {
                let (exe, page) = match id {
                    Id::Cleanup | Id::Optimize => ("crowshell-settings.exe", "storage"),
                    Id::Errors => ("crowshell-settings.exe", "troubleshooting"),
                    _ => ("crowshell-manage.exe", "disks"),
                };
                let r = match crow_win32::filesapp::companion(exe) {
                    Some(p) => crow_win32::shell::run(&p.to_string_lossy(), page),
                    None => Err(crow_win32::Error::empty()),
                };
                if r.is_err() {
                    self.note = Some((format!("{exe} isn't there"), true));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_counted() {
        let root = std::env::temp_dir().join(format!("crow-count-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a").join("b")).unwrap();
        std::fs::write(root.join("1.txt"), [0u8; 100]).unwrap();
        std::fs::write(root.join("a").join("b").join("2.txt"), [0u8; 5000]).unwrap();
        let c = count(std::slice::from_ref(&root), &|_| true);
        assert_eq!((c.files, c.folders, c.bytes), (2, 2, 5100));
        assert!(c.done && c.on_disk >= 5000);
        let c = count(&[root.join("1.txt"), root.join("a")], &|_| true);
        assert_eq!((c.files, c.folders, c.bytes), (2, 2, 5100));
        // Attributes, of what is inside too.
        assert!(set_all(std::slice::from_ref(&root), HIDDEN | READ_ONLY, 0, true).is_none());
        let inner = root.join("a").join("b").join("2.txt");
        assert_eq!(fileinfo::attributes(&inner).unwrap() & 3, 3);
        let folder = fileinfo::attributes(&root.join("a")).unwrap();
        assert_eq!(folder & 3, HIDDEN);
        assert!(set_all(std::slice::from_ref(&root), 0, HIDDEN | READ_ONLY, true).is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn all_or_some() {
        assert_eq!(of_all([true, true].into_iter()), Some(true));
        assert_eq!(of_all([true, false].into_iter()), None);
        assert_eq!(of_all([].into_iter()), None);
    }
}
