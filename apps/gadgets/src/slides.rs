//! The slide show: the pictures of a folder, one fading into the next. Only the picture that
//! shows is in memory, at the size it shows; the next is decoded on a worker when its time
//! comes, and not at all while nobody can see it.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Instant;

use crow_render::{Canvas, Image, Pixels, Rect};
use crow_ui::menu::Entry;
use crow_win32::{clipboard, files};

use crate::gadget::{
    Cx, FIRST_ID, Gadget, Kit, Look, Seen, TOLD, Type, black, button, card, choice, submenu, work,
};
use crate::pictures::{self, Scene};
use crate::store::Opts;

const W: f32 = 240.0;
const H: f32 = 180.0;
const EDGE: f32 = 7.0;

const T_NEXT: usize = 1;
const T_FADE: usize = 2;
const FADE_MS: f32 = 600.0;
const COVERED_MS: u32 = 10_000;

const LOADED: u32 = TOLD;

const PREVIOUS: u32 = 1;
const PAUSE: u32 = 2;
const NEXT: u32 = 3;
const VIEW: u32 = 4;

const EVERY: [(u32, &str); 7] = [
    (5, "5 seconds"),
    (15, "15 seconds"),
    (30, "30 seconds"),
    (60, "1 minute"),
    (300, "5 minutes"),
    (900, "15 minutes"),
    (3600, "1 hour"),
];
const M_EVERY: usize = FIRST_ID;
const M_SHUFFLE: usize = FIRST_ID + 20;
const M_COPIED: usize = FIRST_ID + 21;
const M_FOLDER: usize = FIRST_ID + 30;

/// What the worker answers.
struct Loaded {
    /// The pictures there are, when it looked for them.
    all: Option<Vec<PathBuf>>,
    /// Which one it decoded, and how many could not be.
    at: usize,
    pixels: Option<Pixels>,
    /// The folders in Pictures, when it is far (see [`choices`]) and it looked for pictures.
    inside: Option<Vec<PathBuf>>,
}

pub struct Slides {
    folder: PathBuf,
    every: u32,
    shuffle: bool,
    playing: bool,
    all: Vec<PathBuf>,
    at: usize,
    now: Option<Image>,
    next: Option<Image>,
    fading: Option<Instant>,
    loading: Option<Receiver<Loaded>>,
    /// The folder was looked into.
    looked: bool,
    /// The folders in Pictures where it is far, as a worker found them.
    inside: Vec<PathBuf>,
    /// The folders the menu offered, in its order.
    offered: RefCell<Vec<PathBuf>>,
}

fn pictures_folder() -> PathBuf {
    files::known_folder(files::Known::Pictures)
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Whether a folder is away from the PC's own drives (a share, a stick), where Windows may not
/// answer for 20 s and more: it is looked into on a worker only.
fn is_far(p: &Path) -> bool {
    !files::is_on_fixed_drive(&p.to_string_lossy())
}

/// The folder of what was copied: itself, or the one it is in. Far away a picture is taken for
/// a file and anything else for a folder, unasked: Windows may not answer for 20 s and more.
fn copied_folder(p: PathBuf) -> Option<PathBuf> {
    let folder = match is_far(&p) {
        true => !pictures::is_picture(&p),
        false => p.is_dir(),
    };
    match folder {
        true => Some(p),
        false => p.parent().map(Path::to_path_buf),
    }
}

/// The first folders in a folder.
fn folders_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(d) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut inside: Vec<PathBuf> = d
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    inside.sort();
    inside.truncate(12);
    inside
}

/// The folders to choose from: Pictures and what is in it (where Pictures is far, what a worker
/// found in it: `far_inside`), and others of the user's.
fn choices(far_inside: &[PathBuf]) -> Vec<PathBuf> {
    let pictures = pictures_folder();
    let mut v = vec![pictures.clone()];
    match is_far(&pictures) {
        true => v.extend(far_inside.iter().cloned()),
        false => v.extend(folders_in(&pictures)),
    }
    for k in [files::Known::Desktop, files::Known::Downloads] {
        v.extend(files::known_folder(k).map(PathBuf::from));
    }
    if let Some(w) = std::env::var_os("WINDIR") {
        v.push(PathBuf::from(w).join("Web\\Wallpaper"));
    }
    v
}

fn name(p: &Path) -> String {
    p.file_name()
        .map_or_else(|| p.to_string_lossy(), |n| n.to_string_lossy())
        .into_owned()
}

/// Mixes a list, in an order that depends on `seed`.
pub fn mix<T>(v: &mut [T], seed: u64) {
    let mut x = seed | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

/// Something that differs from one time to the next.
pub fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x9E37_79B9, |d| d.as_nanos() as u64)
}

fn load(
    folder: &Path,
    known: Option<Vec<PathBuf>>,
    mut at: usize,
    back: bool,
    shuffle: bool,
    size: (u32, u32),
) -> Loaded {
    let found = known.is_none();
    let all = known.unwrap_or_else(|| {
        let mut v = pictures::find(folder);
        if shuffle {
            mix(&mut v, seed());
        } else {
            v.sort_by(|a, b| files::natural(&a.to_string_lossy(), &b.to_string_lossy()));
        }
        v
    });
    let mut pixels = None;
    // Some may be damaged: the next one that is not.
    for _ in 0..all.len().min(20) {
        at %= all.len();
        pixels = pictures::cover(&all[at], size);
        if pixels.is_some() {
            break;
        }
        at = if back { at + all.len() - 1 } else { at + 1 };
    }
    let inside = found
        .then(pictures_folder)
        .filter(|p| is_far(p))
        .map(|p| folders_in(&p));
    Loaded {
        all: found.then_some(all),
        at,
        pixels,
        inside,
    }
}

impl Slides {
    pub fn new(opts: &Opts) -> Self {
        let mut s = Self {
            folder: PathBuf::new(),
            every: 15,
            shuffle: true,
            playing: true,
            all: Vec::new(),
            at: 0,
            now: None,
            next: None,
            fading: None,
            loading: None,
            looked: false,
            inside: Vec::new(),
            offered: RefCell::default(),
        };
        s.read(opts);
        s
    }

    fn read(&mut self, opts: &Opts) {
        self.folder = opts
            .get("folder")
            .map_or_else(pictures_folder, PathBuf::from);
        self.every = opts.number("every").map_or(15, |n| n as u32).max(1);
        self.shuffle = opts.is_on("shuffle", true);
    }

    fn picture_rect() -> Rect {
        Rect::new(EDGE, EDGE, W - 2.0 * EDGE, H - 2.0 * EDGE)
    }

    /// Has the picture `at` decoded.
    fn fetch(&mut self, cx: &Cx<'_>, at: usize, back: bool) {
        if self.loading.is_some() {
            return;
        }
        let r = Self::picture_rect();
        let size = (
            (r.w * cx.scale).round() as u32,
            (r.h * cx.scale).round() as u32,
        );
        let (folder, shuffle) = (self.folder.clone(), self.shuffle);
        let known = self.looked.then(|| self.all.clone());
        self.loading = Some(work(cx.win, LOADED, move || {
            load(&folder, known, at, back, shuffle, size)
        }));
    }

    fn step(&mut self, cx: &mut Cx<'_>, by: i32) {
        cx.win.kill_timer(T_NEXT);
        let n = self.all.len().max(1) as i32;
        let at = (self.at as i32 + by).rem_euclid(n) as usize;
        self.fetch(cx, at, by < 0);
    }

    /// Waits for the next picture's time.
    fn arm(&self, cx: &Cx<'_>) {
        if self.playing && self.all.len() > 1 {
            cx.win.set_timer(T_NEXT, self.every * 1000);
        } else {
            cx.win.kill_timer(T_NEXT);
        }
    }

    /// The time for the next picture came.
    fn advance(&mut self, cx: &mut Cx<'_>) {
        let seen = cx.seen();
        cx.set_paused(seen != Seen::Yes);
        match seen {
            Seen::Yes => self.step(cx, 1),
            Seen::Covered => cx.win.set_timer(T_NEXT, COVERED_MS),
            Seen::Off => cx.win.kill_timer(T_NEXT),
        }
    }

    fn restart(&mut self, cx: &mut Cx<'_>) {
        self.all.clear();
        self.looked = false;
        self.loading = None;
        self.fetch(cx, 0, false);
    }

    fn buttons() -> [(u32, Rect); 4] {
        let (w, gap) = (28.0, 6.0);
        let x = (W - 4.0 * w - 3.0 * gap) / 2.0;
        [PREVIOUS, PAUSE, NEXT, VIEW].map(|id| {
            let i = (id - 1) as f32;
            (id, Rect::new(x + i * (w + gap), H - EDGE - 38.0, w, w))
        })
    }

    fn view(&self) {
        let Some(p) = self.all.get(self.at) else {
            return;
        };
        let photos = std::env::current_exe()
            .ok()
            .and_then(|e| Some(e.parent()?.join("crowshell-photos.exe")))
            .filter(|e| e.is_file());
        let r = match photos {
            Some(e) => {
                crow_win32::shell::run(&e.to_string_lossy(), &format!("\"{}\"", p.display()))
            }
            None => crow_win32::shell::open(&p.to_string_lossy()),
        };
        if let Err(e) = r {
            eprintln!("{} not opened: {e}", p.display());
        }
    }
}

impl Gadget for Slides {
    fn size(&self) -> (f32, f32) {
        (W, H)
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        card(c, Rect::new(0.0, 0.0, W, H), 11.0);
        let r = Self::picture_rect();
        match &self.now {
            Some(i) => c.image(i, r, 1.0),
            None => {
                Scene::Hills.draw(c, r);
                if self.looked && self.all.is_empty() {
                    c.fill_rect(Rect::new(r.x, r.y + r.h - 52.0, r.w, 30.0), black(0.45));
                    let text = format!("No pictures in {}", name(&self.folder));
                    let t = Type::text(12.0).center();
                    let at = Rect::new(r.x + 8.0, r.y + r.h - 52.0, r.w - 16.0, 30.0);
                    kit.text(c, &text, t, at, crate::gadget::white(0.95));
                }
            }
        }
        if let (Some(i), Some(at)) = (&self.next, self.fading) {
            let t = (at.elapsed().as_secs_f32() * 1000.0 / FADE_MS).min(1.0);
            c.image(i, r, t);
        }
        c.stroke_round_rect(r.inset(0.5, 0.5), 0.0, black(0.35), 1.0);
        if look.over {
            let buttons = Self::buttons();
            let (a, b) = (buttons[0].1, buttons[3].1);
            let bar = Rect::new(a.x - 6.0, a.y - 3.0, b.right() - a.x + 12.0, a.h + 6.0);
            c.fill_round_rect(bar, 17.0, black(0.58));
            for (id, r) in buttons {
                let glyph = match id {
                    PREVIOUS => '\u{E892}',
                    PAUSE if self.playing => '\u{E769}',
                    PAUSE => '\u{E768}',
                    NEXT => '\u{E893}',
                    _ => '\u{E8A7}',
                };
                button(c, kit, r, glyph, 12.0, look.hot == Some(id));
            }
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<u32> {
        Self::buttons()
            .into_iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(id, _)| id)
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.fetch(cx, 0, false);
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        if cx.is_paused() {
            self.advance(cx);
        }
    }

    fn timer(&mut self, cx: &mut Cx<'_>, id: usize) {
        if id == T_NEXT {
            cx.win.kill_timer(T_NEXT);
            return self.advance(cx);
        }
        if self
            .fading
            .is_none_or(|t| t.elapsed().as_secs_f32() * 1000.0 >= FADE_MS)
        {
            cx.win.kill_timer(T_FADE);
            self.fading = None;
            if let Some(n) = self.next.take() {
                self.now = Some(n);
            }
            self.arm(cx);
        }
        cx.redraw = true;
    }

    fn told(&mut self, cx: &mut Cx<'_>, _msg: u32) {
        let Some(l) = self.loading.as_ref().and_then(|r| r.try_recv().ok()) else {
            return;
        };
        self.loading = None;
        if let Some(all) = l.all {
            self.all = all;
            self.looked = true;
        }
        if let Some(inside) = l.inside {
            self.inside = inside;
        }
        self.at = l.at;
        cx.redraw = true;
        // A picture of the folder before this one, perhaps.
        if let Some(n) = self.next.take() {
            self.now = Some(n);
        }
        let image = l
            .pixels
            .and_then(|p| cx.kit.r.image_from_pixels(&p, 96.0).ok());
        if image.is_none() && self.all.is_empty() {
            self.now = None;
        }
        self.next = image;
        if self.next.is_some() && self.now.is_some() && crow_win32::access::animations() {
            self.fading = Some(Instant::now());
            cx.win.set_timer(T_FADE, 33);
        } else {
            if let Some(n) = self.next.take() {
                self.now = Some(n);
            }
            self.arm(cx);
        }
    }

    fn click(&mut self, cx: &mut Cx<'_>, hit: Option<u32>) {
        match hit {
            Some(PREVIOUS) => self.step(cx, -1),
            Some(NEXT) => self.step(cx, 1),
            Some(PAUSE) => {
                self.playing = !self.playing;
                self.arm(cx);
                cx.redraw = true;
            }
            Some(VIEW) => self.view(),
            _ => {}
        }
    }

    fn double_click(&mut self, cx: &mut Cx<'_>, hit: Option<u32>) {
        if hit.is_some() {
            self.click(cx, hit);
        } else {
            self.view();
        }
    }

    fn settings(&self, _opts: &Opts) -> Vec<Entry> {
        let every = EVERY
            .iter()
            .enumerate()
            .map(|(i, (s, name))| choice(M_EVERY + i, name, *s == self.every))
            .collect();
        let offered = choices(&self.inside);
        let mut folders: Vec<Entry> = offered
            .iter()
            .enumerate()
            .map(|(i, p)| choice(M_FOLDER + i, &name(p), *p == self.folder))
            .collect();
        *self.offered.borrow_mut() = offered;
        folders.push(Entry::Separator);
        folders.push(choice(M_COPIED, "The folder you copied", false));
        vec![
            submenu('\u{E8B7}', "Folder", folders),
            submenu('\u{E916}', "Each picture for", every),
            choice(M_SHUFFLE, "Shuffle", self.shuffle),
        ]
    }

    fn pick(&mut self, cx: &mut Cx<'_>, id: usize) {
        match id {
            M_SHUFFLE => cx.opts.set_on("shuffle", !self.shuffle),
            M_COPIED => {
                let copied = clipboard::get_files(cx.win).and_then(|(v, _)| v.into_iter().next());
                let Some(folder) = copied.and_then(copied_folder) else {
                    return;
                };
                cx.opts.set("folder", folder.to_string_lossy());
            }
            id if id >= M_FOLDER => {
                let Some(p) = self.offered.borrow().get(id - M_FOLDER).cloned() else {
                    return;
                };
                cx.opts.set("folder", p.to_string_lossy());
            }
            id => {
                let Some((s, _)) = EVERY.get(id - M_EVERY) else {
                    return;
                };
                cx.opts.set("every", s.to_string());
                cx.save = true;
                self.every = *s;
                return self.arm(cx);
            }
        }
        cx.save = true;
        self.read(cx.opts);
        self.restart(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is copied on a share that is gone is not asked about (which would keep the gadget
    /// waiting 20 s); on this PC's drives it is.
    #[test]
    fn the_folder_of_what_was_copied() {
        let t = Instant::now();
        let far = |p: &str| copied_folder(PathBuf::from(p));
        assert_eq!(
            far(r"\\192.0.2.1\x\Holiday"),
            Some(r"\\192.0.2.1\x\Holiday".into())
        );
        assert_eq!(
            far(r"\\192.0.2.1\x\Holiday\a.JPG"),
            Some(r"\\192.0.2.1\x\Holiday".into())
        );
        assert!(t.elapsed().as_secs() < 2);
        let here = std::env::temp_dir();
        assert_eq!(copied_folder(here.clone()), Some(here.clone()));
        let file = here.join(format!("crow-slides-{}.png", std::process::id()));
        std::fs::write(&file, b"").unwrap();
        assert_eq!(copied_folder(file.clone()), Some(here.clone()));
        let _ = std::fs::remove_file(&file);
        assert!(is_far(Path::new(r"\\192.0.2.1\x")) && !is_far(&here));
    }

    #[test]
    fn mixes_without_losing_any() {
        let mut v: Vec<u32> = (0..50).collect();
        mix(&mut v, 12345);
        assert_ne!(v, (0..50).collect::<Vec<_>>());
        v.sort_unstable();
        assert_eq!(v, (0..50).collect::<Vec<_>>());
    }
}
