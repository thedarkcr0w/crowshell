//! Settings > USB screens: small screens that plug in by USB and are no display of Windows'
//! (Thermalright's Trofeo Vision bar and its other screens), and the gadgets CrowShell draws on
//! them: which, in which order, how the picture is turned and how bright, with a picture of
//! what is sent. Each screen's name and size are what its answer said (the program that draws
//! keeps them in `usbscreen-state.ini`); every model but the 9.16" bar says it was never tried
//! on hardware, and those CrowShell does not speak to say why.
//!
//! The screens are found by the configuration manager, never opened here: only
//! `crowshell-gadgets --usb-screen` speaks to them (`crow_win32::usbscreen`), which the
//! dock starts at sign-in when one is on, and which is told when something changes. The
//! picture is drawn by that program too (`--snapshot-usb-screen`), with made-up numbers.
//! `CROWSHELL_SNAPSHOT_USBSCREEN=demo` shows a screen without one.

use std::cell::RefCell;
use std::os::windows::process::CommandExt;

use crow_config::usbscreen::{
    self, CHOICES, Layout, MOST_GADGETS, RATES, RESENDS, Screen, State, UsbScreens,
};
use crow_render::{Align, Canvas, Image, Rect, Renderer, TextStyle};
use crow_theme::window::CARD;
use crow_theme::{FAINT, FONT};
use crow_win32::Win;
use crow_win32::signal::Signal;
use crow_win32::usbscreen::{Panel, Wire};
use crow_win32::winusb::{self, Found};

use crate::page::{
    Armed, Group, ListPage, Note, Page, Row, Slider, Source, Stop, Tone, Worker, button, choice,
};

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
const ADD: usize = 200;
const TEST: usize = 300;

const QUALITIES: [u32; 4] = [70, 80, 90, 100];
const TURNS: [u32; 4] = [0, 90, 180, 270];
/// The room of the picture of what is sent.
const PREVIEW_H: f32 = 190.0;

/// A screen on the page: connected or only set up.
#[derive(Clone, Debug)]
struct Shown {
    serial: String,
    found: Option<Found>,
}

pub struct Rows {
    find: Worker<Vec<Found>>,
    found: Option<Vec<Found>>,
    preview: Worker<Option<Vec<u8>>>,
    /// The picture of what is sent, as a PNG, and which of them it is.
    picture: Option<(u64, Vec<u8>)>,
    asked: u64,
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
            picture: None,
            asked: 0,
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

    /// Has the picture of what is sent drawn again.
    fn draw_again(&mut self) {
        let Some(serial) = self.chosen().map(|s| s.serial) else {
            self.picture = None;
            return;
        };
        let Some(exe) = gadgets_exe() else {
            return;
        };
        self.asked += 1;
        let n = self.asked;
        self.preview.instead(move |r| {
            let out = std::env::temp_dir().join(format!(
                "CrowShell-usbscreen-{}-{n}.png",
                std::process::id()
            ));
            // No console window, whatever kind of program it is.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let ran = std::process::Command::new(exe)
                .arg("--snapshot-usb-screen")
                .arg(&out)
                .arg(&serial)
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            let png = ran
                .ok()
                .filter(|s| s.success())
                .and_then(|_| std::fs::read(&out).ok());
            let _ = std::fs::remove_file(&out);
            r.send(png);
        });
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

    fn gadget_rows(&self, cfg: &Screen) -> Vec<Row> {
        let mut rows = vec![Row::room(PREVIEW_H)];
        let n = cfg.gadgets.len();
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
        if n < MOST_GADGETS {
            let add = CHOICES
                .iter()
                .enumerate()
                .filter(|(_, c)| !cfg.gadgets.iter().any(|g| g == c.0))
                .map(|(i, c)| button(c.1, ADD + i));
            rows.push(
                Row::new(
                    '\u{E710}',
                    "Add a gadget",
                    format!("At the right; up to {MOST_GADGETS}"),
                )
                .with(add.collect()),
            );
        } else if n == 0 {
            rows.push(Row::new('\u{E710}', "No gadgets", "The screen stays black"));
        }
        let layouts = Layout::ALL
            .iter()
            .enumerate()
            .map(|(i, l)| choice(l.2, cfg.layout == l.0, LAYOUT + i));
        rows.push(
            Row::new('\u{F0E2}', "Layout", "How the gadgets share the strip")
                .with(layouts.collect()),
        );
        rows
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
            u.get_mut("DEMO0001").on = true;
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
            if first || self.picture.is_none() {
                self.draw_again();
            }
        }
        if let Some(png) = self.preview.take().pop() {
            self.picture = png.map(|p| (self.asked, p));
        }
        None
    }

    fn busy(&self) -> bool {
        self.find.busy()
    }

    fn window(&mut self, win: Win) {
        self.win = Some(win);
        self.find.set_window(win);
        self.preview.set_window(win);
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
                    .about("The picture shows them with made-up numbers."),
            );
            groups.push(Group::new("Picture", self.picture_rows(&cfg)));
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
                return self.change(|s| {
                    if i > 0 && i < s.gadgets.len() {
                        s.gadgets.swap(i - 1, i);
                    }
                });
            }
            DOWN.. if id < REMOVE => {
                let i = id - DOWN;
                return self.change(|s| {
                    if i + 1 < s.gadgets.len() {
                        s.gadgets.swap(i, i + 1);
                    }
                });
            }
            REMOVE.. if id < ADD => {
                let i = id - REMOVE;
                return self.change(|s| {
                    if i < s.gadgets.len() {
                        s.gadgets.remove(i);
                    }
                });
            }
            ADD.. if id < ADD + CHOICES.len() => {
                let key = CHOICES[id - ADD].0;
                return self.change(|s| {
                    if s.gadgets.len() < MOST_GADGETS {
                        s.gadgets.push(key.into());
                    }
                });
            }
            TEST if self.armed.click(TEST, win) => return self.test(),
            _ => {}
        }
        None
    }

    fn slide(&mut self, id: usize, value: f32, done: bool) -> Note {
        if id != BRIGHT {
            return None;
        }
        let percent = (10.0 + value.clamp(0.0, 1.0) * 90.0).round() as u32;
        let serial = self.chosen()?.serial;
        self.all.get_mut(&serial).brightness = percent;
        if !done {
            return None;
        }
        let note = self.save();
        self.draw_again();
        note
    }
}

pub struct UsbScreenPage {
    list: ListPage<Rows>,
    hint: TextStyle,
    /// The picture, made from the PNG of that number.
    image: RefCell<Option<(u64, Image)>>,
}

impl UsbScreenPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        Ok(Self {
            list: ListPage::new(r, Rows::new(win))?,
            hint: r.text_style(FONT, 13.0, crow_render::WEIGHT_NORMAL, Align::Center)?,
            image: RefCell::new(None),
        })
    }

    fn draw_picture(&self, c: &mut Canvas<'_>, r: &Renderer, room: Rect) {
        c.fill_round_rect(room, 12.0, CARD);
        let inner = room.inset(16.0, 16.0);
        let rows = &self.list.source;
        let mut image = self.image.borrow_mut();
        if let Some((n, png)) = &rows.picture
            && image.as_ref().is_none_or(|(m, _)| m != n)
        {
            let made = r
                .decode_bytes(png, 4096)
                .and_then(|p| r.image_from_pixels(&p, 96.0));
            *image = made.ok().map(|i| (*n, i));
        }
        match image.as_ref() {
            Some((_, img)) => {
                let (w, h) = img.size();
                let (w, h) = (w as f32, h as f32);
                let s = (inner.w / w.max(1.0)).min(inner.h / h.max(1.0));
                let (w, h) = (w * s, h * s);
                let at = Rect::new(
                    inner.x + (inner.w - w) / 2.0,
                    inner.y + (inner.h - h) / 2.0,
                    w,
                    h,
                );
                c.image(img, at, 1.0);
            }
            None => {
                let t: Vec<u16> = "Drawing the picture\u{2026}".encode_utf16().collect();
                c.text(&t, &self.hint, inner, FAINT);
            }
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
        // What is found, then the picture drawn of it (workers without a window are waited for).
        self.list.settle();
        self.list.settle();
    }

    fn height(&self, area: Rect) -> f32 {
        Page::height(&self.list, area)
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        self.list.hit(area, x, y)
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        self.list.stops(area)
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        self.list.nudge(hit, by, area)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        self.list.click(hit, win)
    }

    fn press(&mut self, area: Rect, x: f32, y: f32) -> bool {
        self.list.press(area, x, y)
    }

    fn drag(&mut self, area: Rect, x: f32, y: f32) {
        self.list.drag(area, x, y);
    }

    fn release(&mut self) -> Note {
        self.list.release()
    }

    fn minimized(&self) {
        self.list.minimized();
        *self.image.borrow_mut() = None;
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        ListPage::draw(&self.list, c, r, area, view, hover);
        if let Some(room) = self.list.room(area)
            && room.bottom() > view.y
            && room.y < view.bottom()
        {
            self.draw_picture(c, r, room);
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
            assert!(REMOVE + MOST_GADGETS <= ADD && ADD + CHOICES.len() <= TEST);
        }
    }

    #[test]
    fn the_demo_changes_nothing_of_the_users() {
        let mut r = Rows {
            find: Worker::new(None),
            found: Some(Vec::new()),
            preview: Worker::new(None),
            picture: None,
            asked: 0,
            all: UsbScreens::default(),
            state: State::default(),
            chosen: 0,
            armed: Armed::default(),
            demo: true,
            win: None,
        };
        r.all.get_mut("A").gadgets = vec!["cpu".into(), "gpu".into()];
        let groups = r.groups();
        assert_eq!(groups.len(), 3);
        // Reordering and removing in memory.
        let s = r.all.get_mut("A");
        s.gadgets.swap(0, 1);
        assert_eq!(s.gadgets, ["gpu", "cpu"]);
        assert!(r.save().is_none());
    }
}
