//! Settings > Storage: the drives with how full they are, and cleanup of what can safely go:
//! the Temp folder, the graphics driver's cache and crash dumps (two clicks, files in use are
//! skipped), plus the Recycle Bin and Downloads sizes with buttons that open them in Files. Below it,
//! what Disk Cleanup and "Optimize drives" did (`crate::storage_more`).
//!
//! Measuring and cleaning walk folders, which can take seconds, so a worker does it; the page
//! never waits for the disk.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_ICONS, MUTED, RED, TEXT};
use crow_ui::stops;
use crow_win32::Win;
use crow_win32::files::{self, Drive, Known};
use crow_win32::inputprefs::rest_of_double_click;

use crate::page::{Act, ListPage, Note, Page, Stop, Worker};
use crate::storage_more::{self, More};

const ROW_H: f32 = 64.0;
const GAP: f32 = 8.0;
const HEAD: f32 = 36.0;
const DRIVE_H: f32 = 74.0;
/// A second click within this time confirms a cleanup.
const CONFIRM: Duration = Duration::from_secs(4);
/// What was measured is good for so long.
const MEASURE_AGAIN: Duration = Duration::from_secs(60);
/// Files in the Temp folder newer than this are left alone (an installer may still run).
const TEMP_MIN_AGE: Duration = Duration::from_secs(3600);

/// What the buttons in the middle go to: another page, or a group further down this one.
const LINKS: [(&str, Result<Act, usize>); 3] = [
    ("Remove apps", Ok(Act::Go(crate::SEC_APPS))),
    ("Disk Cleanup", Err(0)),
    ("Optimize drives", Err(2)),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Temp,
    Graphics,
    CrashDumps,
    RecycleBin,
    Downloads,
}

const KINDS: [(Kind, char, &str, &str); 5] = [
    (
        Kind::Temp,
        '\u{E7B8}',
        "Clear the Temp folder",
        "What apps and installers left behind. Files in use or from the last hour stay.",
    ),
    (
        Kind::Graphics,
        '\u{F211}',
        "Clear the graphics driver cache",
        "Shaders the driver and DirectX keep. Games build them again, so the next start is slower.",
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
enum Hit {
    Drive(usize),
    /// Clean (temp, dumps) or open (Recycle Bin, Downloads).
    Act(Kind),
    Link(usize),
}

enum Msg {
    /// With those of other PCs, which may take long to answer.
    Drives(Vec<Drive>),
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
    sizes: [Option<Option<u64>>; 5],
    busy: Option<Kind>,
    armed: Option<(Kind, Instant)>,
    worker: Worker<Msg>,
    /// When the folders were measured.
    measured: Instant,
    st: Styles,
    more: ListPage<More>,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn kind_index(k: Kind) -> usize {
    KINDS.iter().position(|x| x.0 == k).unwrap_or(0)
}

/// The folders of a kind that are there.
fn folders(k: Kind) -> Vec<PathBuf> {
    let under = |variable: &str, below: &[&str]| -> Vec<PathBuf> {
        let Some(base) = std::env::var_os(variable).map(PathBuf::from) else {
            return Vec::new();
        };
        below.iter().map(|b| base.join(b)).collect()
    };
    let mut all = match k {
        Kind::Temp => {
            let mut v = under("windir", &["Temp"]);
            v.extend(temp_folder());
            v
        }
        // Where NVIDIA's, AMD's and Intel's drivers and DirectX keep compiled shaders.
        Kind::Graphics => {
            let local = [
                r"NVIDIA\DXCache",
                r"NVIDIA\GLCache",
                r"AMD\DxCache",
                r"AMD\DxcCache",
                r"AMD\Dx9Cache",
                r"AMD\GLCache",
                r"AMD\OglCache",
                r"AMD\VkCache",
                r"Intel\ShaderCache",
                "D3DSCache",
            ];
            let low = [
                r"AppData\LocalLow\NVIDIA\DXCache",
                r"AppData\LocalLow\NVIDIA\PerDriverVersion\DXCache",
                r"AppData\LocalLow\NVIDIA\PerDriverVersion\GLCache",
                r"AppData\LocalLow\AMD\DxCache",
                r"AppData\LocalLow\Intel\ShaderCache",
            ];
            let mut v = under("LOCALAPPDATA", &local);
            v.extend(under("USERPROFILE", &low));
            v.extend(under("ProgramData", &[r"NVIDIA Corporation\NV_Cache"]));
            v
        }
        Kind::CrashDumps => under("LOCALAPPDATA", &["CrashDumps"]),
        Kind::Downloads => files::known_folder(Known::Downloads)
            .map(PathBuf::from)
            .into_iter()
            .collect(),
        Kind::RecycleBin => Vec::new(),
    };
    all.retain(|f| f.is_dir());
    all
}

/// The user's Temp folder, which may be emptied. Where it isn't set (somebody deleted the
/// variables), Windows calls the profile or its own folder that: `None` then, and wherever else
/// something lies in it that is to stay.
/// <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-gettemppath2w>
pub fn temp_folder() -> Option<PathBuf> {
    use Known::*;
    let known = [
        Profile,
        Desktop,
        Documents,
        Downloads,
        Pictures,
        Music,
        Videos,
        ProgramFiles,
    ];
    let known = known
        .into_iter()
        .filter_map(files::known_folder)
        .map(PathBuf::from);
    let vars = ["windir", "LOCALAPPDATA", "APPDATA", "ProgramData"];
    let vars = vars
        .into_iter()
        .filter_map(|v| std::env::var_os(v).map(PathBuf::from));
    // By one name: "C:\Users\SOMEBO~1" and "C:\Users\Somebody" are the same.
    let whole = |p: PathBuf| std::fs::canonicalize(&p).unwrap_or(p);
    let keep: Vec<PathBuf> = known.chain(vars).map(whole).collect();
    let temp = std::env::temp_dir();
    only_temporary(&whole(temp.clone()), &keep).then_some(temp)
}

/// Whether nothing of `keep` is `dir`, or lies in it. (Pure; unit tested.)
fn only_temporary(dir: &Path, keep: &[PathBuf]) -> bool {
    let text = |p: &Path| p.to_string_lossy().to_lowercase();
    let dir = PathBuf::from(text(dir));
    !keep.iter().any(|k| Path::new(&text(k)).starts_with(&dir))
}

/// Empties a kind's folders.
fn clean_kind(k: Kind) -> Cleaned {
    let cutoff = (k == Kind::Temp).then(|| SystemTime::now() - TEMP_MIN_AGE);
    let mut all = Cleaned::default();
    for f in folders(k) {
        let c = clean(&f, cutoff);
        all.files += c.files;
        all.bytes += c.bytes;
        all.kept += c.kept;
    }
    all
}

/// Bytes of the files under `dir` (links and junctions are not followed).
pub fn folder_size(dir: &Path) -> u64 {
    let mut size = 0;
    // Not by calling itself: folders can be nested deeper than a thread has room for.
    let mut left = vec![dir.to_path_buf()];
    while let Some(d) = left.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_symlink() => {}
                Ok(t) if t.is_dir() => left.push(e.path()),
                Ok(_) => size += e.metadata().map(|m| m.len()).unwrap_or(0),
                Err(_) => {}
            }
        }
    }
    size
}

/// Deletes the files under `dir` made and last written before `cutoff` (all of them with `None`),
/// then the folders left empty. Files that can't be deleted are counted and kept; `dir`
/// itself stays. Never follows links or junctions.
pub fn clean(dir: &Path, cutoff: Option<SystemTime>) -> Cleaned {
    let mut c = Cleaned::default();
    let mut left = vec![dir.to_path_buf()];
    // Every folder after the one it is in.
    let mut folders = Vec::new();
    while let Some(d) = left.pop() {
        clean_one(&d, cutoff, &mut c, &mut left);
        folders.push(d);
    }
    for d in folders.iter().skip(1).rev() {
        let _ = std::fs::remove_dir(d); // only succeeds when empty
    }
    c
}

/// Deletes the files right in `dir`; the folders in it are noted in `left`.
fn clean_one(dir: &Path, cutoff: Option<SystemTime>, c: &mut Cleaned, left: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        match e.file_type() {
            Ok(t) if t.is_symlink() => {}
            Ok(t) if t.is_dir() => left.push(path),
            Ok(_) => {
                let Ok(meta) = e.metadata() else {
                    c.kept += 1;
                    continue;
                };
                // What an installer unpacks keeps the date it was written long ago.
                let old = cutoff.is_none_or(|t| {
                    meta.modified().is_ok_and(|m| m < t) && meta.created().is_ok_and(|m| m < t)
                });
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
}

fn measure(k: Kind) -> Option<u64> {
    match k {
        Kind::RecycleBin => crow_win32::recycle::totals().map(|t| t.1),
        _ => Some(folders(k).iter().map(|d| folder_size(d)).sum()),
    }
}

/// Reads the drives, all of them.
fn read_drives(r: &crate::page::Reply<Msg>) {
    r.send(Msg::Drives(files::drives()));
}

/// Measures what can be cleaned up, or `one` of it, and how full the drives are.
fn measure_all(one: Option<Kind>) -> impl FnOnce(&crate::page::Reply<Msg>) + Send + 'static {
    move |r| {
        let _com = crow_win32::com::init_sta();
        for (k, ..) in KINDS {
            if one.is_none_or(|o| o == k) {
                r.send(Msg::Size(k, measure(k)));
            }
        }
        read_drives(r);
    }
}

impl StoragePage {
    /// Reads the drives and starts measuring (on a worker when `win` is given, otherwise
    /// right away, for snapshots).
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let mut p = Self {
            drives: files::drives_here(),
            sizes: [None; 5],
            busy: None,
            armed: None,
            worker: Worker::new(win),
            measured: Instant::now(),
            st: Styles {
                head: r.text_style(FONT, 13.0, S, Align::Leading)?,
                title: r.text_style(FONT, 13.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                value: r.text_style(FONT, 12.5, S, Align::Trailing)?,
                glyph: r.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
            more: ListPage::new(r, More::new(win))?,
        };
        p.worker.run(measure_all(None));
        p.poll();
        Ok(p)
    }

    /// Takes what the worker found. Returns a message to show, if a cleanup finished.
    fn poll(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Drives(d) => self.drives = d,
                Msg::Size(k, s) => self.sizes[kind_index(k)] = Some(s),
                Msg::Cleaned(k, c) => {
                    self.busy = None;
                    self.sizes[kind_index(k)] = None;
                    let s = if c.files == 1 { "" } else { "s" };
                    let mut text = format!("Freed {} ({} file{s})", size_text(c.bytes), c.files);
                    if c.kept > 0 {
                        text.push_str(&format!("; {} in use or protected were kept", c.kept));
                    }
                    note = Some((text, false));
                    // Measure that one again.
                    self.worker.then(measure_all(Some(k)));
                }
            }
        }
        note
    }

    fn armed(&self, k: Kind) -> bool {
        self.armed
            .is_some_and(|(a, t)| a == k && t.elapsed() < CONFIRM)
    }

    /// Applies a click.
    fn apply(&mut self, hit: Hit, win: Win) -> Note {
        let open = |target: String| {
            open_in_files(&target)
                .err()
                .map(|e| (format!("Can't open it: {}", e.message()), true))
        };
        match hit {
            Hit::Drive(i) => open(self.drives.get(i)?.root.clone()),
            Hit::Act(Kind::RecycleBin) => open("shell:RecycleBinFolder".into()),
            Hit::Act(Kind::Downloads) => open(
                folders(Kind::Downloads)
                    .first()?
                    .to_string_lossy()
                    .into_owned(),
            ),
            Hit::Act(k) => {
                if self.busy.is_some() {
                    return None;
                }
                let second = |a: (Kind, Instant)| !rest_of_double_click(a.1);
                if !self.armed(k) || !self.armed.is_some_and(second) {
                    self.armed = Some((k, Instant::now()));
                    win.kill_timer(crate::TIMER_DISARM);
                    win.set_timer(crate::TIMER_DISARM, CONFIRM.as_millis() as u32 + 50);
                    return None;
                }
                self.armed = None;
                self.busy = Some(k);
                self.worker
                    .then(move |r| r.send(Msg::Cleaned(k, clean_kind(k))));
                None
            }
            Hit::Link(i) => match LINKS.get(i)?.1 {
                Ok(page) => page.run(win),
                Err(group) => {
                    let area = Rect::new(0.0, 0.0, 800.0, 0.0); // the width hardly matters
                    let y = self.own_height(area) + self.more.group_top(area, group);
                    win.post(crate::page::SCROLL_TO, y as usize, 0);
                    None
                }
            },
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

    /// Where what the page itself draws ends, and the rest begins.
    fn own_height(&self, area: Rect) -> f32 {
        self.link_rects(area)
            .first()
            .map_or(0.0, |r| r.bottom() + 16.0 - area.y)
    }

    fn below(&self, area: Rect) -> Rect {
        let y = self.own_height(area);
        Rect::new(area.x, area.y + y, area.w, area.h)
    }

    fn own_hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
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

    fn draw_own(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>) {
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
            c.fill_round_rect(g, 10.0, ACCENT.with_alpha(0.18));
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
            let cleanable = matches!(k, Kind::Temp | Kind::Graphics | Kind::CrashDumps);
            let armed = self.armed(k);
            let label = match (cleanable, armed, self.busy == Some(k)) {
                (_, _, true) => "Clearing…",
                (true, true, _) => "Click again",
                (true, false, _) => "Clear",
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

/// The ids of the page's own things; those of [`More`] begin at [`storage_more::FIRST`].
const ACT: usize = 100;
const LINK: usize = 200;

impl Hit {
    fn id(self) -> usize {
        match self {
            Hit::Drive(i) => i,
            Hit::Act(k) => ACT + kind_index(k),
            Hit::Link(i) => LINK + i,
        }
    }

    fn of(id: usize) -> Option<Self> {
        match id {
            0..ACT => Some(Hit::Drive(id)),
            ACT..LINK => Some(Hit::Act(KINDS.get(id - ACT)?.0)),
            LINK..storage_more::FIRST => Some(Hit::Link(id - LINK)),
            _ => None,
        }
    }
}

impl Page for StoragePage {
    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        self.more.place(self.below(area), title)
    }

    fn refresh(&mut self) {
        // Not each time Settings comes to the front.
        if self.measured.elapsed() > MEASURE_AGAIN {
            self.measured = Instant::now();
            self.worker.run(measure_all(None));
            self.more.refresh();
        } else {
            self.worker.run(read_drives);
        }
    }

    fn woke(&mut self) -> Note {
        let note = self.more.woke();
        self.poll().or(note)
    }

    fn busy(&self) -> bool {
        self.busy.is_some() || self.more.busy()
    }

    fn height(&self, area: Rect) -> f32 {
        self.own_height(area) + self.more.height(area)
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        self.own_hit(area, x, y)
            .map(Hit::id)
            .or_else(|| self.more.hit(self.below(area), x, y))
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        let below = self.below(area);
        let own = Rect::new(area.x, area.y, area.w, below.y - area.y);
        let mut v = stops::find(own, |x, y| self.own_hit(area, x, y).map(Hit::id));
        v.extend(self.more.stops(below));
        v
    }

    fn typing(&self) -> Option<usize> {
        self.more.typing()
    }

    fn is_field(&self, hit: usize) -> bool {
        self.more.is_field(hit)
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        self.more.nudge(hit, by, area)
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match Hit::of(id) {
            Some(h) => self.apply(h, win),
            None => self.more.click(id, win),
        }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        self.more.typed(c)
    }

    fn pasted(&mut self, text: &str) {
        self.more.pasted(text);
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        self.draw_own(c, area, hover.and_then(Hit::of));
        Page::draw(&self.more, c, r, self.below(area), view, hover);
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
    if f >= K * K * K * K {
        format!("{:.1} TB", f / (K * K * K * K))
    } else if f >= K * K * K {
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
    use super::{Hit, KINDS, Kind, clean, folder_size, size_text};

    #[test]
    fn only_what_is_temporary_is_emptied() {
        use super::{Path, PathBuf, only_temporary, temp_folder};
        let keep = [
            r"C:\Users\Me",
            r"C:\Users\Me\AppData\Local",
            r"C:\Windows",
            r"D:\Papers",
        ];
        let keep = keep.map(PathBuf::from);
        let ok = |p: &str| only_temporary(Path::new(p), &keep);
        for p in [
            r"C:\Users\Me\AppData\Local\Temp",
            r"C:\Windows\Temp",
            r"R:\",
            r"C:\Users\Me2",
        ] {
            assert!(ok(p), "{p}");
        }
        // What Windows says where TMP and TEMP are gone, and other odd places.
        for p in [
            r"c:\users\me\",
            r"C:\windows",
            r"C:\",
            r"D:\",
            r"C:\Users\Me\AppData",
        ] {
            assert!(!ok(p), "{p}");
        }
        // This PC's is one.
        assert!(temp_folder().is_some());
    }
    use std::time::{Duration, SystemTime};

    #[test]
    fn hits_travel_as_numbers() {
        let acts = KINDS.map(|k| Hit::Act(k.0));
        for h in acts.into_iter().chain([Hit::Drive(3), Hit::Link(2)]) {
            assert_eq!(Hit::of(h.id()), Some(h));
        }
        assert_eq!(Hit::Act(Kind::Temp).id(), 100);
        assert_eq!(Hit::of(1000), None);
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(size_text(0), "0 KB");
        assert_eq!(size_text(300), "1 KB");
        assert_eq!(size_text(5 * 1024 * 1024), "5 MB");
        assert_eq!(size_text(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
        assert_eq!(size_text(14_891_000_000_000), "13.5 TB");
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

    #[test]
    fn folders_may_be_nested_deeply() {
        let root = std::env::temp_dir().join(format!("crow-deep-{}", std::process::id()));
        let deep = (0..200).fold(root.clone(), |d, _| d.join("d"));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("a.tmp"), b"12345").unwrap();
        // With little room on the stack, as if there were many more.
        let dir = root.clone();
        let t = std::thread::Builder::new().stack_size(128 * 1024);
        let t = t.spawn(move || (folder_size(&dir), clean(&dir, None).files));
        assert_eq!(t.unwrap().join().unwrap(), (5, 1));
        assert!(root.exists() && !root.join("d").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
