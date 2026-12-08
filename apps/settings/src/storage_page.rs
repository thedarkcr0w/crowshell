//! Settings > Storage: the drives with how full they are, and cleanup of what can safely go:
//! temporary files older than a day and crash dumps (two clicks, files in use are skipped),
//! plus the Recycle Bin and Downloads sizes with buttons that open them in Files.
//!
//! Measuring and cleaning walk folders, which can take seconds, so they run on a worker thread
//! that posts the window when done ([`READY`]); the page never waits for the disk.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_ICONS, MUTED, RED, TEXT};
use crow_win32::Win;
use crow_win32::files::{self, Drive, Known};

/// Posted by the worker when a measurement or cleanup finished.
pub const READY: u32 = crow_win32::msg::WM_APP + 30;

const ROW_H: f32 = 64.0;
const GAP: f32 = 8.0;
const HEAD: f32 = 36.0;
const DRIVE_H: f32 = 74.0;
/// A second click within this time confirms a cleanup.
const CONFIRM: Duration = Duration::from_secs(4);
/// Temporary files newer than this are left alone (an installer or app may still need them).
const TEMP_MIN_AGE: Duration = Duration::from_secs(24 * 3600);

pub const LINKS: [(&str, &str); 3] = [
    ("Storage Sense", "ms-settings:storagesense"),
    (
        "Cleanup recommendations",
        "ms-settings:storagerecommendations",
    ),
    ("Disk Cleanup", "cleanmgr.exe"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Temp,
    CrashDumps,
    RecycleBin,
    Downloads,
}

const KINDS: [(Kind, char, &str, &str); 4] = [
    (
        Kind::Temp,
        '\u{E7B8}',
        "Temporary files",
        "Left behind by apps and installers. Files newer than a day or in use are kept.",
    ),
    (
        Kind::CrashDumps,
        '\u{E7BA}',
        "Crash dumps",
        "Memory dumps apps wrote when they crashed",
    ),
    (
        Kind::RecycleBin,
        '\u{E74D}',
        "Recycle Bin",
        "Deleted files, until the bin is emptied",
    ),
    (
        Kind::Downloads,
        '\u{E896}',
        "Downloads",
        "Your Downloads folder",
    ),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Drive(usize),
    /// Clean (temp, dumps) or open (Recycle Bin, Downloads).
    Act(Kind),
    Link(usize),
}

enum Msg {
    Size(Kind, Option<u64>),
    Cleaned(Kind, Cleaned),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cleaned {
    pub files: u64,
    pub bytes: u64,
    /// Files that could not be deleted (in use, no permission).
    pub kept: u64,
}

struct Styles {
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    value: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
}

pub struct StoragePage {
    drives: Vec<Drive>,
    sizes: [Option<Option<u64>>; 4],
    busy: Option<Kind>,
    armed: Option<(Kind, Instant)>,
    rx: Option<Receiver<Msg>>,
    win: Option<Win>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn kind_index(k: Kind) -> usize {
    KINDS.iter().position(|x| x.0 == k).unwrap_or(0)
}

fn folder(k: Kind) -> Option<PathBuf> {
    match k {
        Kind::Temp => Some(std::env::temp_dir()),
        Kind::CrashDumps => {
            std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("CrashDumps"))
        }
        Kind::Downloads => files::known_folder(Known::Downloads).map(PathBuf::from),
        Kind::RecycleBin => None,
    }
}

/// Bytes of the files under `dir` (links and junctions are not followed).
pub fn folder_size(dir: &Path) -> u64 {
    let Ok(read) = std::fs::read_dir(dir) else {
        return 0;
    };
    read.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_symlink() => 0,
            Ok(t) if t.is_dir() => folder_size(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

/// Deletes the files under `dir` last written before `cutoff` (all of them with `None`),
/// then the folders left empty. Files that can't be deleted are counted and kept; `dir`
/// itself stays. Never follows links or junctions.
pub fn clean(dir: &Path, cutoff: Option<SystemTime>) -> Cleaned {
    let mut c = Cleaned::default();
    let Ok(read) = std::fs::read_dir(dir) else {
        return c;
    };
    for e in read.flatten() {
        let path = e.path();
        match e.file_type() {
            Ok(t) if t.is_symlink() => {}
            Ok(t) if t.is_dir() => {
                let sub = clean(&path, cutoff);
                c.files += sub.files;
                c.bytes += sub.bytes;
                c.kept += sub.kept;
                let _ = std::fs::remove_dir(&path); // only succeeds when empty
            }
            Ok(_) => {
                let Ok(meta) = e.metadata() else {
                    c.kept += 1;
                    continue;
                };
                let old = cutoff.is_none_or(|t| meta.modified().is_ok_and(|m| m < t));
                if !old {
                    continue;
                }
                match std::fs::remove_file(&path) {
                    Ok(()) => {
                        c.files += 1;
                        c.bytes += meta.len();
                    }
                    Err(_) => c.kept += 1,
                }
            }
            Err(_) => c.kept += 1,
        }
    }
    c
}

fn measure(k: Kind) -> Option<u64> {
    match k {
        Kind::RecycleBin => crow_win32::recycle::totals().map(|t| t.1),
        _ => folder(k).map(|d| folder_size(&d)),
    }
}

impl StoragePage {
    /// Reads the drives and starts measuring (on a worker when `win` is given, otherwise
    /// right away, for snapshots).
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let mut p = Self {
            drives: Vec::new(),
            sizes: [None; 4],
            busy: None,
            armed: None,
            rx: None,
            win,
            st: Styles {
                head: r.text_style(FONT, 13.0, S, Align::Leading)?,
                title: r.text_style(FONT, 13.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                value: r.text_style(FONT, 12.5, S, Align::Trailing)?,
                glyph: r.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
        };
        p.refresh();
        Ok(p)
    }

    pub fn refresh(&mut self) {
        self.drives = files::drives();
        match self.win {
            Some(win) => {
                let (tx, rx) = channel();
                self.rx = Some(rx);
                let _ = std::thread::Builder::new()
                    .name("settings-storage".into())
                    .spawn(move || {
                        let _com = crow_win32::com::init_sta();
                        for (k, ..) in KINDS {
                            if tx.send(Msg::Size(k, measure(k))).is_err() {
                                return;
                            }
                            win.post(READY, 0, 0);
                        }
                    });
            }
            None => {
                for (k, ..) in KINDS {
                    self.sizes[kind_index(k)] = Some(measure(k));
                }
            }
        }
    }

    /// Takes what the worker found. Returns a message to show, if a cleanup finished.
    pub fn poll(&mut self) -> Option<(String, bool)> {
        let mut note = None;
        let msgs: Vec<Msg> = self
            .rx
            .as_ref()
            .map(|r| r.try_iter().collect())
            .unwrap_or_default();
        for m in msgs {
            match m {
                Msg::Size(k, s) => self.sizes[kind_index(k)] = Some(s),
                Msg::Cleaned(k, c) => {
                    self.busy = None;
                    self.sizes[kind_index(k)] = None;
                    note = Some((
                        format!(
                            "Freed {} ({} file{}){}",
                            size_text(c.bytes),
                            c.files,
                            if c.files == 1 { "" } else { "s" },
                            if c.kept > 0 {
                                format!("; {} in use or protected were kept", c.kept)
                            } else {
                                String::new()
                            }
                        ),
                        false,
                    ));
                    self.drives = files::drives();
                    // Measure that one again.
                    if let (Some(win), Some(rx_kind)) = (self.win, Some(k)) {
                        let (tx, rx) = channel();
                        self.rx = Some(rx);
                        let _ = std::thread::Builder::new().spawn(move || {
                            let _ = tx.send(Msg::Size(rx_kind, measure(rx_kind)));
                            win.post(READY, 0, 0);
                        });
                    }
                }
            }
        }
        note
    }

    fn armed(&self, k: Kind) -> bool {
        self.armed
            .is_some_and(|(a, t)| a == k && t.elapsed() < CONFIRM)
    }

    /// Applies a click. Returns (message, whether a disarm timer is needed).
    pub fn apply(&mut self, hit: Hit) -> (Option<(String, bool)>, bool) {
        let open = |target: String| {
            open_in_files(&target)
                .err()
                .map(|e| (format!("Can't open it: {}", e.message()), true))
        };
        match hit {
            Hit::Drive(i) => match self.drives.get(i) {
                Some(d) => (open(d.root.clone()), false),
                None => (None, false),
            },
            Hit::Act(Kind::RecycleBin) => (open("shell:RecycleBinFolder".into()), false),
            Hit::Act(Kind::Downloads) => match folder(Kind::Downloads) {
                Some(d) => (open(d.to_string_lossy().into_owned()), false),
                None => (None, false),
            },
            Hit::Act(k) => {
                if self.busy.is_some() {
                    return (None, false);
                }
                if !self.armed(k) {
                    self.armed = Some((k, Instant::now()));
                    return (None, true);
                }
                self.armed = None;
                let (Some(dir), Some(win)) = (folder(k), self.win) else {
                    return (None, false);
                };
                self.busy = Some(k);
                let cutoff = (k == Kind::Temp).then(|| SystemTime::now() - TEMP_MIN_AGE);
                let (tx, rx) = channel();
                self.rx = Some(rx);
                let _ = std::thread::Builder::new()
                    .name("settings-clean".into())
                    .spawn(move || {
                        let c = clean(&dir, cutoff);
                        let _ = tx.send(Msg::Cleaned(k, c));
                        win.post(READY, 0, 0);
                    });
                (None, false)
            }
            Hit::Link(i) => {
                let target = LINKS[i].1;
                let r = if target.ends_with(".exe") {
                    crow_win32::shell::run(target, "")
                } else {
                    crow_win32::shell::open(target)
                };
                (
                    r.err()
                        .map(|e| (format!("Can't open it: {}", e.message()), true)),
                    false,
                )
            }
        }
    }

    fn drive_rects(&self, area: Rect) -> Vec<Rect> {
        let cols = 2usize;
        let w = (area.w - GAP) / cols as f32;
        (0..self.drives.len())
            .map(|i| {
                let (row, col) = (i / cols, i % cols);
                Rect::new(
                    area.x + col as f32 * (w + GAP),
                    area.y + HEAD + row as f32 * (DRIVE_H + GAP),
                    w,
                    DRIVE_H,
                )
            })
            .collect()
    }

    fn rows_y(&self, area: Rect) -> f32 {
        let rows = self.drives.len().div_ceil(2) as f32;
        area.y + HEAD + rows * (DRIVE_H + GAP) + GAP
    }

    fn kind_rows(&self, area: Rect) -> Vec<Rect> {
        let y = self.rows_y(area) + HEAD;
        (0..KINDS.len())
            .map(|i| Rect::new(area.x, y + i as f32 * (ROW_H + GAP), area.w, ROW_H))
            .collect()
    }

    fn button(row: Rect) -> Rect {
        Rect::new(
            row.right() - 14.0 - 110.0,
            row.y + (ROW_H - 32.0) / 2.0,
            110.0,
            32.0,
        )
    }

    fn link_rects(&self, area: Rect) -> Vec<Rect> {
        let y = self.rows_y(area) + HEAD + KINDS.len() as f32 * (ROW_H + GAP) + GAP;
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
        if let Some(i) = self.drive_rects(area).iter().position(|r| r.contains(x, y)) {
            return Some(Hit::Drive(i));
        }
        for (r, (k, ..)) in self.kind_rows(area).iter().zip(KINDS) {
            if Self::button(*r).contains(x, y) {
                return Some(Hit::Act(k));
            }
        }
        self.link_rects(area)
            .iter()
            .position(|r| r.contains(x, y))
            .map(Hit::Link)
    }

    pub fn draw(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>) {
        c.text(
            &utf16("Drives"),
            &self.st.head,
            Rect::new(area.x + 4.0, area.y, area.w, HEAD),
            TEXT,
        );
        for (i, (d, r)) in self.drives.iter().zip(self.drive_rects(area)).enumerate() {
            c.fill_round_rect(
                r,
                12.0,
                if hover == Some(Hit::Drive(i)) {
                    CARD_HOVER
                } else {
                    CARD
                },
            );
            let letter = d.root.trim_end_matches('\\');
            let label = if d.label.is_empty() {
                format!("Local Disk ({letter})")
            } else {
                format!("{} ({letter})", d.label)
            };
            c.text(
                &utf16("\u{EDA2}"),
                &self.st.glyph,
                Rect::new(r.x + 12.0, r.y + 10.0, 28.0, 28.0),
                TEXT,
            );
            c.text(
                &utf16(&label),
                &self.st.title,
                Rect::new(r.x + 48.0, r.y + 10.0, r.w - 60.0, 26.0),
                TEXT,
            );
            let bar = Rect::new(r.x + 48.0, r.y + 42.0, r.w - 64.0, 6.0);
            c.fill_round_rect(bar, 3.0, Color::rgba(255, 255, 255, 0.12));
            let (text, used) = match (d.free, d.total) {
                (Some(f), Some(t)) if t > 0 => (
                    format!("{} free of {}", size_text(f), size_text(t)),
                    Some(1.0 - f as f32 / t as f32),
                ),
                _ => ("Not ready".into(), None),
            };
            if let Some(u) = used {
                let color = if u > 0.9 {
                    RED
                } else if u > 0.75 {
                    AMBER
                } else {
                    ACCENT
                };
                c.fill_round_rect(Rect::new(bar.x, bar.y, bar.w * u, bar.h), 3.0, color);
            }
            c.text(
                &utf16(&text),
                &self.st.sub,
                Rect::new(bar.x, bar.y + 8.0, bar.w, 18.0),
                MUTED,
            );
        }

        let y = self.rows_y(area);
        c.text(
            &utf16("Clean up"),
            &self.st.head,
            Rect::new(area.x + 4.0, y, area.w, HEAD),
            TEXT,
        );
        for (r, (k, glyph, title, sub)) in self.kind_rows(area).iter().zip(KINDS) {
            c.fill_round_rect(*r, 12.0, CARD);
            let g = Rect::new(r.x + 14.0, r.y + 14.0, 36.0, 36.0);
            c.fill_round_rect(g, 10.0, Color::rgba(10, 132, 255, 0.18));
            c.text(&utf16(&glyph.to_string()), &self.st.glyph, g, ACCENT);
            let b = Self::button(*r);
            let vr = Rect::new(b.x - 140.0, r.y, 128.0, r.h);
            c.text(
                &utf16(title),
                &self.st.title,
                Rect::new(g.right() + 12.0, r.y + 12.0, vr.x - g.right() - 20.0, 22.0),
                TEXT,
            );
            c.text(
                &utf16(sub),
                &self.st.sub,
                Rect::new(g.right() + 12.0, r.y + 34.0, vr.x - g.right() - 20.0, 18.0),
                MUTED,
            );
            let size = match self.sizes[kind_index(k)] {
                None => "Measuring…".to_string(),
                Some(None) => "Unavailable".to_string(),
                Some(Some(b)) => size_text(b),
            };
            c.text(
                &utf16(&size),
                &self.st.value,
                vr,
                if self.sizes[kind_index(k)].is_some() {
                    TEXT
                } else {
                    FAINT
                },
            );
            let cleanable = matches!(k, Kind::Temp | Kind::CrashDumps);
            let armed = self.armed(k);
            let label = match (cleanable, armed, self.busy == Some(k)) {
                (_, _, true) => "Cleaning…",
                (true, true, _) => "Click again",
                (true, false, _) => "Clean",
                (false, ..) => "Open",
            };
            let bg = if armed {
                Color::rgba(255, 69, 58, 0.35)
            } else if hover == Some(Hit::Act(k)) {
                CARD_HOVER
            } else {
                Color::rgba(255, 255, 255, 0.08)
            };
            c.fill_round_rect(b, 8.0, bg);
            c.text(
                &utf16(label),
                &self.st.button,
                b,
                if armed { RED } else { TEXT },
            );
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

/// Opens a folder (or `shell:RecycleBinFolder`) in CrowShell Files, next to this app, or in
/// File Explorer when Files is not there.
fn open_in_files(target: &str) -> crow_win32::Result<()> {
    let files = std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.join("crowshell-files.exe")))
        .filter(|p| p.is_file());
    // A trailing backslash ("C:\") would escape the closing quote: double it.
    let arg = if target.ends_with('\\') {
        format!("\"{target}\\\"")
    } else {
        format!("\"{target}\"")
    };
    match files {
        Some(f) => crow_win32::shell::run(&f.to_string_lossy(), &arg),
        None => crow_win32::shell::open(target),
    }
}

/// "1.4 GB", "820 MB", "12 KB".
pub fn size_text(b: u64) -> String {
    const K: f64 = 1024.0;
    let f = b as f64;
    if f >= K * K * K {
        format!("{:.1} GB", f / (K * K * K))
    } else if f >= K * K {
        format!("{:.0} MB", f / (K * K))
    } else if b > 0 {
        format!("{:.0} KB", (f / K).max(1.0))
    } else {
        "0 KB".into()
    }
}

#[cfg(test)]
mod tests {
    use super::{clean, folder_size, size_text};
    use std::time::{Duration, SystemTime};

    #[test]
    fn sizes_read_well() {
        assert_eq!(size_text(0), "0 KB");
        assert_eq!(size_text(300), "1 KB");
        assert_eq!(size_text(5 * 1024 * 1024), "5 MB");
        assert_eq!(size_text(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
    }

    /// Cleans a temp folder of its own (only files it made).
    #[test]
    fn cleans_old_files_and_keeps_new_ones() {
        let root = std::env::temp_dir().join(format!("crow-clean-{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a.tmp"), b"12345").unwrap();
        std::fs::write(root.join("sub").join("b.tmp"), b"678").unwrap();
        assert_eq!(folder_size(&root), 8);
        // Nothing is older than an hour ago: everything stays.
        let kept = clean(&root, Some(SystemTime::now() - Duration::from_secs(3600)));
        assert_eq!((kept.files, kept.bytes), (0, 0));
        assert_eq!(folder_size(&root), 8);
        // Everything older than a minute from now: all of it goes, folders too.
        let gone = clean(&root, Some(SystemTime::now() + Duration::from_secs(60)));
        assert_eq!((gone.files, gone.bytes, gone.kept), (2, 8, 0));
        assert!(!root.join("sub").exists() && root.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
