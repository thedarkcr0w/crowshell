//! What the window shows: the folder's pictures, the one open, zoom, the filmstrip and the
//! info card; layout, hit testing and drawing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use crow_render::{
    Align, Canvas, Color, Image, Pixels, Rect, Renderer, TextStyle, WEIGHT_NORMAL, WEIGHT_SEMIBOLD,
};
use crow_theme::{ACCENT, FAINT, FONT, FONT_DISPLAY, FONT_ICONS, MUTED, RED, TEXT, window as wt};
use crow_win32::files;
use crow_win32::shell::Bgra;

use crate::loader::{Decoded, Job};
use crate::view::{Motion, View};

pub const BAR_H: f32 = 46.0;
const STRIP_H: f32 = 78.0;
const THUMB: f32 = 54.0;
const PITCH: f32 = THUMB + 7.0;
const M: f32 = 10.0;
const INFO_W: f32 = 290.0;
/// Caption buttons.
const CAP_W: f32 = 46.0;
const CAP_H: f32 = 36.0;
const BTN: f32 = 34.0;
const ZOOM_W: f32 = 54.0;
const ARROW: f32 = 44.0;
const FADE_MS: f32 = 140.0;
const STRIP_MS: f32 = 200.0;
/// The sharpest copy of a picture: as large as Direct2D draws on any recent GPU.
const SHARPEST: (u32, u32) = (8192, 8192);

const EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "jpe", "jfif", "gif", "bmp", "dib", "tif", "tiff", "webp", "ico", "heic",
    "heif", "avif", "jxr", "wdp", "dds", "jxl", "cr2", "cr3", "nef", "arw", "dng", "orf", "rw2",
];

/// The same, to choose files from.
pub const PATTERNS: &str = "*.png;*.jpg;*.jpeg;*.jpe;*.jfif;*.gif;*.bmp;*.dib;*.tif;*.tiff;\
     *.webp;*.ico;*.heic;*.heif;*.avif;*.jxr;*.wdp;*.dds;*.jxl;*.cr2;*.cr3;*.nef;*.arw;*.dng;\
     *.orf;*.rw2";

/// Films, shown among the pictures when the user wants them (`Model::films`), as Windows 10
/// and 11's Photos has them; they play in the program that plays them.
const FILMS: &[&str] = &[
    "mp4", "m4v", "mov", "wmv", "avi", "mkv", "webm", "3gp", "mpg", "mpeg", "m2ts", "mts", "asf",
];
/// The size of the play button over a film.
const PLAY: f32 = 76.0;

/// A folder's pictures (and films, with `films`), by name.
pub fn pictures_in(dir: &Path, films: bool) -> Vec<PathBuf> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .map(|e| (e.file_type().is_ok_and(|t| t.is_file()), e.path()))
                // A link to a picture is one too.
                .filter(|(file, p)| shown(p, films) && (*file || p.is_file()))
                .map(|(_, p)| (name_of(&p).to_lowercase(), p))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| files::natural(&a.0, &b.0));
    v.into_iter().map(|(_, p)| p).collect()
}

/// What opening paths shows: the pictures, which is open, and the folder they are of (none for
/// pictures opened by themselves).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub folder: Option<PathBuf>,
    pub pics: Vec<PathBuf>,
    pub index: usize,
}

/// Reads what opening these shows: one with all there are in its folder (for a folder, its
/// first picture), or only these (of folders, what is in them). Reads the disk: what is not on
/// a drive of the PC's own is read on a thread.
pub fn listing(paths: &[PathBuf], films: bool) -> Listing {
    let [path] = paths else {
        let pics = paths
            .iter()
            .flat_map(|p| match p.is_dir() {
                true => pictures_in(p, films),
                false => vec![p.clone()],
            })
            .collect();
        return Listing {
            folder: None,
            pics,
            index: 0,
        };
    };
    let dir = if path.is_dir() {
        Some(path.as_path())
    } else {
        path.parent().filter(|d| !d.as_os_str().is_empty())
    };
    let dir = dir.unwrap_or(Path::new("."));
    let mut pics = pictures_in(dir, films);
    let mut index = 0;
    if path.is_file() {
        let want = name_of(path).to_lowercase();
        match pics.iter().position(|p| name_of(p).to_lowercase() == want) {
            Some(i) => index = i,
            // A kind of file not known as a picture, opened by name: try it.
            None => pics.insert(0, path.to_path_buf()),
        }
    }
    Listing {
        folder: Some(dir.to_path_buf()),
        pics,
        index,
    }
}

/// What can be shown of these before anything is read: the pictures among them, by their
/// names.
pub fn at_once(paths: &[PathBuf], films: bool) -> Listing {
    Listing {
        folder: None,
        pics: paths.iter().filter(|p| shown(p, films)).cloned().collect(),
        index: 0,
    }
}

/// Whether a path can be looked at on the window's thread: of a network share that is gone,
/// a drive that sleeps or a stick being pulled out Windows says nothing for 20 s and more.
pub fn near(p: &Path) -> bool {
    files::is_on_fixed_drive(&p.to_string_lossy())
}

pub fn is_picture(p: &Path) -> bool {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| EXTENSIONS.contains(&e.as_str()))
}

pub fn is_film(p: &Path) -> bool {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| FILMS.contains(&e.as_str()))
}

/// Whether a file is among those shown.
fn shown(p: &Path, films: bool) -> bool {
    is_picture(p) || (films && is_film(p))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Minimize,
    Maximize,
    CloseWindow,
    ZoomOut,
    ZoomReset,
    ZoomIn,
    Edit,
    Rotate,
    Delete,
    Info,
    Full,
    Menu,
    Prev,
    Next,
    Thumb(usize),
    /// The button over a film.
    Play,
    Stage,
}

/// A picture ready to draw.
struct Slot {
    image: Rc<Image>,
    /// Decoded size, and the size of the whole picture.
    px: (u32, u32),
    full: (u32, u32),
    /// The most it was decoded for.
    max: (u32, u32),
    sharp: Option<Rc<Image>>,
    /// The frames of an animation and how long each shows.
    frames: Vec<(Rc<Image>, u32)>,
    /// Which page of the file it is, and how many there are.
    page: u32,
    pages: u32,
}

/// A number moving smoothly to another (the filmstrip's position).
struct Glide {
    from: f32,
    to: f32,
    start: Option<Instant>,
}

impl Glide {
    fn now(&self) -> f32 {
        let Some(s) = self.start else { return self.to };
        let t = (s.elapsed().as_secs_f32() * 1000.0 / STRIP_MS).min(1.0);
        self.from + (self.to - self.from) * (1.0 - (1.0 - t).powi(3))
    }

    fn go(&mut self, to: f32, smooth: bool) {
        self.from = self.now();
        self.to = to;
        self.start = smooth.then(Instant::now);
    }
}

pub struct Layout {
    pub stage: Rect,
    pub bar: Rect,
    pub strip: Option<Rect>,
    pub info: Option<Rect>,
}

pub struct Model {
    pub renderer: Renderer,
    ui: TextStyle,
    ui_bold: TextStyle,
    small: TextStyle,
    center: TextStyle,
    big: TextStyle,
    glyph: TextStyle,
    glyph_small: TextStyle,
    glyph_big: TextStyle,
    pub pics: Vec<PathBuf>,
    /// Whose pictures they are; none, when they were named one by one.
    pub folder: Option<PathBuf>,
    pub index: usize,
    slots: HashMap<PathBuf, Slot>,
    failed: HashMap<PathBuf, String>,
    thumbs: HashMap<PathBuf, Option<Rc<Image>>>,
    /// Pictures turned in this window (the files stay as they are).
    turns: HashMap<PathBuf, u8>,
    pub motion: Motion,
    /// The picture follows the size of the window.
    pub fitted: bool,
    /// The picture before this one, while it fades out.
    leaving: Option<(Rc<Image>, Rect)>,
    arrived: Option<Instant>,
    strip: Glide,
    pub frame: usize,
    /// The page of the open picture, of a file with several.
    page: u32,
    pub hover: Option<Hit>,
    pub fullscreen: bool,
    /// The bars over a fullscreen picture (the mouse moved lately).
    pub chrome: bool,
    pub info: bool,
    pub opaque: bool,
    pub maximized: bool,
    pub focused: bool,
    pub details: Vec<(&'static str, String)>,
    /// A short message, and whether it is bad news.
    pub note: Option<(String, bool)>,
    /// Device pixels per DIP.
    pub dpr: f32,
    /// Size of the largest display. Pictures are decoded to fit the window, in steps of a
    /// quarter of it ([`Model::quarters`]): a small window does not keep large pictures.
    pub screen: (u32, u32),
    quarters: u32,
    /// The picture is being edited: the editor draws it, and what there is beside it.
    pub editing: bool,
    /// What was opened, read on a thread, came while a picture was edited: shown after.
    held: Option<Listing>,
    /// Motion is on (Windows' "Animation effects").
    pub smooth: bool,
    /// The folder's films are shown too.
    pub films: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Model {
    pub fn new() -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        let (n, s) = (WEIGHT_NORMAL, WEIGHT_SEMIBOLD);
        Ok(Self {
            ui: r.text_style(FONT, 12.5, n, Align::Leading)?,
            ui_bold: r.text_style(FONT, 12.5, s, Align::Leading)?,
            small: r.text_style(FONT, 11.5, n, Align::Leading)?,
            center: r.text_style(FONT, 12.5, n, Align::Center)?,
            big: r.text_style(FONT_DISPLAY, 18.0, s, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 15.0, n, Align::Center)?,
            glyph_small: r.text_style(FONT_ICONS, 10.0, n, Align::Center)?,
            glyph_big: r.text_style(FONT_ICONS, 44.0, n, Align::Center)?,
            renderer: r,
            pics: Vec::new(),
            folder: None,
            index: 0,
            slots: HashMap::new(),
            failed: HashMap::new(),
            thumbs: HashMap::new(),
            turns: HashMap::new(),
            motion: Motion::at(View::HOME),
            fitted: true,
            leaving: None,
            arrived: None,
            strip: Glide {
                from: 0.0,
                to: 0.0,
                start: None,
            },
            frame: 0,
            page: 0,
            hover: None,
            fullscreen: false,
            chrome: true,
            info: false,
            opaque: false,
            maximized: false,
            focused: true,
            details: Vec::new(),
            note: None,
            dpr: 1.0,
            screen: (2560, 1440),
            quarters: 4,
            editing: false,
            held: None,
            smooth: true,
            films: false,
        })
    }

    /// The pictures of `path`'s folder with `path` open; for a folder, its first picture.
    pub fn open(&mut self, path: &Path) {
        self.show_listing(listing(&[path.to_path_buf()], self.films));
    }

    /// Shows what was read of what was opened.
    pub fn show_listing(&mut self, l: Listing) {
        self.folder = l.folder;
        self.pics = l.pics;
        self.index = l.index.min(self.pics.len().saturating_sub(1));
        self.strip.go(self.index as f32, false);
    }

    /// What was opened was read on a thread: it is shown, the picture that is open staying;
    /// while that is edited it is kept for after ([`Model::edited`]). `None`: kept; else
    /// whether the picture that is open is still the same.
    pub fn read_listing(&mut self, l: Listing) -> Option<bool> {
        if self.editing {
            self.held = Some(l);
            return None;
        }
        let same = self.current().is_some() && self.current() == l.pics.get(l.index);
        self.show_listing(l);
        Some(same)
    }

    /// The picture is no longer edited: what came meanwhile is shown, as
    /// [`Model::read_listing`] says.
    pub fn edited(&mut self) -> Option<bool> {
        self.editing = false;
        let l = self.held.take()?;
        self.read_listing(l)
    }

    /// Nothing is left of the picture that was open before another folder was.
    pub fn start_over(&mut self) {
        self.leaving = None;
        self.failed.clear();
        self.arrive();
    }

    /// What is in the folder now; whether that is something else than before. The picture that
    /// is open stays open.
    pub fn listed(&mut self, mut there: Vec<PathBuf>) -> bool {
        let Some(open) = self.current().cloned() else {
            return false;
        };
        if self.folder.is_none() || there.is_empty() {
            return false;
        }
        let same = |a: &Path, b: &Path| a.as_os_str().eq_ignore_ascii_case(b);
        let at = there.iter().position(|p| same(p, &open));
        // One that was opened by its name.
        let at = at.unwrap_or_else(|| {
            there.insert(0, open.clone());
            0
        });
        // As it is written here: by that its picture is known.
        there[at] = open;
        if there == self.pics {
            return false;
        }
        (self.pics, self.index) = (there, at);
        self.strip.go(at as f32, false);
        true
    }

    pub fn current(&self) -> Option<&PathBuf> {
        self.pics.get(self.index)
    }

    /// A film is open.
    pub fn film(&self) -> bool {
        self.current().is_some_and(|p| is_film(p))
    }

    fn slot(&self) -> Option<&Slot> {
        self.slots.get(self.current()?)
    }

    /// Size of the open picture in pixels, once it is decoded.
    pub fn pic(&self) -> Option<(u32, u32)> {
        self.slot().map(|s| s.full)
    }

    /// Which page of a file is shown; of all but the open one, the first.
    pub fn page_of(&self, p: &Path) -> u32 {
        match self.current() {
            Some(open) if open == p => self.page,
            _ => 0,
        }
    }

    /// Turns to the next page of the open picture, or (`by` -1) the one before. False when
    /// there is none.
    pub fn turn_page(&mut self, by: i32) -> bool {
        let pages = self.slot().map_or(1, |s| s.pages);
        match self.page.checked_add_signed(by) {
            Some(to) if to < pages => {
                (self.page, self.fitted) = (to, true);
                true
            }
            _ => false,
        }
    }

    /// "page 2 of 5", of a file with several.
    fn page_text(&self) -> Option<String> {
        let n = self.slot()?.pages;
        (n > 1).then(|| format!("page {} of {n}", self.page + 1))
    }

    pub fn turns_of(&self, p: &Path) -> u8 {
        self.turns.get(p).copied().unwrap_or(0)
    }

    // --- moving between pictures ------------------------------------------------------------

    /// Opens picture `i`; what is shown fades into it.
    pub fn show(&mut self, i: usize, size: (f32, f32)) {
        if i >= self.pics.len() || i == self.index {
            return;
        }
        self.leave(size);
        self.index = i;
        self.arrive();
    }

    fn leave(&mut self, size: (f32, f32)) {
        self.leaving = match (self.smooth, self.slot()) {
            (true, Some(s)) => Some((
                s.frames
                    .get(self.frame)
                    .map_or_else(|| s.image.clone(), |f| f.0.clone()),
                self.motion.now().rect(s.full, self.layout(size).stage),
            )),
            _ => None,
        };
    }

    fn arrive(&mut self) {
        (self.frame, self.page) = (0, 0);
        // Of those that stay, the first page.
        self.slots.retain(|_, s| s.page == 0);
        self.fitted = true;
        self.details.clear();
        self.arrived = (self.smooth && self.slot().is_some()).then(Instant::now);
        self.strip.go(self.index as f32, self.smooth);
        self.motion.jump(View::HOME); // `settle` fits it at the next paint
        let keep = self.neighbours();
        self.slots.retain(|p, _| keep.contains(p));
        let open = self.current().cloned();
        for (p, s) in &mut self.slots {
            if Some(p) != open.as_ref() {
                s.sharp = None;
            }
        }
        if self.thumbs.len() > 400 {
            let (pics, index) = (&self.pics, self.index);
            let near: Vec<&PathBuf> = pics
                .iter()
                .enumerate()
                .filter(|(i, _)| i.abs_diff(index) < 100)
                .map(|(_, p)| p)
                .collect();
            self.thumbs.retain(|p, _| near.contains(&p));
        }
    }

    /// The open picture, the next one and the one before.
    fn neighbours(&self) -> Vec<PathBuf> {
        let i = self.index;
        [Some(i), i.checked_add(1), i.checked_sub(1)]
            .into_iter()
            .flatten()
            .filter_map(|i| self.pics.get(i).cloned())
            .collect()
    }

    /// How many quarters of the display pictures need to be decoded for, to fill the window.
    fn quarters(&self, size: (f32, f32)) -> u32 {
        let stage = self.layout(size).stage;
        let part = |dips: f32, px: u32| dips * self.dpr / px.max(1) as f32;
        let most = part(stage.w, self.screen.0).max(part(stage.h, self.screen.1));
        ((most * 4.0).ceil() as u32).clamp(1, 4)
    }

    /// What to decode now, most wanted first.
    pub fn jobs(&self) -> Vec<Job> {
        let part = |px: u32| (px * self.quarters).div_ceil(4);
        let fits = (part(self.screen.0), part(self.screen.1));
        let job = |path: PathBuf, max| Job {
            turns: self.turns_of(&path),
            page: self.page_of(&path),
            path,
            max,
            sharp: max == SHARPEST,
        };
        let mut v = Vec::new();
        for p in self.neighbours() {
            let there = self.slots.get(&p).map(|s| s.page);
            if there != Some(self.page_of(&p)) && !self.failed.contains_key(&p) {
                v.push(job(p, fits));
            }
        }
        // A sharper copy of the open picture, when it is shown larger than it was decoded: as
        // large as the window when that has grown, all there is when zoomed in.
        if let (Some(p), Some(s)) = (self.current(), self.slot())
            && s.sharp.is_none()
            && s.frames.is_empty()
            && s.page == self.page
            && s.full.0 > s.px.0
        {
            let wide = self.motion.target().scale * self.dpr * s.full.0 as f32;
            if wide > s.px.0 as f32 * 1.02 {
                let k = wide / s.full.0 as f32;
                let tall = k * s.full.1 as f32;
                let enough = |m: (u32, u32)| {
                    s.max.0 < m.0 && wide <= m.0 as f32 * 1.02 && tall <= m.1 as f32 * 1.02
                };
                let max = [fits, self.screen]
                    .into_iter()
                    .find(|m| self.fitted && enough(*m))
                    .unwrap_or(SHARPEST);
                v.insert(0, job(p.clone(), max));
            }
        }
        v
    }

    /// Thumbnails the filmstrip is missing, nearest first.
    pub fn thumb_jobs(&self) -> Vec<(PathBuf, u32)> {
        if self.pics.len() < 2 {
            return Vec::new();
        }
        let px = (THUMB * 1.4 * self.dpr) as u32;
        let mut v: Vec<(usize, &PathBuf)> = self
            .pics
            .iter()
            .enumerate()
            .filter(|(i, p)| i.abs_diff(self.index) < 30 && !self.thumbs.contains_key(*p))
            .collect();
        v.sort_by_key(|(i, _)| i.abs_diff(self.index));
        v.into_iter().map(|(_, p)| (p.clone(), px)).collect()
    }

    /// A decoded picture came back. Returns whether it is the open one.
    pub fn loaded(&mut self, job: &Job, result: Result<Decoded, String>) -> bool {
        if job.turns != self.turns_of(&job.path) || !self.neighbours().contains(&job.path) {
            return false; // turned or left since
        }
        if job.page != self.page_of(&job.path) {
            return false;
        }
        let open = self.current() == Some(&job.path);
        let d = match result {
            Ok(d) => d,
            Err(e) => {
                if let Some(s) = self.slots.get_mut(&job.path) {
                    s.sharp = Some(s.image.clone()); // what there is will do
                    self.page = s.page;
                } else {
                    self.failed.insert(job.path.clone(), e);
                    if open {
                        self.leaving = None;
                    }
                }
                return open;
            }
        };
        let px = (d.photo.pixels.width, d.photo.pixels.height);
        let Some(image) = self.image(&d.photo.pixels) else {
            return open;
        };
        if job.sharp {
            if let Some(s) = self.slots.get_mut(&job.path) {
                s.sharp = Some(image);
            }
            return open;
        }
        let frames = d
            .frames
            .iter()
            .filter_map(|f| Some((self.image(&f.pixels)?, f.ms)))
            .collect();
        let slot = Slot {
            image,
            px,
            full: d.photo.full,
            max: job.max,
            sharp: None,
            frames,
            page: job.page,
            pages: d.pages,
        };
        let first = self.slots.insert(job.path.clone(), slot).is_none();
        if open && first && self.smooth {
            self.arrived = Some(Instant::now());
        }
        open
    }

    /// Lets go of what is only needed while zoomed in, once the picture is whole again.
    pub fn rest(&mut self) {
        let Some(path) = self.current().filter(|_| self.fitted).cloned() else {
            return;
        };
        if let Some(s) = self.slots.get_mut(&path) {
            s.sharp = None;
        }
    }

    /// Lets go of the copies of pictures the GPU has (the window is minimized), and of the
    /// pictures before and after the open one.
    pub fn release(&mut self) {
        self.leaving = None;
        let open = self.current().cloned();
        self.slots.retain(|p, _| Some(p) == open.as_ref());
        for s in self.slots.values() {
            s.image.release();
            s.sharp.iter().for_each(|i| i.release());
            s.frames.iter().for_each(|f| f.0.release());
        }
        self.thumbs.values().flatten().for_each(|i| i.release());
    }

    fn image(&self, p: &Pixels) -> Option<Rc<Image>> {
        self.renderer.image_from_pixels(p, 96.0).ok().map(Rc::new)
    }

    pub fn add_thumb(&mut self, path: PathBuf, px: Option<Bgra>) {
        let img = px.and_then(|b| {
            self.image(&Pixels {
                width: b.width,
                height: b.height,
                data: b.data,
            })
        });
        self.thumbs.insert(path, img);
    }

    /// Takes a picture out of the list (it was deleted).
    pub fn remove(&mut self, path: &Path, size: (f32, f32)) {
        let Some(i) = self.pics.iter().position(|p| p == path) else {
            return;
        };
        let open = i == self.index;
        if open {
            self.leave(size);
        }
        self.pics.remove(i);
        self.slots.remove(path);
        if i < self.index || self.index >= self.pics.len() {
            self.index = self.index.saturating_sub(1);
        }
        if open {
            self.arrive();
        } else {
            self.strip.go(self.index as f32, false);
        }
    }

    /// A picture's file became another: it is read again.
    pub fn changed(&mut self, path: &Path) {
        self.slots.remove(path);
        self.failed.remove(path);
        self.thumbs.remove(path);
        self.turns.remove(path);
        self.details.clear();
        self.leaving = None;
        self.fitted = true;
        (self.frame, self.page) = (0, 0);
    }

    /// A new picture of this folder: it is opened.
    pub fn added(&mut self, path: PathBuf, size: (f32, f32)) {
        let key = |p: &Path| name_of(p).to_lowercase();
        let name = key(&path);
        let at = self
            .pics
            .iter()
            .position(|p| files::natural(&key(p), &name).is_gt())
            .unwrap_or(self.pics.len());
        self.leave(size);
        self.pics.insert(at, path);
        self.index = at;
        self.arrive();
    }

    /// Turns the open picture a quarter clockwise.
    pub fn rotate(&mut self) {
        if let Some(p) = self.current().cloned() {
            let t = (self.turns_of(&p) + 1) % 4;
            self.turns.insert(p.clone(), t);
            self.slots.remove(&p);
            self.leaving = None;
            self.frame = 0;
            self.fitted = true;
        }
    }

    /// The next frame of an animation; returns how long it shows.
    pub fn step(&mut self) -> Option<u32> {
        let n = self.slot()?.frames.len();
        if n == 0 {
            return None;
        }
        self.frame = (self.frame + 1) % n;
        self.frame_ms()
    }

    pub fn frame_ms(&self) -> Option<u32> {
        Some(self.slot()?.frames.get(self.frame)?.1)
    }

    // --- zoom -------------------------------------------------------------------------------

    fn fit(&self, size: (f32, f32)) -> Option<View> {
        Some(View::fit(self.pic()?, self.layout(size).stage, self.dpr))
    }

    /// One picture pixel per device pixel.
    fn natural_scale(&self) -> f32 {
        1.0 / self.dpr
    }

    /// Before painting: the picture follows the window. Returns whether the window has become
    /// so much larger that pictures may have to be decoded again ([`Model::jobs`]).
    pub fn settle(&mut self, size: (f32, f32)) -> bool {
        let quarters = self.quarters(size);
        let grown = quarters > std::mem::replace(&mut self.quarters, quarters);
        self.follow(size);
        grown
    }

    fn follow(&mut self, size: (f32, f32)) {
        let (Some(pic), Some(fit)) = (self.pic(), self.fit(size)) else {
            return;
        };
        let to = self.motion.target();
        let want = if self.fitted {
            fit
        } else {
            to.clamped(pic, self.layout(size).stage)
        };
        if want != to {
            self.motion.jump(want);
        }
    }

    pub fn zoom_to(&mut self, scale: f32, at: Option<(f32, f32)>, size: (f32, f32)) {
        let (Some(pic), Some(fit)) = (self.pic(), self.fit(size)) else {
            return;
        };
        let stage = self.layout(size).stage;
        let max = (self.natural_scale() * 16.0).max(fit.scale);
        let scale = scale.clamp(fit.scale, max);
        let at = at.unwrap_or((stage.x + stage.w / 2.0, stage.y + stage.h / 2.0));
        self.fitted = scale <= fit.scale * 1.001;
        let to = if self.fitted {
            fit
        } else {
            self.motion
                .now()
                .zoomed(scale, at, stage)
                .clamped(pic, stage)
        };
        self.motion.glide(to, self.smooth);
    }

    pub fn zoom_by(&mut self, factor: f32, at: Option<(f32, f32)>, size: (f32, f32)) {
        let (from, natural) = (self.motion.target().scale, self.natural_scale());
        let mut to = from * factor;
        // Stop at 100 % on the way past it.
        if (from < natural * 0.999 && to > natural) || (from > natural * 1.001 && to < natural) {
            to = natural;
        }
        self.zoom_to(to, at, size);
    }

    pub fn zoom_fit(&mut self, size: (f32, f32)) {
        self.zoom_to(0.0, None, size);
    }

    pub fn zoom_actual(&mut self, at: Option<(f32, f32)>, size: (f32, f32)) {
        self.zoom_to(self.natural_scale(), at, size);
    }

    /// Between the whole picture and 100 % (or twice that, for small pictures).
    pub fn zoom_toggle(&mut self, at: (f32, f32), size: (f32, f32)) {
        let Some(fit) = self.fit(size) else { return };
        if !self.fitted {
            self.zoom_fit(size);
        } else if fit.scale < self.natural_scale() * 0.98 {
            self.zoom_actual(Some(at), size);
        } else {
            self.zoom_to(self.natural_scale() * 2.0, Some(at), size);
        }
    }

    pub fn pan(&mut self, dx: f32, dy: f32, size: (f32, f32)) {
        let Some(pic) = self.pic() else { return };
        let v = self.motion.now();
        let moved = View {
            x: v.x + dx,
            y: v.y + dy,
            ..v
        };
        self.motion
            .jump(moved.clamped(pic, self.layout(size).stage));
    }

    /// Whether a point is on the picture itself.
    pub fn on_picture(&self, x: f32, y: f32, size: (f32, f32)) -> bool {
        let stage = self.layout(size).stage;
        let r = self.pic().map(|p| self.motion.target().rect(p, stage));
        r.is_some_and(|r| r.contains(x, y))
    }

    /// The picture is larger than the stage, so dragging moves it.
    pub fn pannable(&self, size: (f32, f32)) -> bool {
        let Some(pic) = self.pic() else { return false };
        let stage = self.layout(size).stage;
        let r = self.motion.target().rect(pic, stage);
        r.w > stage.w + 0.5 || r.h > stage.h + 0.5
    }

    /// Something is still moving: keep drawing frames.
    pub fn animating(&mut self) -> bool {
        let over = |t: Option<Instant>, ms: f32| {
            t.is_some_and(|t| t.elapsed().as_secs_f32() * 1000.0 >= ms)
        };
        if over(self.arrived, FADE_MS) {
            self.arrived = None;
            self.leaving = None;
        }
        if over(self.strip.start, STRIP_MS) {
            self.strip.start = None;
        }
        self.motion.moving() || self.arrived.is_some() || self.strip.start.is_some()
    }

    // --- layout -----------------------------------------------------------------------------

    pub fn layout(&self, size: (f32, f32)) -> Layout {
        let (w, h) = size;
        let bar = Rect::new(0.0, 0.0, w, BAR_H);
        if self.editing {
            let side = crate::editor::PANEL_W + 3.0 * M;
            let (w, h) = ((w - side).max(1.0), (h - BAR_H - M).max(1.0));
            return Layout {
                stage: Rect::new(M, BAR_H, w, h),
                bar,
                strip: None,
                info: None,
            };
        }
        let strip = (self.pics.len() > 1 && h > 320.0)
            .then(|| Rect::new(M, h - STRIP_H, w - 2.0 * M, STRIP_H));
        let bottom = strip.map_or(h - M, |s| s.y);
        let info = (self.info && w > 700.0)
            .then(|| Rect::new(w - INFO_W - M, BAR_H, INFO_W, bottom - BAR_H));
        if self.fullscreen {
            return Layout {
                stage: Rect::new(0.0, 0.0, w, h),
                bar,
                strip: strip.filter(|_| self.chrome),
                info,
            };
        }
        let right = info.map_or(w - M, |r| r.x - M);
        Layout {
            stage: Rect::new(M, BAR_H, (right - M).max(1.0), (bottom - BAR_H).max(1.0)),
            bar,
            strip,
            info,
        }
    }

    fn caption_rects(&self, size: (f32, f32)) -> Vec<(Rect, Hit)> {
        if self.fullscreen {
            return Vec::new();
        }
        let r = |i: f32| Rect::new(size.0 - (3.0 - i) * CAP_W, 0.0, CAP_W, CAP_H);
        vec![
            (r(0.0), Hit::Minimize),
            (r(1.0), Hit::Maximize),
            (r(2.0), Hit::CloseWindow),
        ]
    }

    /// The buttons of the top bar, right-aligned before the caption buttons.
    fn tools(&self, size: (f32, f32)) -> Vec<(Rect, Hit)> {
        // Each button and the gap before it.
        const ORDER: [(Hit, f32); 9] = [
            (Hit::ZoomOut, 0.0),
            (Hit::ZoomReset, 0.0),
            (Hit::ZoomIn, 0.0),
            (Hit::Edit, 12.0),
            (Hit::Rotate, 0.0),
            (Hit::Delete, 0.0),
            (Hit::Info, 12.0),
            (Hit::Full, 0.0),
            (Hit::Menu, 0.0),
        ];
        if self.editing {
            return Vec::new();
        }
        let width = |h: Hit| if h == Hit::ZoomReset { ZOOM_W } else { BTN };
        let total: f32 = ORDER.iter().map(|(h, gap)| width(*h) + gap + 2.0).sum();
        let after = if self.fullscreen {
            M
        } else {
            3.0 * CAP_W + 14.0
        };
        let mut x = size.0 - after - total;
        ORDER
            .iter()
            .map(|&(h, gap)| {
                x += gap;
                let r = Rect::new(x, (BAR_H - BTN) / 2.0, width(h), BTN);
                x += r.w + 2.0;
                (r, h)
            })
            .collect()
    }

    fn arrows(&self, size: (f32, f32)) -> Vec<(Rect, Hit)> {
        if self.editing {
            return Vec::new();
        }
        let s = self.layout(size).stage;
        let y = s.y + (s.h - ARROW) / 2.0;
        let at = |x: f32| Rect::new(x, y, ARROW, ARROW);
        let mut v = Vec::new();
        if self.index > 0 {
            v.push((at(s.x + 14.0), Hit::Prev));
        }
        if self.index + 1 < self.pics.len() {
            v.push((at(s.right() - 14.0 - ARROW), Hit::Next));
        }
        v
    }

    fn thumb_rects(&self, strip: Rect) -> impl Iterator<Item = (usize, Rect)> + '_ {
        let pos = self.strip.now();
        let mid = strip.x + strip.w / 2.0;
        let reach = (strip.w / 2.0 / PITCH).ceil() as usize + 1;
        let around = pos.round().max(0.0) as usize;
        let last = (around + reach + 1).min(self.pics.len());
        (around.saturating_sub(reach)..last).map(move |i| {
            let x = mid + (i as f32 - pos) * PITCH - THUMB / 2.0;
            (i, Rect::new(x, strip.y + 12.0, THUMB, THUMB))
        })
    }

    pub fn hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        let l = self.layout(size);
        let find = |v: Vec<(Rect, Hit)>| v.into_iter().find(|(r, _)| r.contains(x, y));
        if l.info.is_some_and(|r| r.contains(x, y)) {
            return None;
        }
        if !self.fullscreen || self.chrome {
            if let Some((_, h)) = find(self.caption_rects(size)).or_else(|| find(self.tools(size)))
            {
                return Some(h);
            }
            if l.bar.contains(x, y) {
                return None;
            }
            if let Some(s) = l.strip.filter(|s| s.contains(x, y)) {
                return self
                    .thumb_rects(s)
                    .find(|(_, r)| r.contains(x, y))
                    .map(|(i, _)| Hit::Thumb(i));
            }
            if let Some((_, h)) = find(self.arrows(size)) {
                return Some(h);
            }
        }
        if self.play_rect(&l).is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Play);
        }
        l.stage.contains(x, y).then_some(Hit::Stage)
    }

    /// The play button over a film, when there is a picture of it.
    fn play_rect(&self, l: &Layout) -> Option<Rect> {
        if self.editing || !self.film() || self.slot().is_none() {
            return None;
        }
        let (cx, cy) = (l.stage.x + l.stage.w / 2.0, l.stage.y + l.stage.h / 2.0);
        Some(Rect::new(cx - PLAY / 2.0, cy - PLAY / 2.0, PLAY, PLAY))
    }

    // --- drawing ----------------------------------------------------------------------------

    pub fn draw(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let l = self.layout(size);
        if self.fullscreen {
            c.clear(Color::rgba(0, 0, 0, 1.0));
        } else {
            c.clear(if self.opaque {
                wt::BASE_OPAQUE
            } else {
                wt::base()
            });
            crow_ui::glass::sheen(c);
            c.fill_round_rect(l.stage, 10.0, Color::rgba(0, 0, 0, 0.28));
        }
        if !self.editing {
            self.draw_picture(c, &l);
        }
        if !self.fullscreen || self.chrome {
            if self.fullscreen {
                // The bars stay readable over a bright picture.
                let (dark, none) = (Color::rgba(0, 0, 0, 0.62), Color::rgba(0, 0, 0, 0.0));
                let top = Rect::new(0.0, 0.0, size.0, BAR_H + 34.0);
                c.fill_round_rect_vgradient(top, 0.0, dark, none);
                if let Some(s) = l.strip {
                    let foot = Rect::new(0.0, s.y - 34.0, size.0, s.h + 34.0);
                    c.fill_round_rect_vgradient(foot, 0.0, none, dark);
                }
            }
            self.draw_arrows(c, size);
            self.draw_bar(c, size);
            if let Some(s) = l.strip {
                self.draw_strip(c, s);
            }
        }
        if let Some(r) = l.info {
            self.draw_info(c, r);
        }
        if !self.editing {
            self.draw_note(c, &l);
        }
    }

    fn draw_picture(&self, c: &mut Canvas<'_>, l: &Layout) {
        let t = self.arrived.map_or(1.0, |t| {
            (t.elapsed().as_secs_f32() * 1000.0 / FADE_MS).min(1.0)
        });
        let slot = self.slot();
        c.clip(l.stage, |c| {
            if let Some((img, r)) = &self.leaving {
                let gone = if slot.is_some() { t * t } else { 0.0 };
                c.photo(img, *r, 1.0 - gone, false);
            }
            if let Some(s) = slot {
                let v = self.motion.now();
                let shown = v.scale * self.dpr; // device pixels per picture pixel
                let closer = shown * s.full.0 as f32 > s.px.0 as f32 * 1.02;
                let image = match (s.frames.get(self.frame), &s.sharp) {
                    (Some(f), _) => &f.0,
                    (_, Some(sharp)) if closer => sharp,
                    _ => &s.image,
                };
                let r = v.rect(s.full, l.stage);
                c.photo(image, r, 1.0 - (1.0 - t).powi(2), shown >= 5.0);
            }
        });
        if let Some(r) = self.play_rect(l) {
            let hover = self.hover == Some(Hit::Play);
            let a = if hover { 0.78 } else { 0.55 };
            c.fill_round_rect(r, PLAY / 2.0, Color::rgba(0, 0, 0, a));
            c.stroke_round_rect(
                r.inset(1.0, 1.0),
                PLAY / 2.0,
                Color::rgba(255, 255, 255, 0.7),
                2.0,
            );
            // The triangle looks centered a little to the right.
            c.text(
                &utf16("\u{E768}"),
                &self.glyph_big,
                r.offset(3.0, 0.0),
                TEXT,
            );
        }
        let failed = self.current().and_then(|p| Some((p, self.failed.get(p)?)));
        let name = failed.map(|(p, _)| name_of(p)).unwrap_or_default();
        let message = if failed.is_some_and(|(p, _)| is_film(p)) {
            (
                "\u{E714}",
                name.as_str(),
                "Windows has no picture of this film. Enter or a double-click plays it.",
            )
        } else if let Some((_, e)) = failed {
            ("\u{E7BA}", "This picture can't be opened", e.as_str())
        } else if self.pics.is_empty() {
            (
                "\u{E8B9}",
                "No pictures here",
                "Open a picture in Files to see it here.",
            )
        } else {
            return;
        };
        let y = l.stage.y + l.stage.h / 2.0 - 74.0;
        let at = |dy: f32, h: f32| Rect::new(l.stage.x + 20.0, y + dy, l.stage.w - 40.0, h);
        c.text(&utf16(message.0), &self.glyph_big, at(0.0, 60.0), FAINT);
        c.text(&utf16(message.1), &self.big, at(70.0, 30.0), TEXT);
        c.text(&utf16(message.2), &self.center, at(102.0, 24.0), MUTED);
    }

    fn draw_bar(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let tools = self.tools(size);
        let caption = self.caption_rects(size);
        let left = tools.first().or(caption.first());
        let left = left.map_or(size.0, |(r, _)| r.x);
        if let Some(p) = self.current() {
            let name = utf16(&name_of(p));
            let mut count = String::new();
            if self.pics.len() > 1 {
                count = format!("{} of {}", self.index + 1, self.pics.len());
            }
            if let Some(t) = self.page_text() {
                let gap = if count.is_empty() { "" } else { "  \u{00B7}  " };
                count = format!("{count}{gap}{t}");
            }
            let many = !count.is_empty();
            let count = utf16(&count);
            let count_w = self.renderer.measure(&count, &self.ui);
            let room = left - 30.0 - if many { count_w + 12.0 } else { 0.0 };
            let w = self.renderer.measure(&name, &self.ui_bold);
            let w = w.min(room).max(0.0);
            // In a narrow window the buttons have all the room.
            if room >= 40.0 {
                let at = Rect::new(16.0, 0.0, w + 1.0, BAR_H);
                c.text(&name, &self.ui_bold, at, TEXT);
            }
            if many && room > 60.0 {
                let at = Rect::new(16.0 + w + 12.0, 0.0, count_w + 2.0, BAR_H);
                c.text(&count, &self.ui, at, MUTED);
            }
        }
        for (r, h) in tools {
            let hover = self.hover == Some(h);
            let on = match h {
                Hit::Info => self.info,
                Hit::Full => self.fullscreen,
                _ => false,
            };
            if on {
                c.fill_round_rect(r, 8.0, wt::SELECTED);
            } else if hover {
                c.fill_round_rect(r, 8.0, wt::CARD_HOVER);
            }
            let color = match h {
                Hit::Delete if hover => RED,
                _ if self.pics.is_empty() && h != Hit::Full => FAINT,
                _ => TEXT,
            };
            if h == Hit::ZoomReset {
                let pct = self.motion.target().scale * self.dpr * 100.0;
                let text = match self.pic() {
                    Some(_) => format!("{}%", pct.round().max(1.0)),
                    None => "\u{2013}".into(),
                };
                c.text(&utf16(&text), &self.center, r, color);
                continue;
            }
            let glyph = match h {
                Hit::ZoomOut => "\u{E71F}",
                Hit::ZoomIn => "\u{E8A3}",
                Hit::Edit => "\u{E70F}",
                Hit::Rotate => "\u{E7AD}",
                Hit::Delete => "\u{E74D}",
                Hit::Info => "\u{E946}",
                Hit::Full if self.fullscreen => "\u{E73F}",
                Hit::Full => "\u{E740}",
                _ => "\u{E712}",
            };
            c.text(&utf16(glyph), &self.glyph, r, color);
        }
        for (r, h) in self.caption_rects(size) {
            let hover = self.hover == Some(h);
            if hover {
                let close = h == Hit::CloseWindow;
                let fill = if close {
                    Color::rgba(196, 43, 28, 1.0)
                } else {
                    Color::rgba(255, 255, 255, 0.08)
                };
                c.fill_rect(r, fill);
            }
            let glyph = match h {
                Hit::Minimize => "\u{E921}",
                Hit::Maximize if self.maximized => "\u{E923}",
                Hit::Maximize => "\u{E922}",
                _ => "\u{E8BB}",
            };
            let color = if hover || self.focused { TEXT } else { FAINT };
            c.text(&utf16(glyph), &self.glyph_small, r, color);
        }
    }

    fn draw_arrows(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        // Only while the mouse is over the picture.
        if !matches!(self.hover, Some(Hit::Stage | Hit::Prev | Hit::Next)) {
            return;
        }
        for (r, h) in self.arrows(size) {
            let a = if self.hover == Some(h) { 0.9 } else { 0.55 };
            let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            let fill = Color::rgba(28, 28, 32, a);
            c.fill_ellipse(cx, cy, r.w / 2.0, r.h / 2.0, fill);
            let prev = h == Hit::Prev;
            let glyph = if prev { "\u{E76B}" } else { "\u{E76C}" };
            c.text(&utf16(glyph), &self.glyph, r, TEXT);
        }
    }

    fn draw_strip(&self, c: &mut Canvas<'_>, s: Rect) {
        c.clip(s, |c| {
            for (i, r) in self.thumb_rects(s) {
                let open = i == self.index;
                let hover = self.hover == Some(Hit::Thumb(i));
                let r = if open || hover {
                    r.inset(-2.0, -2.0)
                } else {
                    r
                };
                match self.thumbs.get(&self.pics[i]) {
                    Some(Some(img)) => c.fill_round_rect_image_cover(img, r, 8.0),
                    _ => c.fill_round_rect(r, 8.0, wt::CARD),
                }
                if open {
                    c.stroke_round_rect(r.inset(-2.0, -2.0), 10.0, ACCENT, 2.0);
                } else if !hover {
                    c.fill_round_rect(r, 8.0, Color::rgba(0, 0, 0, 0.35));
                }
                if is_film(&self.pics[i]) {
                    let b = Rect::new(r.x + 4.0, r.bottom() - 22.0, 18.0, 18.0);
                    c.fill_round_rect(b, 9.0, Color::rgba(0, 0, 0, 0.6));
                    c.text(
                        &utf16("\u{E768}"),
                        &self.glyph_small,
                        b.offset(1.0, 0.0),
                        TEXT,
                    );
                }
            }
        });
    }

    fn draw_info(&self, c: &mut Canvas<'_>, r: Rect) {
        let fill = if self.fullscreen {
            Color::rgba(24, 24, 28, 0.86)
        } else {
            wt::CARD
        };
        c.fill_round_rect(r, 10.0, fill);
        c.stroke_round_rect(r.inset(0.5, 0.5), 10.0, wt::BORDER, 1.0);
        let Some(p) = self.current() else { return };
        let mut rows: Vec<(&str, String)> = vec![("Name", name_of(p))];
        // Of a film, that is the size of its picture.
        if let Some((pw, ph)) = self.pic().filter(|_| !self.film()) {
            let mp = f64::from(pw) * f64::from(ph) / 1e6;
            let mut text = format!("{pw} \u{D7} {ph}");
            if mp >= 1.0 {
                text.push_str(&format!("  ({mp:.1} MP)"));
            }
            rows.push(("Dimensions", text));
        }
        rows.extend(self.details.iter().map(|(l, v)| (*l, v.clone())));
        if let Some(d) = p.parent() {
            rows.push(("Folder", d.to_string_lossy().into_owned()));
        }
        c.clip(r, |c| {
            let (x, w) = (r.x + 18.0, r.w - 36.0);
            let mut y = r.y + 16.0;
            for (label, value) in rows {
                let at = Rect::new(x, y, w, 18.0);
                c.text(&utf16(label), &self.small, at, MUTED);
                let at = Rect::new(x, y + 18.0, w, 20.0);
                c.text(&utf16(&value), &self.ui, at, TEXT);
                y += 48.0;
            }
        });
    }

    pub fn draw_note(&self, c: &mut Canvas<'_>, l: &Layout) {
        let Some((text, bad)) = &self.note else {
            return;
        };
        let t = utf16(text);
        let w = (self.renderer.measure(&t, &self.center) + 36.0).min(l.stage.w - 20.0);
        let bottom = match (self.fullscreen, l.strip) {
            (true, Some(s)) => s.y,
            _ => l.stage.bottom(),
        };
        let x = l.stage.x + (l.stage.w - w) / 2.0;
        let r = Rect::new(x, bottom - 56.0, w, 36.0);
        c.fill_round_rect(r, 18.0, Color::rgba(28, 28, 32, 0.92));
        c.stroke_round_rect(r.inset(0.5, 0.5), 18.0, wt::BORDER, 1.0);
        c.text(&t, &self.center, r, if *bad { RED } else { TEXT });
    }
}

pub fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_changes() {
        let pics = |v: &[&str]| v.iter().map(PathBuf::from).collect::<Vec<_>>();
        let _com = crow_win32::com::init_sta();
        let mut m = Model::new().unwrap();
        m.folder = Some("d".into());
        m.pics = pics(&["d/a.png", "d/c.png"]);
        m.index = 1;
        assert!(!m.listed(pics(&["d/a.png", "d/c.png"])));
        assert!(m.listed(pics(&["d/a.png", "d/b.png", "d/C.png", "d/e.png"])));
        assert_eq!((m.index, m.pics.len()), (2, 4));
        assert_eq!(m.current(), Some(&PathBuf::from("d/c.png")));
        // The folder can't be read: what is known stays.
        assert!(!m.listed(Vec::new()));
        m.show_listing(listing(&pics(&["x.png", "y.png"]), false));
        assert!(!m.listed(pics(&["x.png"])));
    }

    /// A picture on a share that is gone is shown at once: nothing is asked of the share
    /// before the window is there (Windows would say nothing for 20 s).
    /// The folder of a picture on a share comes while the picture is edited: the filmstrip
    /// gets it after, not only the picture opened.
    #[test]
    fn what_comes_while_editing_is_shown_after() {
        let pics = |v: &[&str]| v.iter().map(PathBuf::from).collect::<Vec<_>>();
        let _com = crow_win32::com::init_sta();
        let mut m = Model::new().unwrap();
        m.show_listing(at_once(&pics(&["d/b.png"]), false));
        m.editing = true;
        let folder = Listing {
            folder: Some("d".into()),
            pics: pics(&["d/a.png", "d/b.png", "d/c.png"]),
            index: 1,
        };
        assert_eq!(m.read_listing(folder), None);
        assert_eq!(m.pics.len(), 1);
        assert_eq!(m.edited(), Some(true));
        assert_eq!((m.pics.len(), m.index, m.editing), (3, 1, false));
        assert_eq!(m.current(), Some(&PathBuf::from("d/b.png")));
        // Nothing came: nothing changes.
        m.editing = true;
        assert_eq!(m.edited(), None);
        assert_eq!(m.pics.len(), 3);
    }

    #[test]
    fn far_away_nothing_is_read_at_once() {
        let far = vec![
            PathBuf::from(r"\\192.0.2.1\x\a.png"),
            PathBuf::from(r"\\192.0.2.1\x\folder"),
        ];
        assert!(!near(&far[0]) && !near(Path::new("x.png")));
        let t = Instant::now();
        let l = at_once(&far, false);
        assert!(t.elapsed().as_millis() < 500);
        assert_eq!((l.folder, l.pics, l.index), (None, vec![far[0].clone()], 0));
        let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        assert!(near(Path::new(&windows)));
    }

    #[test]
    fn knows_pictures_by_their_names() {
        assert!(is_picture(Path::new("a/B.JPG")));
        assert!(is_picture(Path::new("x.heic")));
        assert!(!is_picture(Path::new("notes.txt")));
        assert!(!is_picture(Path::new("png")));
    }

    #[test]
    fn films_only_when_wanted() {
        let dir = std::env::temp_dir().join(format!("crow-films-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["b.jpg", "a.MP4", "c.png", "d.txt", "e.mov"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let names = |films| {
            let l = listing(&[dir.join("c.png")], films);
            (
                l.pics.iter().map(|p| name_of(p)).collect::<Vec<_>>(),
                l.index,
            )
        };
        assert_eq!(names(false), (vec!["b.jpg".into(), "c.png".into()], 1));
        let all = ["a.MP4", "b.jpg", "c.png", "e.mov"]
            .map(String::from)
            .to_vec();
        assert_eq!(names(true), (all, 2));
        assert!(is_film(Path::new("x/Clip.M4V")) && !is_film(Path::new("a.jpg")));
        let _com = crow_win32::com::init_sta();
        let mut m = Model::new().unwrap();
        m.show_listing(at_once(&[dir.join("e.mov")], true));
        assert!(m.film());
        let size = (1000.0, 700.0);
        // No picture of it: nothing to click on but the stage, which plays it twice clicked.
        assert_eq!(m.hit(size, 500.0, 380.0), Some(Hit::Stage));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
