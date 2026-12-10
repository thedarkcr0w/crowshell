//! CrowShell Scan: scans pages into Pictures\Scans, as PDF, PNG or JPEG.
//!
//! Preview shows what lies on the scanner; a part of it can be marked with the mouse. A PDF
//! takes more pages one after the other. Space looks, Enter scans, Esc stops.
//!
//! ```text
//! crowshell-scan [scanner's name]
//! crowshell-scan --snapshot out.png [empty]
//! ```
//!
//! Known gaps: written without a scanner at hand, by Windows' documentation alone; no
//! straightening, no brightness, TWAIN-only scanners (those without a WIA driver) are not
//! seen.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod pdf;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Backend, Color, Image, Pixels, Rect, Renderer};
use crow_theme::{ACCENT, AMBER, FAINT, MUTED, TEXT};
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, Ui};
use crow_ui::menu::Entry;
use crow_win32::files::{self, Known};
use crow_win32::msg::{VK_ESCAPE, VK_F5, VK_RETURN};
use crow_win32::scan::{self, Can, Colors, Order, Scanner, Source, Stop};
use crow_win32::services::{self, StartType};
use crow_win32::{console, dpi, filesapp, shell};

const CLASS: &str = "CrowShell.Scan";
const SIZE: (f32, f32) = (860.0, 660.0);
const TITLE_H: f32 = 44.0;
const SIDE_W: f32 = 250.0;
const PAD: f32 = 18.0;

const SCANNER: Id = (1, 0);
const SOURCE: u16 = 2;
const COLOR: u16 = 3;
const DPI: u16 = 4;
const FORMAT: u16 = 5;
const BOTH: Id = (6, 0);
const LOOK: Id = (7, 0);
const SCAN: Id = (8, 0);
const STOP: Id = (9, 0);
const OPEN: Id = (10, 0);
const SHOW: Id = (11, 0);
const MORE: Id = (12, 0);
const PAPER: Id = (13, 0);
const AGAIN: Id = (14, 0);

/// Menu entries: scanner `i` is `M_SCANNER + i`.
const M_AGAIN: usize = 1;
const M_SCANNER: usize = 100;

/// While the scanner works: the bar that goes to and fro.
const T_WORK: usize = 1;
const WORK_MS: u32 = 40;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Format {
    Pdf,
    Png,
    Jpeg,
}

impl Format {
    const ALL: [Format; 3] = [Format::Pdf, Format::Png, Format::Jpeg];

    fn name(self) -> &'static str {
        match self {
            Format::Pdf => "PDF",
            Format::Png => "PNG",
            Format::Jpeg => "JPEG",
        }
    }

    fn ext(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Png => "png",
            Format::Jpeg => "jpg",
        }
    }
}

struct Scanned {
    files: Vec<PathBuf>,
    /// Of the PDF, for more to come.
    pages: Vec<pdf::Page>,
    view: Option<Pixels>,
}

enum Msg {
    /// The scanners, or why there are none.
    Scanners(Result<Vec<Scanner>, String>),
    /// What a scanner (its id) can do.
    Can(String, Result<Vec<Can>, String>),
    Looked(Result<Pixels, String>),
    Done(Result<Scanned, String>),
}

struct Window {
    dir: PathBuf,
    /// The scanner asked for on the command line.
    wish: String,
    /// `None` while they are looked for.
    scanners: Option<Vec<Scanner>>,
    /// Why there are none.
    sorry: String,
    chosen: usize,
    can: Vec<Can>,
    source: usize,
    colors: Colors,
    dpi: u32,
    both_sides: bool,
    format: Format,
    /// What the scanner does now.
    doing: Option<&'static str>,
    stop: Stop,
    ticks: u32,
    /// What is shown, and whether it is a preview.
    view: Option<(Image, bool)>,
    /// Where it was drawn.
    at: Rect,
    /// The part that is marked, in parts of the whole.
    part: Option<Rect>,
    /// Where marking began.
    from: Option<(f32, f32)>,
    files: Vec<PathBuf>,
    pages: Vec<pdf::Page>,
    note: String,
    bad: bool,
    channel: (Sender<Msg>, Receiver<Msg>),
}

/// The resolutions offered that a scanner can do (pure; unit tested).
fn resolutions(c: &Can) -> Vec<u32> {
    let (least, most) = c.dpi;
    [75, 150, 300, 600, 1200]
        .into_iter()
        .filter(|d| most > 0 && (least..=most).contains(d))
        .collect()
}

/// "Scan 3.pdf": the first name of no file in a folder, whatever its ending.
fn new_name(dir: &Path, ext: &str) -> PathBuf {
    let taken: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some(e.path().file_stem()?.to_string_lossy().to_lowercase()))
        .collect();
    let n = (1..).find(|n| !taken.contains(&format!("scan {n}")));
    dir.join(format!("Scan {}.{ext}", n.unwrap_or(1)))
}

/// The marked part between two points, inside `at`, in parts of it (pure; unit tested).
fn marked(at: Rect, a: (f32, f32), b: (f32, f32)) -> Option<Rect> {
    let x = |v: f32| ((v - at.x) / at.w.max(1.0)).clamp(0.0, 1.0);
    let y = |v: f32| ((v - at.y) / at.h.max(1.0)).clamp(0.0, 1.0);
    let (l, r) = (x(a.0.min(b.0)), x(a.0.max(b.0)));
    let (t, u) = (y(a.1.min(b.1)), y(a.1.max(b.1)));
    let big = r - l > 0.02 && u - t > 0.02;
    big.then(|| Rect::new(l, t, r - l, u - t))
}

fn whole() -> (u32, u32) {
    (u32::MAX, u32::MAX)
}

/// Scans and saves: the files, and what to show.
fn scan_and_save(
    order: &Order,
    format: Format,
    dir: &Path,
    mut pages: Vec<pdf::Page>,
    more_of: Option<PathBuf>,
    stop: &Stop,
) -> Result<Scanned, String> {
    let words = |e: std::io::Error| e.to_string();
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let temp = std::env::temp_dir().join(format!("crowshell-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).map_err(words)?;
    let work = || -> Result<Scanned, String> {
        let found = scan::scan(order, &temp, stop).map_err(|e| scan::trouble(&e))?;
        let Some(last) = found.last() else {
            return Err("No page came out of it.".into());
        };
        let r = Renderer::new().map_err(|e| e.message())?;
        let read = |p: &Path, max| {
            r.decode_photo(&p.to_string_lossy(), max, 0)
                .map(|p| p.pixels)
                .map_err(|e| format!("The scan can't be read: {}", e.message()))
        };
        let view = read(last, (1600, 1600)).ok();
        let mut files = Vec::new();
        if format == Format::Pdf {
            for (i, f) in found.iter().enumerate() {
                let p = read(f, whole())?;
                let jpeg = temp.join(format!("page {i}.jpg"));
                r.save_picture(&jpeg, &p).map_err(|e| e.message())?;
                pages.push(pdf::Page {
                    jpeg: std::fs::read(&jpeg).map_err(words)?,
                    width: p.width,
                    height: p.height,
                    dpi: if order.dpi > 0 { order.dpi } else { 300 },
                });
            }
            let path = more_of.unwrap_or_else(|| new_name(dir, "pdf"));
            // Written beside it first: what is there stays whole if something goes wrong.
            let new = path.with_extension("pdf.new");
            std::fs::write(&new, pdf::write(&pages)).map_err(words)?;
            std::fs::rename(&new, &path).map_err(words)?;
            files.push(path);
        } else {
            for f in &found {
                let path = new_name(dir, format.ext());
                let same = f.extension().is_some_and(|e| {
                    let e = e.to_string_lossy().to_lowercase();
                    e == format.ext() || (e == "jpeg" && format == Format::Jpeg)
                });
                if same {
                    std::fs::copy(f, &path).map_err(words)?;
                } else {
                    let p = read(f, whole())?;
                    r.save_picture(&path, &p).map_err(|e| e.message())?;
                }
                files.push(path);
            }
        }
        Ok(Scanned { files, pages, view })
    };
    let done = work();
    let _ = std::fs::remove_dir_all(&temp);
    done
}

fn look(scanner: &str, source: Source) -> Result<Pixels, String> {
    let file = std::env::temp_dir().join(format!("crowshell-look-{}.bmp", std::process::id()));
    let done = scan::preview(scanner, source, &file).map_err(|e| scan::trouble(&e));
    let seen = match done {
        Ok(true) => Renderer::new()
            .and_then(|r| r.decode_photo(&file.to_string_lossy(), (1600, 1600), 0))
            .map(|p| p.pixels)
            .map_err(|e| e.message()),
        Ok(false) => Err("The scanner gave no preview.".into()),
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_file(&file);
    seen
}

fn find() -> Result<Vec<Scanner>, String> {
    let found = scan::list().map_err(|e| e.message())?;
    if found.is_empty() {
        let off = services::config("StiSvc").is_ok_and(|c| c.start == Some(StartType::Disabled));
        return Err(if off {
            "Windows' scanning service is off: Settings, Background turns it on.".into()
        } else {
            "Plug it in and turn it on. One on the network is added in Settings, Devices.".into()
        });
    }
    Ok(found)
}

impl Window {
    fn new(dir: PathBuf, wish: String) -> Self {
        Self {
            dir,
            wish,
            scanners: None,
            sorry: String::new(),
            chosen: 0,
            can: Vec::new(),
            source: 0,
            colors: Colors::Color,
            dpi: 300,
            both_sides: false,
            format: Format::Pdf,
            doing: None,
            stop: Stop::default(),
            ticks: 0,
            view: None,
            at: Rect::new(0.0, 0.0, 0.0, 0.0),
            part: None,
            from: None,
            files: Vec::new(),
            pages: Vec::new(),
            note: String::new(),
            bad: false,
            channel: channel(),
        }
    }

    /// Does `f` on a thread of its own (scanners want a multithreaded apartment).
    fn work(&self, cx: &Cx<'_>, f: impl FnOnce() -> Msg + Send + 'static) {
        let Some(win) = cx.win else { return };
        let tx = self.channel.0.clone();
        let spawned = std::thread::Builder::new()
            .name("scanner".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta();
                if tx.send(f()).is_ok() {
                    win.post(app::READY, 0, 0);
                }
            });
        if let Err(e) = spawned {
            eprintln!("worker not started: {e}");
        }
    }

    fn look_for_scanners(&mut self, cx: &Cx<'_>) {
        self.scanners = None;
        self.can.clear();
        self.work(cx, || Msg::Scanners(find()));
    }

    fn scanner(&self) -> Option<&Scanner> {
        self.scanners.as_ref()?.get(self.chosen)
    }

    fn can(&self) -> Option<&Can> {
        self.can.get(self.source)
    }

    /// Asks the scanner that is chosen what it can do.
    fn ask(&mut self, cx: &Cx<'_>) {
        self.can.clear();
        self.view = None;
        self.part = None;
        if let Some(s) = self.scanner() {
            let id = s.id.clone();
            self.work(cx, move || {
                let can = scan::abilities(&id).map_err(|e| scan::trouble(&e));
                Msg::Can(id, can)
            });
        }
    }

    /// Keeps what is chosen to what the scanner can do.
    fn fit(&mut self) {
        let Some(c) = self.can.get(self.source) else {
            return;
        };
        if !c.colors.is_empty() && !c.colors.contains(&self.colors) {
            self.colors = c.colors[0];
        }
        let all = resolutions(c);
        if !all.is_empty() && !all.contains(&self.dpi) {
            self.dpi = *all.iter().min_by_key(|d| d.abs_diff(300)).unwrap_or(&300);
        }
        self.both_sides &= c.both_sides;
    }

    fn begin(&mut self, cx: &Cx<'_>, what: &'static str) {
        self.doing = Some(what);
        self.note.clear();
        self.ticks = 0;
        cx.timer(T_WORK, WORK_MS);
    }

    fn preview(&mut self, cx: &Cx<'_>) {
        let (Some(s), Some(c)) = (self.scanner(), self.can()) else {
            return;
        };
        if self.doing.is_some() || !c.preview {
            return;
        }
        let (id, source) = (s.id.clone(), c.source);
        self.part = None;
        self.begin(cx, "Looking\u{2026}");
        self.work(cx, move || Msg::Looked(look(&id, source)));
    }

    /// `more`: the pages go on the PDF that was scanned last.
    fn scan(&mut self, cx: &Cx<'_>, more: bool) {
        let (Some(s), Some(c)) = (self.scanner(), self.can()) else {
            return;
        };
        if self.doing.is_some() {
            return;
        }
        let preview = matches!(self.view, Some((_, true)));
        let area = self.part.filter(|_| preview).map(|p| {
            let (w, h) = c.size;
            (p.x * w, p.y * h, p.w * w, p.h * h)
        });
        let order = Order {
            scanner: s.id.clone(),
            source: c.source,
            colors: self.colors,
            dpi: if c.dpi.1 > 0 { self.dpi } else { 0 },
            both_sides: self.both_sides,
            area,
        };
        let (format, dir) = (self.format, self.dir.clone());
        let (pages, more_of) = if more && format == Format::Pdf {
            (std::mem::take(&mut self.pages), self.files.first().cloned())
        } else {
            (Vec::new(), None)
        };
        self.begin(cx, "Scanning\u{2026}");
        let stop = self.stop.clone();
        self.work(cx, move || {
            Msg::Done(scan_and_save(&order, format, &dir, pages, more_of, &stop))
        });
    }

    fn take(&mut self, cx: &Cx<'_>) {
        let news: Vec<Msg> = self.channel.1.try_iter().collect();
        for m in news {
            match m {
                Msg::Scanners(Ok(all)) => {
                    let wish = all.iter().position(|s| s.name == self.wish);
                    self.chosen = wish.unwrap_or(0);
                    self.scanners = Some(all);
                    self.ask(cx);
                }
                Msg::Scanners(Err(e)) => {
                    self.scanners = Some(Vec::new());
                    self.sorry = e;
                }
                Msg::Can(id, can) => {
                    if self.scanner().is_none_or(|s| s.id != id) {
                        continue; // another one was chosen meanwhile
                    }
                    match can {
                        Ok(v) => {
                            self.can = v;
                            self.source = 0;
                            self.fit();
                        }
                        Err(e) => self.say(e, true),
                    }
                }
                Msg::Looked(p) => {
                    self.end(cx);
                    match p {
                        Ok(p) => self.show(cx.r, &p, true),
                        Err(e) => self.say(e, true),
                    }
                }
                Msg::Done(d) => {
                    self.end(cx);
                    match d {
                        Ok(d) => self.scanned(cx.r, d),
                        Err(e) => self.say(e, true),
                    }
                }
            }
        }
    }

    fn scanned(&mut self, r: &Renderer, d: Scanned) {
        let name = |p: &PathBuf| {
            let n = p.file_name().unwrap_or_default();
            n.to_string_lossy().into_owned()
        };
        let text = match d.files.as_slice() {
            [one] if d.pages.len() > 1 => format!("{}, {} pages", name(one), d.pages.len()),
            [one] => name(one),
            all => format!("{} pictures", all.len()),
        };
        self.files = d.files;
        self.pages = d.pages;
        self.part = None;
        self.view = None;
        if let Some(p) = &d.view {
            self.show(r, p, false);
        }
        self.say(format!("Saved: {text}"), false);
    }

    fn show(&mut self, r: &Renderer, p: &Pixels, preview: bool) {
        self.view = r.image_from_pixels(p, 96.0).ok().map(|i| (i, preview));
    }

    fn end(&mut self, cx: &Cx<'_>) {
        self.doing = None;
        cx.stop(T_WORK);
    }

    fn say(&mut self, text: String, bad: bool) {
        self.note = text;
        self.bad = bad;
    }

    fn open(&mut self) {
        let Some(f) = self.files.first() else { return };
        let photos = filesapp::companion("crowshell-photos.exe");
        let pdf = f.extension().is_some_and(|e| e == "pdf");
        let r = match photos.filter(|_| !pdf) {
            Some(p) => shell::run(&p.to_string_lossy(), &format!("\"{}\"", f.display())),
            None => shell::open(&f.to_string_lossy()),
        };
        if let Err(e) = r {
            self.say(format!("Can't open it: {}", e.message()), true);
        }
    }

    fn show_in_files(&mut self) {
        let Some(p) = filesapp::companion("crowshell-files.exe") else {
            return;
        };
        let _ = std::fs::create_dir_all(&self.dir);
        let args = match self.files.first() {
            Some(f) => format!("--select \"{}\"", f.display()),
            None => format!("\"{}\"", self.dir.display()),
        };
        if let Err(e) = shell::run(&p.to_string_lossy(), &args) {
            self.say(format!("Can't open Files: {}", e.message()), true);
        }
    }

    // --- Drawing ---

    fn draw_paper(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        ui.c.fill_round_rect(r, 12.0, Color::rgba(0, 0, 0, 0.22));
        let middle = r.y + r.h / 2.0;
        let line = |dy: f32| Rect::new(r.x + 24.0, middle + dy, r.w - 48.0, 24.0);
        match &self.view {
            Some((img, preview)) => {
                let room = r.inset(16.0, 16.0);
                let (w, h) = img.size();
                let (w, h) = (w.max(1) as f32, h.max(1) as f32);
                let s = (room.w / w).min(room.h / h);
                let (w, h) = (w * s, h * s);
                self.at = Rect::new(
                    room.x + (room.w - w) / 2.0,
                    room.y + (room.h - h) / 2.0,
                    w,
                    h,
                );
                ui.c.photo(img, self.at, 1.0, false);
                if *preview {
                    ui.hit(self.at, PAPER);
                }
                if let Some(p) = self.part.filter(|_| *preview) {
                    let a = self.at;
                    let m = Rect::new(a.x + p.x * a.w, a.y + p.y * a.h, p.w * a.w, p.h * a.h);
                    let dark = Color::rgba(0, 0, 0, 0.45);
                    let c = &mut ui.c;
                    c.fill_rect(Rect::new(a.x, a.y, a.w, m.y - a.y), dark);
                    c.fill_rect(
                        Rect::new(a.x, m.bottom(), a.w, a.bottom() - m.bottom()),
                        dark,
                    );
                    c.fill_rect(Rect::new(a.x, m.y, m.x - a.x, m.h), dark);
                    c.fill_rect(Rect::new(m.right(), m.y, a.right() - m.right(), m.h), dark);
                    c.stroke_round_rect(m, 2.0, ACCENT, 2.0);
                }
            }
            None => {
                let big = Rect::new(r.x, middle - 70.0, r.w, 50.0);
                ui.glyph('\u{E8FE}', &st.glyph_big, big, FAINT);
                let (title, sub) = match &self.scanners {
                    None => ("Looking for scanners\u{2026}", String::new()),
                    Some(v) if v.is_empty() => ("No scanner was found", self.sorry.clone()),
                    Some(_) if self.can.is_empty() && self.note.is_empty() => {
                        ("Asking the scanner\u{2026}", String::new())
                    }
                    Some(_) => (
                        "Put the page in",
                        "Preview shows it; a part of it can be marked then".to_string(),
                    ),
                };
                ui.text(title, &st.strong_c, line(-10.0), TEXT);
                ui.text(&sub, &st.small_c, line(14.0), MUTED);
                if self.scanners.as_ref().is_some_and(|v| v.is_empty()) {
                    let w = ui.button_w("Look again");
                    let b = Rect::new(r.x + (r.w - w) / 2.0, middle + 52.0, w, 34.0);
                    ui.button(b, "Look again", AGAIN, Kind::Normal);
                }
            }
        }
        if let Some(what) = self.doing {
            let bar = Rect::new(r.x + 40.0, r.bottom() - 34.0, r.w - 80.0, 4.0);
            let white = Color::rgba(255, 255, 255, 0.14);
            ui.c.fill_round_rect(bar, 2.0, white);
            let t = (self.ticks as f32 * 0.04).sin() * 0.5 + 0.5;
            let part = Rect::new(bar.x + t * bar.w * 0.75, bar.y, bar.w * 0.25, bar.h);
            ui.c.fill_round_rect(part, 2.0, ACCENT);
            let t = Rect::new(r.x, bar.y - 28.0, r.w, 22.0);
            ui.text(what, &st.small_c, t, TEXT);
        }
    }

    /// A line of choices under a heading; returns where it ends.
    fn choices(ui: &mut Ui<'_, '_>, r: Rect, title: &str, all: &[(String, Id, Kind)]) -> f32 {
        let st = ui.st;
        ui.text(title, &st.small, Rect::new(r.x, r.y, r.w, 20.0), MUTED);
        let n = all.len().max(1) as f32;
        let w = (r.w - 6.0 * (n - 1.0)) / n;
        for (i, (label, id, kind)) in all.iter().enumerate() {
            let at = Rect::new(r.x + i as f32 * (w + 6.0), r.y + 22.0, w, 32.0);
            ui.button(at, label, *id, *kind);
        }
        r.y + 66.0
    }

    fn draw_side(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        let free = self.doing.is_none();
        let kind = |on: bool| match free {
            true => Kind::Toggle(on),
            false => Kind::Off,
        };
        let mut y = r.y;
        let at = |y: f32| Rect::new(r.x, y, r.w, 60.0);
        let name = self
            .scanner()
            .map_or("None", |s| s.name.as_str())
            .to_string();
        let more = self.scanners.as_ref().is_some_and(|s| !s.is_empty()) && free;
        let k = if more { Kind::Normal } else { Kind::Off };
        y = Self::choices(ui, at(y), "Scanner", &[(name, SCANNER, k)]);
        if let Some(c) = self.can().cloned() {
            if self.can.len() > 1 {
                let all: Vec<_> = self
                    .can
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.source.name().into(), (SOURCE, i), kind(i == self.source)))
                    .collect();
                y = Self::choices(ui, at(y), "Paper", &all);
            }
            if c.both_sides {
                let all = [("Both sides".to_string(), BOTH, kind(self.both_sides))];
                y = Self::choices(ui, at(y), "Sides", &all);
            }
            let all: Vec<_> = c
                .colors
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let name = match m {
                        Colors::Black => "B & W",
                        m => m.name(),
                    };
                    (name.into(), (COLOR, i), kind(*m == self.colors))
                })
                .collect();
            if !all.is_empty() {
                y = Self::choices(ui, at(y), "Color", &all);
            }
            let all: Vec<_> = resolutions(&c)
                .iter()
                .enumerate()
                .map(|(i, d)| (d.to_string(), (DPI, i), kind(*d == self.dpi)))
                .collect();
            if !all.is_empty() {
                y = Self::choices(ui, at(y), "Dots per inch", &all);
            }
            let all: Vec<_> = Format::ALL
                .iter()
                .enumerate()
                .map(|(i, f)| (f.name().into(), (FORMAT, i), kind(*f == self.format)))
                .collect();
            y = Self::choices(ui, at(y), "Save as", &all);
        }
        if !self.note.is_empty() {
            let h = ui.r.measure_height(&app::utf16(&self.note), &st.wrap, r.w);
            let t = Rect::new(r.x, y + 4.0, r.w, h + 4.0);
            let color = if self.bad { AMBER } else { TEXT };
            ui.text(&self.note, &st.wrap, t, color);
            y += h + 14.0;
            if !self.bad && !self.files.is_empty() && free {
                let w = (r.w - 6.0) / 2.0;
                ui.button(Rect::new(r.x, y, w, 32.0), "Open", OPEN, Kind::Normal);
                let b = Rect::new(r.x + w + 6.0, y, w, 32.0);
                ui.button(b, "Show in Files", SHOW, Kind::Normal);
                if !self.pages.is_empty() && self.format == Format::Pdf {
                    let b = Rect::new(r.x, y + 38.0, r.w, 32.0);
                    ui.button(b, "Add another page", MORE, Kind::Normal);
                }
            }
        }
        let b = Rect::new(r.x, r.bottom() - 40.0, r.w, 40.0);
        if !free {
            ui.button(b, "Stop", STOP, Kind::Danger);
            return;
        }
        let ready = self.can().is_some();
        let k = if ready { Kind::Primary } else { Kind::Off };
        ui.button(b, "Scan", SCAN, k);
        if self.can().is_some_and(|c| c.preview) {
            let p = Rect::new(r.x, b.y - 42.0, r.w, 36.0);
            ui.button(p, "Preview", LOOK, Kind::Normal);
        }
    }
}

impl App for Window {
    fn tabs(&self) -> bool {
        true
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        ui.text("Scan", &st.heading, Rect::new(PAD, 4.0, 160.0, 36.0), TEXT);
        let top = TITLE_H + 6.0;
        let side = Rect::new(w - SIDE_W - PAD, top, SIDE_W, h - top - PAD);
        let paper = Rect::new(PAD, top, side.x - 2.0 * PAD, h - top - PAD);
        self.draw_paper(ui, paper);
        self.draw_side(ui, side);
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Start => self.look_for_scanners(cx),
            Ev::Ready => self.take(cx),
            Ev::Timer(T_WORK) => self.ticks += 1,
            Ev::Click(id) => match id {
                SCANNER => {
                    let item = |id, glyph, label: &str| Entry::Item {
                        id,
                        glyph,
                        label: label.into(),
                        danger: false,
                    };
                    let mut all: Vec<Entry> = self
                        .scanners
                        .iter()
                        .flatten()
                        .enumerate()
                        .map(|(i, s)| item(M_SCANNER + i, '\u{E8FE}', &s.name))
                        .collect();
                    all.push(Entry::Separator);
                    all.push(item(M_AGAIN, '\u{E72C}', "Look again"));
                    let at = (cx.size.0 - SIDE_W - PAD, TITLE_H + 62.0);
                    cx.menu(all, at);
                }
                AGAIN => self.look_for_scanners(cx),
                (SOURCE, i) => {
                    self.source = i;
                    self.part = None;
                    self.view = None;
                    self.fit();
                }
                (COLOR, i) => {
                    if let Some(m) = self.can().and_then(|c| c.colors.get(i)) {
                        self.colors = *m;
                    }
                }
                (DPI, i) => {
                    if let Some(d) = self.can().and_then(|c| resolutions(c).get(i).copied()) {
                        self.dpi = d;
                    }
                }
                (FORMAT, i) => self.format = Format::ALL[i.min(2)],
                BOTH => self.both_sides = !self.both_sides,
                LOOK => self.preview(cx),
                SCAN => self.scan(cx, false),
                MORE => self.scan(cx, true),
                STOP => self.stop.stop(),
                OPEN => self.open(),
                SHOW => self.show_in_files(),
                _ => return false,
            },
            Ev::Picked(M_AGAIN) => self.look_for_scanners(cx),
            Ev::Picked(n) if n >= M_SCANNER => {
                self.chosen = n - M_SCANNER;
                self.ask(cx);
            }
            Ev::Down {
                x,
                y,
                id: Some(PAPER),
                button: Button::Left,
                ..
            } if self.doing.is_none() => {
                self.from = Some((x, y));
                self.part = None;
            }
            Ev::Move { x, y } => {
                let Some(a) = self.from else { return false };
                self.part = marked(self.at, a, (x, y));
            }
            Ev::Up { .. } | Ev::Leave => return self.from.take().is_some(),
            Ev::Key(vk) if !cx.mods.ctrl && !cx.mods.alt => match vk {
                0x20 => self.preview(cx), // Space
                k if k == VK_RETURN.0 => self.scan(cx, false),
                k if k == VK_F5.0 => self.look_for_scanners(cx),
                k if k == VK_ESCAPE.0 => {
                    self.part = None;
                    self.stop.stop();
                }
                _ => return false,
            },
            Ev::End => {
                self.stop.stop();
                return false;
            }
            _ => return false,
        }
        true
    }
}

fn folder() -> PathBuf {
    let pictures = files::known_folder(Known::Pictures).unwrap_or_default();
    Path::new(&pictures).join("Scans")
}

/// A made-up scanner, a page that was looked at, and a part of it marked.
fn demo(a: &mut Window, r: &Renderer) {
    let scanner = Scanner {
        id: "x".into(),
        name: "Crow ScanJet 400".into(),
    };
    let can = |source, both_sides| Can {
        source,
        colors: Colors::ALL.to_vec(),
        dpi: (75, 600),
        size: (8.5, 11.7),
        both_sides,
        preview: source == Source::Flatbed,
    };
    a.scanners = Some(vec![scanner]);
    a.can = vec![can(Source::Flatbed, false), can(Source::Feeder, true)];
    let (w, h) = (425u32, 585u32);
    let text = |x: u32, y: u32| (40..360).contains(&x) && (60..520).contains(&y) && y % 22 < 7;
    let data = (0..w * h)
        .flat_map(|i| {
            let v = if text(i % w, i / w) { 90 } else { 246 };
            [v, v, v, 255]
        })
        .collect();
    let page = Pixels {
        width: w,
        height: h,
        data,
    };
    a.show(r, &page, true);
    a.part = Some(Rect::new(0.06, 0.07, 0.82, 0.5));
    a.files = vec![PathBuf::from("Scan 3.pdf")];
    a.pages = vec![
        pdf::Page {
            jpeg: Vec::new(),
            width: 1,
            height: 1,
            dpi: 300,
        };
        2
    ];
    a.say("Saved: Scan 3.pdf, 2 pages".into(), false);
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = app::snapshot_arg(&mut args);
    let wish = args.into_iter().next().unwrap_or_default();
    let go = || -> crow_win32::Result<()> {
        let r = Renderer::new()?;
        if let Some(out) = shot {
            let mut a = Window::new(PathBuf::from("nowhere"), String::new());
            if wish == "empty" {
                a.scanners = Some(Vec::new());
                a.sorry = "Plug it in and turn it on.".into();
            } else {
                demo(&mut a, &r);
            }
            return app::snapshot(&out, SIZE, &r, &mut a, |_| ());
        }
        let a = Window::new(folder(), wish);
        let o = app::Options {
            class: CLASS,
            title: "Scan".into(),
            size: SIZE,
            min: (700.0, 600.0),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_what_the_scanner_can_do() {
        let mut c = Can {
            source: Source::Flatbed,
            colors: Colors::ALL.to_vec(),
            dpi: (100, 600),
            size: (8.5, 11.7),
            both_sides: false,
            preview: true,
        };
        assert_eq!(resolutions(&c), [150, 300, 600]);
        c.dpi = (0, 0);
        assert!(resolutions(&c).is_empty());
    }

    #[test]
    fn marks_a_part() {
        let at = Rect::new(100.0, 100.0, 200.0, 400.0);
        let p = marked(at, (200.0, 500.0), (50.0, 300.0)).unwrap();
        assert_eq!((p.x, p.y, p.w, p.h), (0.0, 0.5, 0.5, 0.5));
        assert!(marked(at, (200.0, 200.0), (201.0, 300.0)).is_none());
    }

    #[test]
    fn names_are_not_taken_twice() {
        let dir = std::env::temp_dir().join(format!("crow-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(new_name(&dir, "pdf").ends_with("Scan 1.pdf"));
        std::fs::write(dir.join("scan 1.PNG"), b"x").unwrap();
        assert!(new_name(&dir, "pdf").ends_with("Scan 2.pdf"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
