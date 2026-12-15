//! Settings > USB screens: small screens that plug in by USB and are no display of Windows'
//! (Thermalright's Trofeo Vision bar and its other screens), and the gadgets CrowShell draws on
//! them: which, in which order, how the picture is turned and how bright, with a picture of
//! what is sent. Each screen's name and size are what its answer said (the program that draws
//! keeps them in `usbscreen-state.ini`); every model but the 9.16" bar says it was never tried
//! on hardware, and those CrowShell does not speak to say why.
//!
//! The screen's picture at the top is an editor: gadgets are dragged where they go (snapping to
//! the screen's edges and middle and to each other), made larger or smaller by their corner,
//! taken off with Delete, and added from the gadgets below it, by a click or dragged onto the
//! screen; Undo goes back, "Arrange evenly" gives them to the automatic layout again. By
//! keyboard, Tab goes to each gadget, the arrows move the one chosen (`usbscreen_editor`).
//! Behind them: a color, a picture, a GIF or a film, chosen in Files.
//!
//! The screens are found by the configuration manager, never opened here: only
//! `crowshell-gadgets --usb-screen` speaks to them (`crow_win32::usbscreen`), which the
//! dock starts at sign-in when one is on, and which is told when something changes. What the
//! editor draws is drawn by that program too (`--snapshot-usb-screen-parts`: the background,
//! each gadget, every gadget to choose), with made-up numbers; the editor only puts it
//! together, so dragging costs nothing. `CROWSHELL_SNAPSHOT_USBSCREEN=demo` shows a screen
//! without one.

use std::cell::{Cell, RefCell};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;

use crow_config::usbscreen::{
    self, CHOICES, Fit, Kind, Layout, MOST_GADGETS, Place, RATES, RESENDS, SPEEDS, Screen, State,
    UsbScreens,
};
use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextStyle};
use crow_theme::window::CARD;
use crow_theme::{ACCENT, FAINT, FONT, TEXT};
use crow_win32::Win;
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::msg::{VK_CONTROL, VK_DELETE, VK_DOWN, VK_SHIFT, VK_UP, key_down};
use crow_win32::signal::Signal;
use crow_win32::usbscreen::{Panel, Wire};
use crow_win32::winusb::{self, Found};

use crate::page::{
    Armed, Group, ListPage, Note, Page, Row, Slider, Source, Stop, Tone, Worker, button, choice,
    spot,
};
use crate::usbscreen_boot;
use crate::usbscreen_editor::{self as editor, Guide, Undo};

/// A screen's switch: `ON + index` into [`Rows::screens`]; which one is set up: `CHOOSE + i`.
const ON: usize = 1;
const CHOOSE: usize = 20;
/// The most screens the page shows.
const MOST_SCREENS: usize = 19;
/// Automatic, then 0, 90, 180 and 270 degrees.
const TURN: usize = 40;
const SHORT: usize = 46;
const BRIGHT: usize = 47;
const QUALITY: usize = 50;
const RATE: usize = 60;
const RESEND: usize = 70;
const LAYOUT: usize = 80;
const UP: usize = 100;
const DOWN: usize = 120;
const REMOVE: usize = 140;
/// A gadget to add, of [`CHOICES`].
const PALETTE: usize = 200;
const TEST: usize = 300;
/// A gadget in the screen's picture.
const EDIT: usize = 400;
const UNDO: usize = 420;
const EVENLY: usize = 421;
const SMALLER: usize = 422;
const LARGER: usize = 423;
const TAKE_OFF: usize = 424;
const BACK_CHOOSE: usize = 430;
const BACK_NONE: usize = 431;
const COLORS: usize = 440;
const FIT: usize = 450;
const DIM: usize = 455;
const SPEED: usize = 460;
const LOOP: usize = 470;
const GPU: usize = 471;
const KEEP: usize = 480;
const BOOT: usize = 481;
const BOOT_AGAIN: usize = 482;

const QUALITIES: [u32; 4] = [70, 80, 90, 100];
const TURNS: [u32; 4] = [0, 90, 180, 270];
/// The colors offered for what is behind the gadgets (`0xRRGGBB`).
const BACK_COLORS: [u32; 8] = [
    0x000000, 0x16181D, 0x0B1F3A, 0x0E2A1E, 0x2E0F25, 0x3A2306, 0x2B2B2B, 0xF2F2F2,
];
/// The gadgets to add: their tiles, and the room around them.
const TILE: (f32, f32) = (116.0, 88.0);
const TILE_GAP: f32 = 8.0;
/// How close (in pixels of the picture) a dragged gadget snaps.
const SNAP_PX: f32 = 7.0;
/// The grip of a chosen gadget's corner.
const GRIP: f32 = 12.0;

/// Where a gadget is in a picture the program that draws made: its rectangle (with room of
/// `m` pixels around the gadget, drawn `k` times its size) and its own size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Entry {
    rect: (f32, f32, f32, f32),
    natural: (f32, f32),
    k: f32,
    m: f32,
}

/// Every gadget there is to choose, by key, and the PNG they are in.
type Palette = (Vec<(String, Entry)>, Vec<u8>);

/// What the program that draws made for the editor.
#[derive(Clone, Debug, Default)]
struct Drawn {
    /// Which of them it is.
    n: u64,
    /// The gadgets drawn, in the order they were then.
    keys: Vec<String>,
    gadgets: Vec<Entry>,
    note: Option<String>,
    back: Vec<u8>,
    sheet: Vec<u8>,
    /// Every gadget there is to choose, by key, once.
    palette: Option<Palette>,
}

/// `parts.txt` (pure): the note, the screen's gadgets and the ones to choose.
fn parse_parts(text: &str) -> (Option<String>, Vec<Entry>, Vec<(String, Entry)>) {
    let mut note = None;
    let (mut gadgets, mut palette) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let mut w = line.split_whitespace();
        let tag = w.next();
        if tag == Some("note") {
            note = line.split_once(' ').map(|(_, t)| t.trim().to_string());
            continue;
        }
        let key = (tag == Some("p"))
            .then(|| w.next().map(String::from))
            .flatten();
        let n: Vec<f32> = w.filter_map(|v| v.parse().ok()).collect();
        let ok = |v: &[f32]| v.iter().all(|x| x.is_finite() && *x >= 0.0);
        match (tag, key) {
            (Some("g"), _) if n.len() == 9 && ok(&n) => gadgets.push(Entry {
                rect: (n[1], n[2], n[3], n[4]),
                natural: (n[5].max(1.0), n[6].max(1.0)),
                k: n[7].max(0.01),
                m: n[8],
            }),
            (Some("p"), Some(key)) if n.len() == 6 && ok(&n) => {
                let natural = (n[4].max(1.0), n[5].max(1.0));
                // Drawn in the middle of its cell, as large as fits with 10 pixels around.
                let (cw, ch) = (n[2], n[3]);
                let k = ((cw - 20.0) / natural.0)
                    .min((ch - 20.0) / natural.1)
                    .max(0.01);
                // With what it draws beyond its size (letters' tops), within its cell.
                let m = 8.0f32
                    .min((cw - natural.0 * k) / 2.0)
                    .min((ch - natural.1 * k) / 2.0);
                let (w, h) = (natural.0 * k + 2.0 * m, natural.1 * k + 2.0 * m);
                palette.push((
                    key,
                    Entry {
                        rect: (n[0] + (cw - w) / 2.0, n[1] + (ch - h) / 2.0, w, h),
                        natural,
                        k,
                        m,
                    },
                ));
            }
            _ => {}
        }
    }
    (note, gadgets, palette)
}

/// What is being dragged in the editor.
#[derive(Clone, Copy, Debug)]
enum Dragging {
    /// A gadget, held at `grab` (parts of the screen from its corner).
    Move { i: usize, grab: (f32, f32) },
    /// A gadget's corner.
    Corner { i: usize },
    /// A gadget to add, of [`CHOICES`], now at `at` on the page.
    New {
        choice: usize,
        at: (f32, f32),
        from: (f32, f32),
    },
}

/// The editor's state.
#[derive(Default)]
struct Edit {
    /// The gadget chosen, and whether the arrow keys move it.
    selected: Option<usize>,
    keyed: bool,
    undo: Undo,
    drag: Option<Dragging>,
    /// It moved since it was pressed.
    moved: bool,
    guides: Vec<Guide>,
}

/// A screen on the page: connected or only set up.
#[derive(Clone, Debug)]
struct Shown {
    serial: String,
    found: Option<Found>,
}

pub struct Rows {
    find: Worker<Vec<Found>>,
    found: Option<Vec<Found>>,
    preview: Worker<Option<Drawn>>,
    /// What the editor draws with.
    drawn: Option<Drawn>,
    asked: u64,
    /// A background chosen in Files.
    pick: Worker<Option<PathBuf>>,
    /// The copy that is drawn from before anyone signs in, made or taken away.
    boot: Worker<Note>,
    edit: Edit,
    /// How wide the page was last drawn: the rooms are as high as that needs.
    width: Cell<f32>,
    all: UsbScreens,
    state: State,
    chosen: usize,
    armed: Armed,
    demo: bool,
    win: Option<Win>,
}

/// Whether nothing may be sent: a check, a snapshot, the demo.
fn checking() -> bool {
    std::env::var_os("CROWSHELL_TEST_MONITOR").is_some()
}

fn gadgets_exe() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let p = exe.parent()?.join("crowshell-gadgets.exe");
    p.is_file().then_some(p)
}

impl Rows {
    fn new(win: Option<Win>) -> Self {
        let demo = std::env::var("CROWSHELL_SNAPSHOT_USBSCREEN").is_ok_and(|v| v == "demo");
        let mut r = Self {
            find: Worker::new(win),
            found: None,
            preview: Worker::new(win),
            drawn: None,
            asked: 0,
            pick: Worker::new(win),
            boot: Worker::new(win),
            edit: Edit::default(),
            width: Cell::new(820.0),
            all: UsbScreens::default(),
            state: State::default(),
            chosen: 0,
            armed: Armed::patient(),
            demo,
            win,
        };
        r.refresh();
        r
    }

    /// The screens to show: those connected that are spoken to, then those only set up.
    fn screens(&self) -> Vec<Shown> {
        let found = self.found.iter().flatten();
        let mut v: Vec<Shown> = found
            .filter(|f| f.supported())
            .map(|f| Shown {
                serial: f.serial.clone(),
                found: Some(f.clone()),
            })
            .collect();
        for s in &self.all.screens {
            if !v.iter().any(|x| x.serial == s.serial) {
                v.push(Shown {
                    serial: s.serial.clone(),
                    found: None,
                });
            }
        }
        v.truncate(MOST_SCREENS);
        v
    }

    fn chosen(&self) -> Option<Shown> {
        let all = self.screens();
        all.get(self.chosen.min(all.len().saturating_sub(1)))
            .cloned()
    }

    fn cfg(&self) -> Option<Screen> {
        self.chosen().map(|s| self.all.get(&s.serial))
    }

    /// Has what the editor draws with drawn again: the background and each gadget (and,
    /// the first time, every gadget there is to choose), by the program that draws.
    fn draw_again(&mut self) {
        let Some(cfg) = self.cfg() else {
            self.drawn = None;
            return;
        };
        let Some(exe) = gadgets_exe() else {
            return;
        };
        self.asked += 1;
        let n = self.asked;
        let palette = self.drawn.as_ref().and_then(|d| d.palette.clone());
        let text = UsbScreens {
            screens: vec![cfg.clone()],
            before_sign_in: false,
        }
        .to_text();
        let keys = cfg.gadgets.clone();
        self.preview.instead(move |r| {
            let dir = std::env::temp_dir()
                .join(format!("CrowShell-usbscreen-{}-{n}", std::process::id()));
            let made = (|| -> Option<Drawn> {
                std::fs::create_dir_all(&dir).ok()?;
                let ini = dir.join("settings.ini");
                std::fs::write(&ini, text).ok()?;
                // No console window, whatever kind of program it is.
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let mut c = std::process::Command::new(exe);
                c.arg("--snapshot-usb-screen-parts")
                    .arg(&dir)
                    .arg(&ini)
                    .arg(&cfg.serial);
                if palette.is_none() {
                    c.arg("--palette");
                }
                let ran = c
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
                ran.ok().filter(|s| s.success())?;
                let read = |name: &str| std::fs::read(dir.join(name)).ok();
                let text = String::from_utf8(read("parts.txt")?).ok()?;
                let (note, gadgets, chosen) = parse_parts(&text);
                let palette = match palette {
                    Some(p) => Some(p),
                    None => read("palette.png").map(|png| (chosen, png)),
                };
                Some(Drawn {
                    n,
                    keys,
                    gadgets,
                    note,
                    back: read("back.jpg")?,
                    sheet: read("gadgets.png").unwrap_or_default(),
                    palette,
                })
            })();
            let _ = std::fs::remove_dir_all(&dir);
            r.send(made);
        });
    }

    /// The size the chosen screen is drawn at, upright.
    fn canvas_of(&self, cfg: &Screen) -> (f32, f32) {
        let (w, h, _) = usbscreen::canvas(cfg, self.state.get(&cfg.serial));
        (w as f32, h as f32)
    }

    /// The size of a gadget of [`CHOICES`] (what it was drawn at), else a square.
    fn natural(&self, key: &str) -> (f32, f32) {
        let palette = self.drawn.as_ref().and_then(|d| d.palette.as_ref());
        let found = palette.and_then(|(p, _)| p.iter().find(|(k, _)| k == key));
        found.map_or((100.0, 100.0), |(_, e)| e.natural)
    }

    /// Where the gadgets of `cfg` are, as parts of the screen.
    fn boxes(&self, cfg: &Screen) -> Vec<Place> {
        let sizes: Vec<(f32, f32)> = cfg.gadgets.iter().map(|k| self.natural(k)).collect();
        cfg.boxes(&sizes, self.canvas_of(cfg))
    }

    /// Changes the chosen screen's gadgets (Undo can go back), which are where the user puts
    /// them from now on; keeps it, and has them drawn again when there are others.
    fn change_gadgets(&mut self, f: impl FnOnce(&mut Screen, &Rows)) -> Note {
        let mut cfg = self.cfg()?;
        self.edit.undo.keep(&cfg);
        let before = cfg.gadgets.clone();
        f(&mut cfg, self);
        self.edit.undo.unless_changed(&cfg);
        let others = cfg.gadgets != before;
        let n = cfg.gadgets.len();
        let serial = cfg.serial.clone();
        *self.all.get_mut(&serial) = cfg;
        if self.edit.selected.is_some_and(|i| i >= n) {
            self.edit.selected = n.checked_sub(1);
        }
        let note = self.save();
        if others {
            self.draw_again();
        }
        note
    }

    /// Changes the chosen gadget's place, after it was taken from the layout.
    fn reshape(&mut self, f: impl FnOnce(Place) -> Place) -> Note {
        let i = self.edit.selected?;
        self.change_gadgets(|cfg, rows| {
            if !cfg.placed_by_hand() {
                cfg.places = rows.boxes(cfg);
            }
            if let Some(p) = cfg.places.get_mut(i) {
                *p = f(*p);
            }
        })
    }

    /// Adds a gadget of [`CHOICES`]; `at`: dropped there (parts of the screen).
    fn add(&mut self, choice: usize, at: Option<(f32, f32)>) -> Note {
        let key = CHOICES.get(choice)?.0;
        let natural = self.natural(key);
        let added = std::cell::Cell::new(false);
        let note = self.change_gadgets(|cfg, rows| {
            // Dropped onto the screen: where the user puts them from now on.
            if at.is_some() && !cfg.placed_by_hand() {
                cfg.places = rows.boxes(cfg);
            }
            let size = editor::new_size(natural, rows.canvas_of(cfg));
            added.set(editor::add(cfg, key, size, at));
        });
        if added.get() {
            self.edit.selected = self.cfg().map(|c| c.gadgets.len() - 1);
            return note.or_else(|| Some((format!("{} added.", usbscreen::name_of(key)), false)));
        }
        Some((format!("There is room for {MOST_GADGETS} gadgets."), true))
    }

    /// Back to before the last change of the gadgets.
    fn undo(&mut self) -> Note {
        let mut cfg = self.cfg()?;
        let before = cfg.gadgets.clone();
        if !self.edit.undo.back(&mut cfg) {
            return None;
        }
        let others = cfg.gadgets != before;
        let n = cfg.gadgets.len();
        let serial = cfg.serial.clone();
        *self.all.get_mut(&serial) = cfg;
        if self.edit.selected.is_some_and(|i| i >= n) {
            self.edit.selected = None;
        }
        let note = self.save();
        if others {
            self.draw_again();
        }
        note
    }

    /// Lets the user choose a picture or a film in Files, on a worker.
    fn choose_background(&mut self) -> Note {
        if checking() || self.demo || self.win.is_none() {
            return None;
        }
        let start = self
            .cfg()
            .map(|c| PathBuf::from(c.backdrop.file))
            .filter(|p| !p.as_os_str().is_empty());
        let all = format!("{};{}", usbscreen::PICTURES, usbscreen::FILMS);
        self.pick.run(move |r| {
            let chosen = filesapp::pick(&Picker {
                what: Pick::File,
                title: "Picture or film for the USB screen".into(),
                start,
                filters: vec![
                    ("Pictures and films".into(), all),
                    ("Pictures and GIFs".into(), usbscreen::PICTURES.into()),
                    ("Films".into(), usbscreen::FILMS.into()),
                ],
                name: String::new(),
            });
            r.send(chosen.ok().and_then(|v| v.into_iter().next()));
        });
        None
    }

    /// Keeps the settings and tells the program that draws, or starts it.
    fn save(&mut self) -> Note {
        if self.demo || self.win.is_none() {
            return None;
        }
        if let Err(e) = self.all.save() {
            return Some((format!("Couldn't save the settings: {e}"), true));
        }
        let told = Signal::raise_named(usbscreen::CHANGED);
        if !told
            && self.all.any_on()
            && let Some(exe) = gadgets_exe()
            && let Err(e) = crow_win32::shell::run(&exe.to_string_lossy(), "--usb-screen")
        {
            return Some((format!("Can't start drawing on it: {}", e.message()), true));
        }
        None
    }

    fn change(&mut self, f: impl FnOnce(&mut Screen)) -> Note {
        let serial = self.chosen()?.serial;
        f(self.all.get_mut(&serial));
        let note = self.save();
        self.draw_again();
        note
    }

    fn screen_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let all = self.screens();
        for (i, s) in all.iter().enumerate() {
            let cfg = self.all.get(&s.serial);
            let seen = self.state.get(&s.serial);
            let name = seen
                .map(|x| x.name.clone())
                .filter(|n| !n.is_empty())
                .or_else(|| s.found.as_ref().map(|f| f.name.to_string()))
                .unwrap_or_else(|| "Thermalright Trofeo Vision".into());
            let ids = s.found.as_ref().map_or("0416:5408".into(), Found::ids);
            let answered = seen.filter(|x| x.width > 0 && x.height > 0);
            let size = match answered {
                Some(x) => {
                    let rows = if cfg.short && x.short > 0 {
                        x.short
                    } else {
                        x.height
                    };
                    format!("{}\u{d7}{rows}", x.width)
                }
                None if ids == "0416:5408" => {
                    format!("{}\u{d7}{}", Panel::BAR.width, Panel::BAR.rows(cfg.short))
                }
                None => "Size known once it answers".into(),
            };
            // The ids of one that is not connected are not known (it was set up as one).
            let mut sub = match &s.found {
                Some(_) => format!("{size} \u{b7} USB {ids} \u{b7} {}", s.serial),
                None => format!("{size} \u{b7} {}", s.serial),
            };
            let untested = match answered {
                Some(x) => x.untested,
                None => s.found.as_ref().is_some_and(Found::untested),
            };
            if untested {
                sub.push_str(" \u{b7} untested on hardware");
            }
            if answered.is_some_and(|x| x.width == x.height) {
                sub.push_str(" \u{b7} drawn in the square (a round one hides the corners)");
            }
            let (status, tone) = match (&s.found, seen) {
                (None, _) => ("Not connected".to_string(), Tone::Plain),
                (Some(_), Some(x)) if cfg.on && !x.status.is_empty() => {
                    let tone = if x.trouble { Tone::Warning } else { Tone::Good };
                    (x.status.clone(), tone)
                }
                (Some(_), _) if cfg.on => ("Starting".into(), Tone::Plain),
                (Some(_), _) => ("Off: it shows its own logo".into(), Tone::Plain),
            };
            let mut row = Row::new('\u{E7F4}', name, status)
                .detail(sub)
                .tone(tone)
                .switched(cfg.on, ON + i);
            if all.len() > 1 {
                row = row.with(vec![choice("Set up", i == self.chosen, CHOOSE + i)]);
            }
            rows.push(row);
        }
        for f in self.found.iter().flatten().filter(|f| !f.supported()) {
            rows.push(Row::new(
                '\u{E7F4}',
                f.name,
                format!(
                    "Not supported: {} \u{b7} USB {} \u{b7} {}",
                    f.kind.why,
                    f.ids(),
                    f.serial
                ),
            ));
        }
        if rows.is_empty() {
            let looking = self.found.is_none();
            rows.push(Row::new(
                '\u{E7F4}',
                if looking {
                    "Looking\u{2026}"
                } else {
                    "No USB screen is connected"
                },
                if looking {
                    ""
                } else {
                    "It shows up here when it is plugged in"
                },
            ));
        }
        rows
    }

    /// How high the screen's picture is on a page this wide.
    fn editor_height(&self, cfg: &Screen) -> f32 {
        let (w, h) = self.canvas_of(cfg);
        let room = (self.width.get() - 32.0).max(200.0);
        (room * h / w.max(1.0)).clamp(110.0, 360.0) + 32.0
    }

    /// How high the gadgets to add are, in rows of tiles.
    fn palette_height(&self) -> f32 {
        palette_rows(self.width.get()) as f32 * (TILE.1 + TILE_GAP) - TILE_GAP + 24.0
    }

    fn gadget_rows(&self, cfg: &Screen) -> Vec<Row> {
        let mut rows = vec![Row::room(self.editor_height(cfg))];
        let n = cfg.gadgets.len();
        let mut acts = vec![];
        if self.edit.undo.can(&cfg.serial) {
            acts.push(button("Undo", UNDO));
        }
        if cfg.placed_by_hand() {
            acts.push(button("Arrange evenly", EVENLY));
        }
        let chosen = self.edit.selected.filter(|i| *i < n);
        if chosen.is_some() {
            acts.extend([
                button("Smaller", SMALLER),
                button("Larger", LARGER),
                button("Remove", TAKE_OFF),
            ]);
        }
        let (title, sub) = match chosen {
            Some(i) => (
                usbscreen::name_of(&cfg.gadgets[i]).to_string(),
                "Drag it, or its corner; the arrow keys move it, Delete takes it off".to_string(),
            ),
            None if cfg.placed_by_hand() => (
                "Where you put them".into(),
                "Drag a gadget to move it; they snap to the edges, the middle and each other"
                    .into(),
            ),
            None => (
                "Arranged evenly".into(),
                "Drag a gadget to put it somewhere of your own".into(),
            ),
        };
        rows.push(Row::new('\u{E70F}', title, sub).with(acts));
        for (i, key) in cfg.gadgets.iter().enumerate() {
            let mut buttons = Vec::new();
            if i > 0 {
                buttons.push(button("Left", UP + i));
            }
            if i + 1 < n {
                buttons.push(button("Right", DOWN + i));
            }
            buttons.push(button("Remove", REMOVE + i));
            let place = format!("{} of {n}, from the left", i + 1);
            rows.push(Row::new('\u{F246}', usbscreen::name_of(key), place).with(buttons));
        }
        if n == 0 {
            rows.push(Row::new(
                '\u{E710}',
                "No gadgets",
                "The screen shows only what is behind them",
            ));
        }
        let layouts = Layout::ALL
            .iter()
            .enumerate()
            .map(|(i, l)| choice(l.2, cfg.layout == l.0, LAYOUT + i));
        rows.push(
            Row::new(
                '\u{F0E2}',
                "Layout",
                "How they share the screen when they are arranged evenly (in rows and columns \
                 on a square one)",
            )
            .with(layouts.collect()),
        );
        rows
    }

    fn add_rows(&self, cfg: &Screen) -> Vec<Row> {
        let sub = if cfg.gadgets.len() < MOST_GADGETS {
            format!("Click one, or drag it onto the screen; up to {MOST_GADGETS}")
        } else {
            format!("There is room for {MOST_GADGETS}: remove one first")
        };
        vec![
            Row::new('\u{E710}', "Add a gadget", sub),
            Row::room(self.palette_height()),
        ]
    }

    fn background_rows(&self, cfg: &Screen) -> Vec<Row> {
        let b = &cfg.backdrop;
        let kind = b.kind();
        let missing = kind.is_some() && !std::path::Path::new(&b.file).is_file();
        let name = std::path::Path::new(&b.file)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        let mut chooser = Row::new(
            '\u{E91B}',
            "Picture or film",
            "A picture, an animated GIF or a film behind the gadgets; films are never heard",
        );
        chooser = match (&name, missing) {
            (None, _) => chooser.detail("None: the color"),
            (Some(n), true) => chooser
                .detail(format!("{n} is not there: the color is shown"))
                .tone(Tone::Warning),
            (Some(n), false) => match self.drawn.as_ref().and_then(|d| d.note.clone()) {
                Some(why) => chooser.detail(why).tone(Tone::Warning),
                None => chooser.detail(n.clone()),
            },
        };
        let mut buttons = vec![button("Choose\u{2026}", BACK_CHOOSE)];
        if name.is_some() {
            buttons.push(button("None", BACK_NONE));
        }
        let mut rows = vec![chooser.with(buttons)];
        let colors = BACK_COLORS
            .iter()
            .enumerate()
            .map(|(i, c)| spot(rgb(*c), b.color == *c, COLORS + i));
        rows.push(
            Row::new(
                '\u{E790}',
                "Color",
                "Where there is no picture, and beside one that fits",
            )
            .with(colors.collect()),
        );
        if kind.is_none() {
            return rows;
        }
        let fits = Fit::ALL
            .iter()
            .enumerate()
            .map(|(i, f)| choice(f.2, b.fit == f.0, FIT + i));
        rows.push(
            Row::new(
                '\u{E740}',
                "Fit",
                "Fill: all of the screen, cut; Fit: all of the picture; Stretch: both, out of \
                 shape",
            )
            .with(fits.collect()),
        );
        rows.push(
            Row::new(
                '\u{E793}',
                "Darker",
                "So the gadgets stay easy to read on a bright picture",
            )
            .slider(Slider::new(
                b.dim as f32 / 90.0,
                format!("{} %", b.dim),
                DIM,
            )),
        );
        if matches!(kind, Some(Kind::Film | Kind::Gif)) {
            let speeds = SPEEDS
                .iter()
                .enumerate()
                .map(|(i, f)| choice(format!("{f}"), b.fps == *f, SPEED + i));
            rows.push(
                Row::new(
                    '\u{E916}',
                    "Pictures a second, at most",
                    "Fewer take less of the processor; it plays at its own speed",
                )
                .with(speeds.collect()),
            );
            rows.push(
                Row::new(
                    '\u{E8EE}',
                    "Play it again from the start",
                    "Off: it stays on its last picture",
                )
                .switched(b.looped, LOOP),
            );
        }
        if kind == Some(Kind::Film) {
            rows.push(
                Row::new(
                    '\u{E7F8}',
                    "The graphics card decodes the film",
                    "A quarter to half of the processor's time, and some 60 MB more memory; \
                     a film as large as the screen takes the least",
                )
                .switched(b.gpu, GPU),
            );
        }
        rows
    }

    /// The copy that draws before anyone signs in.
    fn boot_rows(&self) -> Vec<Row> {
        let on = self.all.before_sign_in;
        let mut row = Row::new(
            '\u{E7E8}',
            "Show before signing in",
            "Windows starts a copy of the program that draws when the PC starts, as the \
             system, until you sign in; it reads a copy of these settings",
        )
        .switched(on, BOOT);
        if on && usbscreen_boot::copy_is_older(&self.all) {
            row = row
                .detail("Your settings changed since the copy was made")
                .tone(Tone::Warning)
                .with(vec![button("Update the copy", BOOT_AGAIN)]);
        }
        vec![row]
    }

    fn picture_rows(&self, cfg: &Screen) -> Vec<Row> {
        let auto = self.state.get(&cfg.serial).map_or(0, |s| s.turn);
        let mut turns = vec![choice("Automatic", cfg.turn.is_none(), TURN)];
        turns.extend(
            TURNS
                .iter()
                .enumerate()
                .map(|(i, d)| choice(format!("{d}\u{b0}"), cfg.turn == Some(*d), TURN + 1 + i)),
        );
        let qualities = QUALITIES
            .iter()
            .enumerate()
            .map(|(i, q)| choice(format!("{q}"), cfg.quality == *q, QUALITY + i));
        let rates = RATES
            .iter()
            .enumerate()
            .map(|(i, r)| choice(format!("{r}"), cfg.rate == *r, RATE + i));
        let resends = RESENDS.iter().enumerate().map(|(i, ms)| {
            let label = match ms {
                1000 => "1 s".to_string(),
                ms => format!("{} s", *ms as f32 / 1000.0),
            };
            choice(label, cfg.resend == *ms, RESEND + i)
        });
        let mut rows = vec![
            Row::new(
                '\u{E7AD}',
                "Turn the picture",
                format!("Automatic: as the screen says it is built in ({auto}\u{b0})"),
            )
            .with(turns),
            Row::new(
                '\u{E706}',
                "Brightness",
                "The screen has no light to dim: the picture is darkened",
            )
            .slider(Slider::new(
                (cfg.brightness as f32 - 10.0) / 90.0,
                format!("{} %", cfg.brightness),
                BRIGHT,
            )),
            Row::new(
                '\u{EB9F}',
                "Picture quality",
                "JPEG quality; lowered by itself when a picture would be too large",
            )
            .with(qualities.collect()),
            Row::new(
                '\u{E916}',
                "New pictures a second, at most",
                "Clocks and meters change every second or two",
            )
            .with(rates.collect()),
            Row::new(
                '\u{E72C}',
                "Send the picture again after",
                "Without a picture for two seconds, the screen shows its own logo",
            )
            .with(resends.collect()),
            Row::new(
                '\u{E708}',
                "Keep showing while the PC is locked or the displays sleep",
                "A new picture a second at most then, and films stop; off: the screen shows \
                 its own logo",
            )
            .switched(cfg.keep, KEEP),
        ];
        if self.has_short(cfg) {
            let row = short_row(self.state.get(&cfg.serial));
            rows.insert(1, row.switched(cfg.short, SHORT));
        }
        let connected = self.chosen().is_some_and(|s| s.found.is_some());
        let test = Row::new(
            '\u{E7F4}',
            "Test picture",
            "Sends a picture to the screen for ten seconds: an arrow into its top left \
             corner shows which way up it is",
        );
        rows.push(match () {
            _ if checking() || self.demo || self.win.is_none() => {
                test.detail("Not sent in a check")
            }
            _ if !connected => test.detail("The screen is not connected"),
            _ => test.with(vec![self.armed.button("Send it to the screen", TEST)]),
        });
        rows
    }

    /// Whether the chosen screen lets the user choose fewer rows (an LY bar, until it said
    /// what it is, does; the others don't).
    fn has_short(&self, cfg: &Screen) -> bool {
        match self.state.get(&cfg.serial) {
            Some(x) if x.width > 0 && x.height > 0 => x.short > 0 && x.short < x.height,
            _ => self
                .chosen()
                .and_then(|s| s.found)
                .is_none_or(|f| f.wire() == Some(Wire::Ly)),
        }
    }

    /// Switches the copy that draws before anyone signs in on (or makes it again) or off: as
    /// an administrator, on a worker.
    fn before_sign_in(&mut self, on: bool) -> Note {
        if checking() || self.demo || self.win.is_none() {
            return None;
        }
        let was = self.all.before_sign_in;
        self.all.before_sign_in = on;
        if let Some(note) = self.save() {
            self.all.before_sign_in = was;
            return Some(note);
        }
        let args = usbscreen_boot::arguments(on);
        self.boot.then(move |r| {
            let done = crate::elevate::ask(&args, |_| {});
            r.send(match done {
                Ok(()) if on => Some((
                    "The screen shows its gadgets from the PC's start now.".into(),
                    false,
                )),
                Ok(()) => Some(("Nothing is drawn before signing in now.".into(), false)),
                Err(note) => note,
            });
        });
        None
    }

    /// Sends the test picture: by the program that draws on it, or one of its own.
    fn test(&mut self) -> Note {
        if checking() || self.demo {
            return None;
        }
        let s = self.chosen()?;
        let on = self.all.get(&s.serial).on;
        if on && Signal::raise_named(usbscreen::TEST) {
            return Some((
                "The test picture is on the screen for ten seconds.".into(),
                false,
            ));
        }
        let exe = gadgets_exe()?;
        let args = format!("--usb-screen --test {}", s.serial);
        match crow_win32::shell::run(&exe.to_string_lossy(), &args) {
            Ok(()) => Some((
                "The test picture is on the screen for ten seconds.".into(),
                false,
            )),
            Err(e) => Some((format!("Can't send it: {}", e.message()), true)),
        }
    }
}

/// The switch for fewer rows: the bar's 462 as Thermalright's app sends, or another screen's.
fn short_row(seen: Option<&usbscreen::Seen>) -> Row {
    match seen.filter(|x| x.width > 0 && x.short > 0 && x.short != 462) {
        Some(x) => Row::new(
            '\u{E799}',
            format!("Picture height {}", x.short),
            format!(
                "Fixes a picture that wraps around or flickers; off: {} rows, if the bottom \
                 looks cut",
                x.height
            ),
        ),
        None => Row::new(
            '\u{E799}',
            "Picture height 462, as Thermalright's app",
            "Fixes a picture that wraps around or flickers; off: 480 rows, if the bottom \
             looks cut",
        ),
    }
}

impl Source for Rows {
    fn refresh(&mut self) {
        self.all = if self.demo {
            let mut u = UsbScreens::default();
            let d = u.get_mut("DEMO0001");
            d.on = true;
            // Placed by hand, one chosen, over one of Windows' own pictures.
            let at = |x, y, w, h| Place { x, y, w, h };
            d.places = vec![
                at(0.02, 0.06, 0.3, 0.88),
                at(0.37, 0.16, 0.19, 0.68),
                at(0.6, 0.16, 0.19, 0.68),
                at(0.81, 0.3, 0.17, 0.4),
            ];
            let wall = r"C:\Windows\Web\Wallpaper\ThemeA\img20.jpg";
            if std::path::Path::new(wall).is_file() {
                d.backdrop.file = wall.into();
                d.backdrop.dim = 35;
            }
            self.edit.selected = Some(1);
            u
        } else {
            UsbScreens::load()
        };
        self.state = if self.demo {
            let mut st = State::default();
            let s = st.get_mut("DEMO0001");
            let bar = Panel::BAR;
            s.name = bar.name.into();
            (s.width, s.height, s.short) = (bar.width, bar.height, bar.short);
            s.status = "Showing 4 gadgets".into();
            st
        } else {
            State::load()
        };
        if self.demo {
            let path = |p: &str| format!(r"\\?\USB#{p}#{{a5dcbf10}}");
            let mut found: Vec<Found> =
                ["VID_0416&PID_5408#DEMO0001", "VID_0402&PID_3922#DEMO0002"]
                    .iter()
                    .filter_map(|p| winusb::read_path(&path(p)))
                    .collect();
            found.sort_by_key(|f| !f.supported());
            self.found = Some(found);
            self.draw_again();
        } else {
            self.find.run(|r| r.send(winusb::find()));
        }
    }

    fn woke(&mut self) -> Note {
        if let Some(found) = self.find.take().pop() {
            let first = self.found.is_none();
            self.found = Some(found);
            if first || self.drawn.is_none() {
                self.draw_again();
            }
        }
        if let Some(drawn) = self.preview.take().pop().flatten() {
            self.drawn = Some(drawn);
        }
        if let Some(chosen) = self.pick.take().pop().flatten() {
            let file = chosen.to_string_lossy().into_owned();
            if usbscreen::Kind::of(&file).is_none() {
                return Some((
                    "That is no picture or film CrowShell can show.".into(),
                    true,
                ));
            }
            return self.change(|s| s.backdrop.file = file);
        }
        if let Some(note) = self.boot.take().pop() {
            // What there is now, whatever was asked for (the administrator may have said no).
            let there = usbscreen_boot::installed();
            if self.all.before_sign_in != there {
                self.all.before_sign_in = there;
                let _ = self.save();
            }
            return note;
        }
        None
    }

    fn busy(&self) -> bool {
        self.find.busy() || self.pick.busy() || self.boot.busy()
    }

    fn window(&mut self, win: Win) {
        self.win = Some(win);
        self.find.set_window(win);
        self.preview.set_window(win);
        self.pick.set_window(win);
        self.boot.set_window(win);
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut groups = vec![Group::new("USB screens", self.screen_rows()).about(
            "Small screens that plug in by USB and are no display of Windows', such as \
                 Thermalright's Trofeo Vision bar. CrowShell draws gadgets on the ones that \
                 are on; close Thermalright's own app first.",
        )];
        if let Some(cfg) = self.cfg() {
            groups.push(
                Group::new("Gadgets on it", self.gadget_rows(&cfg))
                    .about("The picture shows them with made-up numbers, as bright as set."),
            );
            groups.push(Group::new("Add a gadget", self.add_rows(&cfg)));
            groups.push(Group::new("Background", self.background_rows(&cfg)));
            groups.push(Group::new("Picture", self.picture_rows(&cfg)));
            groups.push(Group::new("Before signing in", self.boot_rows()).asks());
        }
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let screens = self.screens();
        match id {
            ON.. if id < CHOOSE => {
                let s = screens.get(id - ON)?;
                self.chosen = id - ON;
                let s = self.all.get_mut(&s.serial);
                s.on = !s.on;
                let on = s.on;
                let note = self.save();
                self.draw_again();
                return note.or_else(|| {
                    let said = if on {
                        "Gadgets are drawn on it now."
                    } else {
                        "It shows its own logo again in a moment."
                    };
                    Some((said.into(), false))
                });
            }
            CHOOSE.. if id < TURN => {
                self.chosen = id - CHOOSE;
                self.edit.selected = None;
                self.draw_again();
                return None;
            }
            TURN => return self.change(|s| s.turn = None),
            _ if (TURN + 1..TURN + 1 + TURNS.len()).contains(&id) => {
                let d = TURNS[id - TURN - 1];
                return self.change(|s| s.turn = Some(d));
            }
            SHORT => return self.change(|s| s.short = !s.short),
            QUALITY.. if id < QUALITY + QUALITIES.len() => {
                return self.change(|s| s.quality = QUALITIES[id - QUALITY]);
            }
            RATE.. if id < RATE + RATES.len() => {
                return self.change(|s| s.rate = RATES[id - RATE]);
            }
            RESEND.. if id < RESEND + RESENDS.len() => {
                return self.change(|s| s.resend = RESENDS[id - RESEND]);
            }
            LAYOUT.. if id < LAYOUT + Layout::ALL.len() => {
                return self.change(|s| s.layout = Layout::ALL[id - LAYOUT].0);
            }
            UP.. if id < DOWN => {
                let i = id - UP;
                if i > 0 {
                    return self.change_gadgets(|s, _| editor::swap(s, i - 1, i));
                }
            }
            DOWN.. if id < REMOVE => {
                let i = id - DOWN;
                return self.change_gadgets(|s, _| editor::swap(s, i, i + 1));
            }
            REMOVE.. if id < REMOVE + MOST_GADGETS => {
                let i = id - REMOVE;
                if self.edit.selected == Some(i) {
                    self.edit.selected = None;
                }
                return self.change_gadgets(|s, _| editor::remove(s, i));
            }
            PALETTE.. if id < PALETTE + CHOICES.len() => return self.add(id - PALETTE, None),
            EDIT.. if id < EDIT + MOST_GADGETS => {
                self.edit.selected = Some(id - EDIT);
                self.edit.keyed = true;
                return None;
            }
            UNDO => return self.undo(),
            EVENLY => return self.change_gadgets(|s, _| s.places.clear()),
            SMALLER => return self.reshape(|p| editor::scaled(p, 1.0 / 1.15)),
            LARGER => return self.reshape(|p| editor::scaled(p, 1.15)),
            TAKE_OFF => {
                let i = self.edit.selected.take()?;
                return self.change_gadgets(|s, _| editor::remove(s, i));
            }
            BACK_CHOOSE => return self.choose_background(),
            BACK_NONE => return self.change(|s| s.backdrop.file.clear()),
            COLORS.. if id < COLORS + BACK_COLORS.len() => {
                return self.change(|s| s.backdrop.color = BACK_COLORS[id - COLORS]);
            }
            FIT.. if id < FIT + Fit::ALL.len() => {
                return self.change(|s| s.backdrop.fit = Fit::ALL[id - FIT].0);
            }
            SPEED.. if id < SPEED + SPEEDS.len() => {
                return self.change(|s| s.backdrop.fps = SPEEDS[id - SPEED]);
            }
            LOOP => return self.change(|s| s.backdrop.looped = !s.backdrop.looped),
            GPU => return self.change(|s| s.backdrop.gpu = !s.backdrop.gpu),
            KEEP => return self.change(|s| s.keep = !s.keep),
            BOOT => return self.before_sign_in(!self.all.before_sign_in),
            BOOT_AGAIN => return self.before_sign_in(true),
            TEST if self.armed.click(TEST, win) => return self.test(),
            _ => {}
        }
        None
    }

    fn slide(&mut self, id: usize, value: f32, done: bool) -> Note {
        let serial = self.chosen()?.serial;
        let value = value.clamp(0.0, 1.0);
        let s = self.all.get_mut(&serial);
        match id {
            BRIGHT => s.brightness = (10.0 + value * 90.0).round() as u32,
            DIM => s.backdrop.dim = (value * 90.0).round() as u32,
            _ => return None,
        }
        if !done {
            return None;
        }
        let note = self.save();
        // The brightness is the editor's own; the background is drawn darker by the program.
        if id == DIM {
            self.draw_again();
        }
        note
    }
}

/// Rows of tiles of gadgets to add on a page this wide.
fn palette_rows(width: f32) -> usize {
    let across = (((width - 32.0 + TILE_GAP) / (TILE.0 + TILE_GAP)).floor() as usize).max(1);
    CHOICES.len().div_ceil(across)
}

fn rgb(c: u32) -> Color {
    Color::rgba((c >> 16) as u8, (c >> 8) as u8, c as u8, 1.0)
}

/// The pictures the editor draws with, made from what the program that draws made.
#[derive(Default)]
struct Images {
    /// Of which [`Drawn`].
    n: u64,
    back: Option<Image>,
    sheet: Option<Image>,
    palette: Option<Image>,
}

pub struct UsbScreenPage {
    list: ListPage<Rows>,
    hint: TextStyle,
    names: TextStyle,
    images: RefCell<Images>,
    /// Where the page was last drawn: a drag ends without being told.
    last_area: Cell<Rect>,
}

/// The screen's picture on the page, and the screen's size it shows.
struct Preview {
    at: Rect,
    canvas: (f32, f32),
}

impl Preview {
    /// A place on the screen, in the picture.
    fn rect(&self, p: &Place) -> Rect {
        Rect::new(
            self.at.x + p.x * self.at.w,
            self.at.y + p.y * self.at.h,
            p.w * self.at.w,
            p.h * self.at.h,
        )
    }

    /// A point of the page, as parts of the screen.
    fn part(&self, x: f32, y: f32) -> (f32, f32) {
        (
            (x - self.at.x) / self.at.w.max(1.0),
            (y - self.at.y) / self.at.h.max(1.0),
        )
    }
}

impl UsbScreenPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        Ok(Self {
            list: ListPage::new(r, Rows::new(win))?,
            hint: r.text_style(FONT, 13.0, crow_render::WEIGHT_NORMAL, Align::Center)?,
            names: r.text_style(FONT, 11.5, crow_render::WEIGHT_NORMAL, Align::Center)?,
            images: RefCell::new(Images::default()),
            last_area: Cell::new(Rect::new(0.0, 0.0, 0.0, 0.0)),
        })
    }

    /// Where the screen's picture is.
    fn shown(&self, area: Rect) -> Option<Preview> {
        let rows = &self.list.source;
        let cfg = rows.cfg()?;
        let room = *self.list.rooms(area).first()?;
        let canvas = rows.canvas_of(&cfg);
        let inner = room.inset(16.0, 16.0);
        let s = (inner.w / canvas.0.max(1.0)).min(inner.h / canvas.1.max(1.0));
        let (w, h) = (canvas.0 * s, canvas.1 * s);
        let at = Rect::new(
            inner.x + (inner.w - w) / 2.0,
            inner.y + (inner.h - h) / 2.0,
            w,
            h,
        );
        Some(Preview { at, canvas })
    }

    /// The tiles of the gadgets to add: which of [`CHOICES`] and where.
    fn tiles(&self, area: Rect) -> Vec<(usize, Rect)> {
        let Some(room) = self.list.rooms(area).get(1).copied() else {
            return Vec::new();
        };
        // As many rows as the room was made for (on a page as wide as it was then), the tiles
        // as wide as fill them, within reason.
        let rows = ((room.h - 24.0 + TILE_GAP) / (TILE.1 + TILE_GAP))
            .round()
            .max(1.0) as usize;
        let across = CHOICES.len().div_ceil(rows).max(1);
        let fill = (room.w - 32.0 - (across - 1) as f32 * TILE_GAP) / across as f32;
        let w = fill.clamp(TILE.0 * 0.6, TILE.0 * 1.4);
        let left = room.x + (room.w - (across as f32 * (w + TILE_GAP) - TILE_GAP)) / 2.0;
        (0..CHOICES.len())
            .map(|i| {
                let (col, row) = ((i % across) as f32, (i / across) as f32);
                let r = Rect::new(
                    left + col * (w + TILE_GAP),
                    room.y + 12.0 + row * (TILE.1 + TILE_GAP),
                    w,
                    TILE.1,
                );
                (i, r)
            })
            .collect()
    }

    /// The gadget at a point of the screen's picture, the last one drawn first, and whether
    /// it is its corner's grip.
    fn gadget_at(&self, area: Rect, x: f32, y: f32) -> Option<(usize, bool)> {
        let shown = self.shown(area)?;
        let rows = &self.list.source;
        // Not before they are seen, and their sizes known.
        rows.drawn.as_ref()?.palette.as_ref()?;
        let cfg = rows.cfg()?;
        let boxes = rows.boxes(&cfg);
        if let Some(i) = rows.edit.selected
            && let Some(b) = boxes.get(i)
        {
            let r = shown.rect(b);
            let grip = Rect::new(r.right() - GRIP, r.bottom() - GRIP, GRIP * 1.6, GRIP * 1.6);
            if grip.contains(x, y) {
                return Some((i, true));
            }
        }
        let found = boxes
            .iter()
            .enumerate()
            .rev()
            .find(|(_, b)| shown.rect(b).contains(x, y));
        found.map(|(i, _)| (i, false))
    }

    /// Moves the chosen gadget by `(dx, dy)` parts of the screen.
    fn nudge_chosen(&mut self, dx: f32, dy: f32) -> Note {
        self.list.source.reshape(|p| {
            Place {
                x: p.x + dx,
                y: p.y + dy,
                ..p
            }
            .kept_in()
            .unwrap_or(p)
        })
    }

    fn images(&self, r: &Renderer) {
        let rows = &self.list.source;
        let Some(d) = &rows.drawn else { return };
        let mut im = self.images.borrow_mut();
        if im.n == d.n && im.back.is_some() {
            return;
        }
        let image = |bytes: &[u8], max: u32| {
            r.decode_bytes(bytes, max)
                .and_then(|p| r.image_from_pixels(&p, 96.0))
                .ok()
        };
        im.back = image(&d.back, 1600);
        im.sheet = (!d.sheet.is_empty())
            .then(|| image(&d.sheet, 4096))
            .flatten();
        if im.palette.is_none() || im.n == 0 {
            im.palette = d.palette.as_ref().and_then(|(_, png)| image(png, 2048));
        }
        im.n = d.n;
    }

    fn draw_editor(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, hover: Option<usize>) {
        let rows = &self.list.source;
        let (Some(cfg), Some(room), Some(shown)) = (
            rows.cfg(),
            self.list.rooms(area).first().copied(),
            self.shown(area),
        ) else {
            return;
        };
        c.fill_round_rect(room, 12.0, CARD);
        let Some(d) = &rows.drawn else {
            let t: Vec<u16> = "Drawing the picture\u{2026}".encode_utf16().collect();
            c.text(&t, &self.hint, room.inset(16.0, 16.0), FAINT);
            return;
        };
        self.images(r);
        let im = self.images.borrow();
        let at = shown.at;
        c.fill_rect(at, rgb(cfg.backdrop.color));
        if let Some(back) = &im.back {
            c.image(back, at, 1.0);
        }
        let boxes = rows.boxes(&cfg);
        let f = at.w / shown.canvas.0.max(1.0);
        let palette = d.palette.as_ref();
        let mut used = vec![false; d.keys.len()];
        for (i, (key, b)) in cfg.gadgets.iter().zip(&boxes).enumerate() {
            let natural = rows.natural(key);
            let (gx, gy, s) = b.fitted(natural, shown.canvas);
            // Its own picture where one was drawn for it (it may have moved in the list since).
            let mine = (d.keys.get(i) == Some(key) && !used[i])
                .then_some(i)
                .or_else(|| (0..d.keys.len()).find(|j| !used[*j] && d.keys[*j] == *key));
            let drawn = mine.and_then(|j| Some((j, d.gadgets.get(j)?, im.sheet.as_ref()?)));
            if let Some((j, e, sheet)) = drawn {
                used[j] = true;
                let k = s / e.k;
                let dst = Rect::new(
                    at.x + (gx - e.m * k) * f,
                    at.y + (gy - e.m * k) * f,
                    e.rect.2 * k * f,
                    e.rect.3 * k * f,
                );
                let src = Rect::new(e.rect.0, e.rect.1, e.rect.2, e.rect.3);
                c.image_part(sheet, src, dst, 1.0);
            } else if let (Some((p, _)), Some(img)) = (palette, &im.palette)
                && let Some((_, e)) = p.iter().find(|(k, _)| k == key)
            {
                // Not drawn for it yet: its tile, made as large.
                let k = s / e.k;
                let dst = Rect::new(
                    at.x + (gx - e.m * k) * f,
                    at.y + (gy - e.m * k) * f,
                    e.rect.2 * k * f,
                    e.rect.3 * k * f,
                );
                let src = Rect::new(e.rect.0, e.rect.1, e.rect.2, e.rect.3);
                c.image_part(img, src, dst, 1.0);
            }
        }
        // As bright as it is set: the screen has no light of its own to dim.
        if cfg.brightness < 100 {
            let dark = 1.0 - cfg.brightness as f32 / 100.0;
            c.fill_rect(at, Color::rgba(0, 0, 0, dark));
        }
        c.stroke_round_rect(
            at.inset(-1.0, -1.0),
            2.0,
            Color::rgba(255, 255, 255, 0.18),
            1.0,
        );
        let accent = ACCENT.resolved();
        for g in &rows.edit.guides {
            match *g {
                Guide::Down(x) => {
                    let x = at.x + x * at.w;
                    c.line((x, at.y), (x, at.bottom()), accent, 1.0);
                }
                Guide::Across(y) => {
                    let y = at.y + y * at.h;
                    c.line((at.x, y), (at.right(), y), accent, 1.0);
                }
            }
        }
        for (i, b) in boxes.iter().enumerate() {
            let r = shown.rect(b);
            if rows.edit.selected == Some(i) {
                c.stroke_round_rect(r, 3.0, accent, 2.0);
                let grip = Rect::new(r.right() - GRIP / 2.0, r.bottom() - GRIP / 2.0, GRIP, GRIP);
                c.fill_round_rect(grip, 3.0, accent);
                c.stroke_round_rect(grip, 3.0, Color::rgba(255, 255, 255, 0.9), 1.0);
            } else if hover == Some(EDIT + i) {
                c.stroke_round_rect(r, 3.0, Color::rgba(255, 255, 255, 0.55), 1.0);
            }
        }
        if let Some(Dragging::New {
            choice, at: (x, y), ..
        }) = rows.edit.drag
            && rows.edit.moved
        {
            self.draw_tile_picture(
                c,
                choice,
                Rect::new(x - TILE.0 / 2.0, y - 34.0, TILE.0, 68.0),
                0.75,
            );
        }
    }

    /// The picture of gadget `choice` of [`CHOICES`] in `r`.
    fn draw_tile_picture(&self, c: &mut Canvas<'_>, choice: usize, r: Rect, opacity: f32) {
        let rows = &self.list.source;
        let im = self.images.borrow();
        let (Some((p, _)), Some(img)) = (
            rows.drawn.as_ref().and_then(|d| d.palette.as_ref()),
            &im.palette,
        ) else {
            return;
        };
        let Some((_, e)) = CHOICES
            .get(choice)
            .and_then(|(k, _)| p.iter().find(|(pk, _)| pk == k))
        else {
            return;
        };
        let s = (r.w / e.rect.2.max(1.0)).min(r.h / e.rect.3.max(1.0));
        let (w, h) = (e.rect.2 * s, e.rect.3 * s);
        let dst = Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h);
        c.image_part(
            img,
            Rect::new(e.rect.0, e.rect.1, e.rect.2, e.rect.3),
            dst,
            opacity,
        );
    }

    fn draw_palette(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, hover: Option<usize>) {
        let Some(room) = self.list.rooms(area).get(1).copied() else {
            return;
        };
        let rows = &self.list.source;
        let full = rows.cfg().is_some_and(|c| c.gadgets.len() >= MOST_GADGETS);
        self.images(r);
        for (i, t) in self.tiles(area) {
            let lit = hover == Some(PALETTE + i) && !full;
            let back = if lit {
                Color::rgba(255, 255, 255, 0.10)
            } else {
                Color::rgba(255, 255, 255, 0.04)
            };
            c.fill_round_rect(t, 8.0, back);
            let pic = Rect::new(t.x + 6.0, t.y + 6.0, t.w - 12.0, t.h - 30.0);
            self.draw_tile_picture(c, i, pic, if full { 0.4 } else { 1.0 });
            let name: Vec<u16> = CHOICES[i].1.encode_utf16().collect();
            let label = Rect::new(t.x + 2.0, t.bottom() - 22.0, t.w - 4.0, 18.0);
            c.text(&name, &self.names, label, if full { FAINT } else { TEXT });
        }
        if rows.drawn.as_ref().is_none_or(|d| d.palette.is_none()) {
            let t: Vec<u16> = "Drawing the gadgets\u{2026}".encode_utf16().collect();
            c.text(&t, &self.hint, room, FAINT);
        }
    }
}

impl Page for UsbScreenPage {
    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        self.list.place(area, title)
    }

    fn refresh(&mut self) {
        Page::refresh(&mut self.list);
    }

    fn woke(&mut self) -> Note {
        self.list.woke()
    }

    fn busy(&self) -> bool {
        self.list.busy()
    }

    fn window(&mut self, win: Win) {
        self.list.window(win);
    }

    fn settle(&mut self) {
        // What is found, then what the editor draws with (workers without a window are
        // waited for).
        self.list.settle();
        self.list.settle();
    }

    fn height(&self, area: Rect) -> f32 {
        self.list.source.width.set(area.w);
        Page::height(&self.list, area)
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        if let Some((i, _)) = self.gadget_at(area, x, y) {
            return Some(EDIT + i);
        }
        if let Some((i, _)) = self.tiles(area).into_iter().find(|(_, r)| r.contains(x, y)) {
            return Some(PALETTE + i);
        }
        self.list.hit(area, x, y)
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        let mut v = self.list.stops(area);
        if let (Some(shown), Some(cfg)) = (self.shown(area), self.list.source.cfg()) {
            let boxes = self.list.source.boxes(&cfg);
            v.extend(
                boxes
                    .iter()
                    .enumerate()
                    .map(|(i, b)| (EDIT + i, shown.rect(b))),
            );
        }
        v.extend(self.tiles(area).into_iter().map(|(i, r)| (PALETTE + i, r)));
        // As they are read: from the top, then from the left.
        v.sort_by(|a, b| {
            (a.1.y.round(), a.1.x)
                .partial_cmp(&(b.1.y.round(), b.1.x))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        v
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        if (EDIT..EDIT + MOST_GADGETS).contains(&hit) {
            let rows = &mut self.list.source;
            rows.edit.selected = Some(hit - EDIT);
            rows.edit.keyed = true;
            let fine = if key_down(VK_SHIFT) { 0.02 } else { 0.2 };
            let note = self.nudge_chosen(by * fine, 0.0);
            self.list.reload();
            return Some(note);
        }
        self.list.nudge(hit, by, area)
    }

    fn key(&mut self, vk: u16, _area: Rect) -> bool {
        let rows = &mut self.list.source;
        let control = key_down(VK_CONTROL);
        let note = if control && vk == u16::from(b'Z') {
            rows.undo()
        } else if rows.edit.keyed && rows.edit.selected.is_some() && !control {
            let step = if key_down(VK_SHIFT) { 0.001 } else { 0.01 };
            match vk {
                v if v == VK_UP.0 => self.nudge_chosen(0.0, -step),
                v if v == VK_DOWN.0 => self.nudge_chosen(0.0, step),
                v if v == VK_DELETE.0 => {
                    let rows = &mut self.list.source;
                    let i = rows.edit.selected.take();
                    i.and_then(|i| rows.change_gadgets(|s, _| editor::remove(s, i)))
                }
                // + and -, of the number pad and the row of numbers.
                0x6B | 0xBB => self.list.source.reshape(|p| editor::scaled(p, 1.1)),
                0x6D | 0xBD => self.list.source.reshape(|p| editor::scaled(p, 1.0 / 1.1)),
                _ => return false,
            }
        } else {
            return false;
        };
        let _ = note;
        self.list.reload();
        true
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        self.list.click(hit, win)
    }

    fn click_away(&mut self) {
        let rows = &mut self.list.source;
        if rows.edit.selected.take().is_some() {
            self.list.reload();
        }
    }

    fn press(&mut self, area: Rect, x: f32, y: f32) -> bool {
        let tile = self.tiles(area).into_iter().find(|(_, r)| r.contains(x, y));
        let gadget = self.gadget_at(area, x, y);
        let shown = self.shown(area);
        let rows = &mut self.list.source;
        rows.edit.moved = false;
        rows.edit.guides.clear();
        if let Some((i, _)) = tile {
            rows.edit.drag = Some(Dragging::New {
                choice: i,
                at: (x, y),
                from: (x, y),
            });
            return true;
        }
        let over = shown.as_ref().is_some_and(|s| s.at.contains(x, y));
        if let (Some((i, corner)), Some(shown), Some(cfg)) = (gadget, shown, rows.cfg()) {
            rows.edit.selected = Some(i);
            rows.edit.keyed = false;
            rows.edit.undo.keep(&cfg);
            let boxes = rows.boxes(&cfg);
            let (fx, fy) = shown.part(x, y);
            rows.edit.drag = Some(if corner {
                Dragging::Corner { i }
            } else {
                let b = boxes[i];
                Dragging::Move {
                    i,
                    grab: (fx - b.x, fy - b.y),
                }
            });
            self.list.reload();
            return true;
        }
        if over && rows.edit.selected.take().is_some() {
            self.list.reload();
        }
        self.list.press(area, x, y)
    }

    fn drag(&mut self, area: Rect, x: f32, y: f32) {
        let shown = self.shown(area);
        let rows = &mut self.list.source;
        let Some(drag) = rows.edit.drag else {
            self.list.drag(area, x, y);
            return;
        };
        let (Some(shown), Some(mut cfg)) = (shown, rows.cfg()) else {
            return;
        };
        let (fx, fy) = shown.part(x, y);
        match drag {
            Dragging::New { choice, from, .. } => {
                let far = (x - from.0).abs() + (y - from.1).abs() > 4.0;
                rows.edit.moved |= far;
                rows.edit.drag = Some(Dragging::New {
                    choice,
                    at: (x, y),
                    from,
                });
                return;
            }
            Dragging::Move { i, grab } => {
                if !cfg.placed_by_hand() {
                    cfg.places = rows.boxes(&cfg);
                }
                let Some(was) = cfg.places.get(i).copied() else {
                    return;
                };
                let others: Vec<Place> = cfg
                    .places
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .map(|(_, p)| *p)
                    .collect();
                let near = (SNAP_PX / shown.at.w.max(1.0), SNAP_PX / shown.at.h.max(1.0));
                let to = Place {
                    x: fx - grab.0,
                    y: fy - grab.1,
                    ..was
                };
                let (to, guides) = editor::snap(to, &others, near);
                rows.edit.moved |= to != was;
                rows.edit.guides = guides;
                cfg.places[i] = to;
            }
            Dragging::Corner { i } => {
                if !cfg.placed_by_hand() {
                    cfg.places = rows.boxes(&cfg);
                }
                let Some(was) = cfg.places.get(i).copied() else {
                    return;
                };
                let to = editor::resize(was, (fx, fy));
                rows.edit.moved |= to != was;
                cfg.places[i] = to;
            }
        }
        let serial = cfg.serial.clone();
        *rows.all.get_mut(&serial) = cfg;
    }

    fn release(&mut self) -> Note {
        let rows = &mut self.list.source;
        let drag = rows.edit.drag.take();
        rows.edit.guides.clear();
        let moved = std::mem::take(&mut rows.edit.moved);
        let note = match drag {
            None => return self.list.release(),
            Some(Dragging::New { choice, at, .. }) => {
                // Let go over the screen's picture: there; a click: at a free spot.
                let area = self.last_area.get();
                let over = self
                    .shown(area)
                    .filter(|s| moved && s.at.contains(at.0, at.1))
                    .map(|s| s.part(at.0, at.1));
                let rows = &mut self.list.source;
                match (over, moved) {
                    (Some(p), _) => rows.add(choice, Some(p)),
                    (None, false) => rows.add(choice, None),
                    (None, true) => None,
                }
            }
            Some(Dragging::Move { .. } | Dragging::Corner { .. }) => {
                let rows = &mut self.list.source;
                match (moved, rows.cfg()) {
                    (true, Some(cfg)) => {
                        rows.edit.undo.unless_changed(&cfg);
                        rows.save()
                    }
                    (false, Some(cfg)) => {
                        rows.edit.undo.unless_changed(&cfg);
                        None
                    }
                    _ => None,
                }
            }
        };
        self.list.reload();
        note
    }

    fn minimized(&self) {
        self.list.minimized();
        *self.images.borrow_mut() = Images::default();
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        self.last_area.set(area);
        ListPage::draw(&self.list, c, r, area, view, hover);
        let rooms = self.list.rooms(area);
        let seen = |room: &Rect| room.bottom() > view.y && room.y < view.bottom();
        if rooms.first().is_some_and(seen) {
            self.draw_editor(c, r, area, hover);
        }
        if rooms.get(1).is_some_and(seen) {
            self.draw_palette(c, r, area, hover);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_do_not_run_into_each_other() {
        const {
            assert!(
                ON + MOST_SCREENS <= CHOOSE
                    && CHOOSE + MOST_SCREENS <= TURN
                    && TURN + 1 + TURNS.len() <= SHORT
            );
            assert!(QUALITY + QUALITIES.len() <= RATE && RATE + RATES.len() <= RESEND);
            assert!(RESEND + RESENDS.len() <= LAYOUT && LAYOUT + Layout::ALL.len() <= UP);
            assert!(UP + MOST_GADGETS <= DOWN && DOWN + MOST_GADGETS <= REMOVE);
            assert!(REMOVE + MOST_GADGETS <= PALETTE && PALETTE + CHOICES.len() <= TEST);
            assert!(TEST < EDIT && EDIT + MOST_GADGETS <= UNDO && TAKE_OFF < BACK_CHOOSE);
            assert!(COLORS + BACK_COLORS.len() <= FIT && FIT + Fit::ALL.len() <= DIM);
            assert!(SPEED + SPEEDS.len() <= LOOP && GPU < KEEP);
        }
    }

    fn rows() -> Rows {
        Rows {
            find: Worker::new(None),
            found: Some(Vec::new()),
            preview: Worker::new(None),
            drawn: None,
            asked: 0,
            pick: Worker::new(None),
            boot: Worker::new(None),
            edit: Edit::default(),
            width: Cell::new(820.0),
            all: UsbScreens::default(),
            state: State::default(),
            chosen: 0,
            armed: Armed::default(),
            demo: true,
            win: None,
        }
    }

    #[test]
    fn the_demo_changes_nothing_of_the_users() {
        let mut r = rows();
        r.all.get_mut("A").gadgets = vec!["cpu".into(), "gpu".into()];
        let groups = r.groups();
        assert_eq!(groups.len(), 6);
        // Reordering and removing in memory.
        assert!(r.change_gadgets(|s, _| editor::swap(s, 0, 1)).is_none());
        assert_eq!(r.all.get("A").gadgets, ["gpu", "cpu"]);
        assert!(r.save().is_none());
    }

    #[test]
    fn what_the_program_that_draws_made_is_read() {
        let text = "screen 1920 462 0\nnote Background not found: x.png\n\
                    g 0 0 0 488 308 244 154 2 6\ng 1 0 308 100 50 x 25 1 4\n\
                    p cpu 240 0 240 135 236 163\np bad 1 2\n";
        let (note, g, p) = parse_parts(text);
        assert_eq!(note.as_deref(), Some("Background not found: x.png"));
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].natural, (244.0, 154.0));
        assert_eq!((g[0].k, g[0].m), (2.0, 6.0));
        assert_eq!(p.len(), 1);
        let (key, e) = &p[0];
        assert_eq!(key, "cpu");
        // In the middle of its cell, with a little room around it, within the cell.
        assert!(e.rect.0 >= 240.0 && e.rect.0 + e.rect.2 <= 480.01);
        assert!(e.rect.1 >= 0.0 && e.rect.1 + e.rect.3 <= 135.01);
        assert!(e.m > 0.0 && (e.rect.0 - (240.0 + 480.0 - e.rect.2) / 2.0).abs() < 0.01);
    }

    #[test]
    fn gadgets_are_added_moved_and_taken_back() {
        let mut r = rows();
        r.all.get_mut("A").gadgets = vec!["cpu".into()];
        // Added at the end, laid out by itself.
        assert!(r.add(1, None).is_some());
        assert_eq!(r.all.get("A").gadgets, ["cpu", CHOICES[1].0]);
        assert!(!r.all.get("A").placed_by_hand());
        // Made larger: from now on where the user puts them.
        r.edit.selected = Some(0);
        let before = r.boxes(&r.all.get("A"))[0];
        r.reshape(|p| editor::scaled(p, 1.15));
        let cfg = r.all.get("A");
        assert!(cfg.placed_by_hand() && cfg.places[0].w > before.w);
        // Back, twice.
        assert!(r.undo().is_none());
        assert!(!r.all.get("A").placed_by_hand());
        r.undo();
        assert_eq!(r.all.get("A").gadgets, ["cpu"]);
        // Arranged evenly again.
        r.edit.selected = Some(0);
        r.reshape(|p| editor::scaled(p, 0.5));
        assert!(r.all.get("A").placed_by_hand());
        r.change_gadgets(|s, _| s.places.clear());
        assert!(!r.all.get("A").placed_by_hand());
    }
}
