//! The Recycle Bin: how much is in it; files dropped on it are deleted, and it can be opened
//! and emptied. It asks before emptying, on itself. Told by the bin's own folders when
//! something comes or goes.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use crow_render::{Canvas, Color, Image, Pixels, Rect};
use crow_ui::menu::Entry;
use crow_win32::dragdrop::{self, DropState, Registration, Zone};
use crow_win32::files::{self, FileOp, Watch};
use crow_win32::{PxRect, recycle};

use crate::gadget::{
    Cx, FIRST_ID, Gadget, Grab, Kit, Look, TOLD, Type, bytes_text, card, open_folder, white, work,
};
use crate::store::Opts;

const W: f32 = 112.0;
const H: f32 = 116.0;
/// The Recycle Bin in the shell's own words: its icon, and its place in Files.
const PARSING: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";
const FOLDER: &str = "shell:RecycleBinFolder";

const READ: u32 = TOLD;
const CHANGED: u32 = TOLD + 1;
const DROP: u32 = TOLD + 2;
const DONE: u32 = TOLD + 3;

const T_READ: usize = 1;

const YES: u32 = 1;
const NO: u32 = 2;

const M_OPEN: usize = FIRST_ID;
const M_EMPTY: usize = FIRST_ID + 1;

struct Found {
    totals: Option<(u64, u64)>,
    icon: Option<Pixels>,
    /// Folders to watch.
    folders: Vec<PathBuf>,
}

#[derive(Default)]
pub struct Bin {
    /// Items and bytes; `None` when Windows does not say.
    totals: Option<(u64, u64)>,
    icon: Option<Image>,
    asking: bool,
    /// Files are held over it.
    target: bool,
    reading: Option<Receiver<Found>>,
    again: bool,
    working: Option<Receiver<()>>,
    watches: Vec<Watch>,
    drops: Rc<RefCell<DropState>>,
    registered: Option<Registration>,
}

/// The bin's folders on each drive (each user's own in one of its own).
fn folders() -> Vec<PathBuf> {
    files::drives()
        .iter()
        .filter(|d| d.total.is_some())
        .filter_map(|d| std::fs::read_dir(format!("{}$Recycle.Bin", d.root)).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| std::fs::read_dir(p).is_ok())
        .filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
            name.is_some_and(|n| n.starts_with("S-1-5-21-"))
        })
        .collect()
}

impl Bin {
    pub fn new() -> Self {
        Self::default()
    }

    fn read(&mut self, cx: &Cx<'_>) {
        if self.reading.is_some() {
            self.again = true;
            return;
        }
        let px = (56.0 * cx.scale).round() as u32;
        let watch = self.watches.is_empty();
        self.reading = Some(work(cx.win, READ, move || Found {
            totals: recycle::totals(),
            icon: files::thumbnail(PARSING, px).map(|b| Pixels {
                width: b.width,
                height: b.height,
                data: b.data,
            }),
            folders: if watch { folders() } else { Vec::new() },
        }));
    }

    fn caption(&self) -> String {
        match self.totals {
            None => String::new(),
            Some((0, _)) => "Empty".into(),
            Some((1, n)) => format!("1 item, {}", bytes_text(n)),
            Some((i, n)) => format!("{i} items, {}", bytes_text(n)),
        }
    }

    fn is_empty(&self) -> bool {
        self.totals.is_some_and(|(n, _)| n == 0)
    }

    /// Does something slow to the bin; it is read again afterwards.
    fn work(&mut self, cx: &Cx<'_>, f: impl FnOnce() -> crow_win32::Result<()> + Send + 'static) {
        self.working = Some(work(cx.win, DONE, move || {
            if let Err(e) = f() {
                eprintln!("recycle bin: {e}");
            }
        }));
    }

    fn answers() -> [(u32, &'static str, Rect); 2] {
        let y = H - 30.0;
        [
            (YES, "Empty", Rect::new(8.0, y, 50.0, 22.0)),
            (NO, "Keep", Rect::new(62.0, y, 42.0, 22.0)),
        ]
    }

    fn set_zone(&self, cx: &Cx<'_>) {
        let m = (cx.win.client_size_px().0 as i32 - cx.body.width()) / 2;
        self.drops.borrow_mut().zones = vec![Zone {
            rect: PxRect {
                left: m,
                top: m,
                right: m + cx.body.width(),
                bottom: m + cx.body.height(),
            },
            folder: PARSING.into(),
        }];
    }
}

impl Gadget for Bin {
    fn size(&self) -> (f32, f32) {
        (W, H)
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let whole = Rect::new(0.0, 0.0, W, H);
        card(c, whole, 14.0);
        if self.target {
            c.fill_round_rect(whole, 14.0, Color::rgba(10, 132, 255, 0.35));
        }
        let icon = Rect::new((W - 56.0) / 2.0, 10.0, 56.0, 56.0);
        match &self.icon {
            Some(i) => c.photo(i, icon, 1.0, false),
            None => kit.text(c, "\u{E74D}", Type::glyph(38.0), icon, white(0.85)),
        }
        if self.asking {
            let t = Type::text(11.0).center();
            kit.text(
                c,
                "Empty it?",
                t,
                Rect::new(4.0, 67.0, W - 8.0, 16.0),
                white(0.9),
            );
            for (id, label, r) in Self::answers() {
                let hot = look.hot == Some(id);
                let back = match id {
                    YES => Color::rgba(200, 44, 34, if hot { 1.0 } else { 0.85 }),
                    _ => white(if hot { 0.24 } else { 0.14 }),
                };
                c.fill_round_rect(r, 6.0, back);
                kit.text(
                    c,
                    label,
                    Type::text(10.5).semibold().center(),
                    r,
                    white(1.0),
                );
            }
            return;
        }
        let t = Type::text(12.0).semibold().center();
        kit.text(
            c,
            "Recycle Bin",
            t,
            Rect::new(4.0, 70.0, W - 8.0, 18.0),
            white(0.95),
        );
        let t = Type::text(10.5).center();
        let at = Rect::new(4.0, 88.0, W - 8.0, 16.0);
        kit.text(c, &self.caption(), t, at, white(0.64));
    }

    fn hit(&self, x: f32, y: f32) -> Option<u32> {
        Self::answers()
            .into_iter()
            .find(|(_, _, r)| self.asking && r.contains(x, y))
            .map(|(id, _, _)| id)
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.set_zone(cx);
        self.registered = dragdrop::register(cx.win, DROP, self.drops.clone())
            .inspect_err(|e| eprintln!("the bin takes no drops: {e}"))
            .ok();
        self.read(cx);
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        self.read(cx);
    }

    fn grab(&mut self, cx: &mut Cx<'_>, hit: Option<u32>, _x: f32, _y: f32) -> Grab {
        // Its size may have changed since the last time.
        self.set_zone(cx);
        if hit.is_some() {
            Grab::Click
        } else {
            Grab::Move
        }
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        cx.win.kill_timer(T_READ);
        self.read(cx);
    }

    fn told(&mut self, cx: &mut Cx<'_>, msg: u32) {
        match msg {
            READ => {
                let Some(f) = self.reading.as_ref().and_then(|r| r.try_recv().ok()) else {
                    return;
                };
                self.reading = None;
                self.totals = f.totals;
                self.icon = f
                    .icon
                    .and_then(|p| cx.kit.r.image_from_pixels(&p, 96.0).ok());
                for d in f.folders {
                    match Watch::start(&d, cx.win, CHANGED) {
                        Ok(w) => self.watches.push(w),
                        Err(e) => eprintln!("{} not watched: {e}", d.display()),
                    }
                }
                cx.redraw = true;
                if std::mem::take(&mut self.again) {
                    self.read(cx);
                }
            }
            // Many at once, when many files are deleted.
            CHANGED => cx.win.set_timer(T_READ, 500),
            DROP => {
                let (over, dropped) = {
                    let mut s = self.drops.borrow_mut();
                    (s.hover.is_some(), std::mem::take(&mut s.dropped))
                };
                if over != self.target {
                    self.target = over;
                    cx.redraw = true;
                }
                let paths: Vec<PathBuf> = dropped.into_iter().flat_map(|d| d.paths).collect();
                if !paths.is_empty() {
                    self.work(cx, move || {
                        files::perform(None, FileOp::Recycle, &paths, None).map(|_| ())
                    });
                }
            }
            DONE => {
                self.working = None;
                self.read(cx);
            }
            _ => {}
        }
    }

    fn click(&mut self, cx: &mut Cx<'_>, hit: Option<u32>) {
        let Some(hit) = hit else { return };
        self.asking = false;
        cx.redraw = true;
        if hit == YES {
            self.work(cx, || recycle::empty_confirmed(None));
        }
    }

    fn double_click(&mut self, cx: &mut Cx<'_>, hit: Option<u32>) {
        if hit.is_some() {
            self.click(cx, hit);
        } else {
            open_folder(FOLDER);
        }
    }

    fn settings(&self, _opts: &Opts) -> Vec<Entry> {
        let item = |id, glyph, label: &str, enabled| Entry::Rich {
            id,
            glyph,
            picture: None,
            label: label.into(),
            checked: false,
            enabled,
        };
        vec![
            item(M_OPEN, '\u{E838}', "Open", true),
            item(M_EMPTY, '\u{E74D}', "Empty Recycle Bin", !self.is_empty()),
        ]
    }

    fn pick(&mut self, cx: &mut Cx<'_>, id: usize) {
        if id == M_OPEN {
            open_folder(FOLDER);
        } else {
            self.asking = true;
            cx.redraw = true;
        }
    }

    fn show_sample(&mut self, kit: &Kit) {
        self.totals = Some((12, 34 << 20));
        self.icon = files::thumbnail(PARSING, 112).and_then(|b| {
            let p = Pixels {
                width: b.width,
                height: b.height,
                data: b.data,
            };
            kit.r.image_from_pixels(&p, 96.0).ok()
        });
    }
}
