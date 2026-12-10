//! What a gadget is: something small that draws itself and answers the mouse. Its window,
//! place, size and menu are the [`crate::frame`]'s; it only says what is in it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crow_render::{
    Align, Canvas, Color, Face, Line, Rect, Renderer, TextStyle, WEIGHT_BOLD, WEIGHT_NORMAL,
    WEIGHT_SEMIBOLD,
};
use crow_theme::{BORDER, FONT, FONT_DISPLAY, FONT_ICONS, HIGHLIGHT};
use crow_ui::menu::Entry;
use crow_win32::input::Pointer;
use crow_win32::{PxRect, Win};

use crate::host::{self, Shared};
use crate::options::Control;
use crate::store::Opts;

/// The kinds of gadgets, in the gallery's order.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Calendar,
    Clock,
    Meter,
    Note,
    Playing,
    Slides,
    Drives,
    Puzzle,
    Bin,
    Time,
    Visual,
    Month,
    Song,
    Words,
    Launcher,
    Frame,
    Strip,
    Cpu,
    Gpu,
    Memory,
    Disk,
    Network,
    System,
    Sensors,
    Programs,
    Batteries,
    Pc,
    Mixer,
}

impl Kind {
    pub const ALL: [Kind; 28] = [
        Kind::Calendar,
        Kind::Clock,
        Kind::Meter,
        Kind::Note,
        Kind::Playing,
        Kind::Slides,
        Kind::Drives,
        Kind::Puzzle,
        Kind::Bin,
        Kind::Time,
        Kind::Visual,
        Kind::Month,
        Kind::Song,
        Kind::Words,
        Kind::Launcher,
        Kind::Frame,
        Kind::Strip,
        Kind::Cpu,
        Kind::Gpu,
        Kind::Memory,
        Kind::Disk,
        Kind::Network,
        Kind::System,
        Kind::Sensors,
        Kind::Programs,
        Kind::Batteries,
        Kind::Pc,
        Kind::Mixer,
    ];

    /// Its name in `gadgets.ini` and on the command line.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Calendar => "calendar",
            Kind::Clock => "clock",
            Kind::Meter => "meter",
            Kind::Note => "note",
            Kind::Playing => "playing",
            Kind::Slides => "slides",
            Kind::Drives => "drives",
            Kind::Puzzle => "puzzle",
            Kind::Bin => "bin",
            Kind::Time => "time",
            Kind::Visual => "visual",
            Kind::Month => "month",
            Kind::Song => "song",
            Kind::Words => "words",
            Kind::Launcher => "launcher",
            Kind::Frame => "picture",
            Kind::Strip => "strip",
            Kind::Cpu => "cpu",
            Kind::Gpu => "gpu",
            Kind::Memory => "memory",
            Kind::Disk => "disk",
            Kind::Network => "network",
            Kind::System => "system",
            Kind::Sensors => "sensors",
            Kind::Programs => "programs",
            Kind::Batteries => "batteries",
            Kind::Pc => "pc",
            Kind::Mixer => "mixer",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Calendar => "Calendar",
            Kind::Clock => "Clock",
            Kind::Meter => "CPU Meter",
            Kind::Note => "Sticky Note",
            Kind::Playing => "Now Playing",
            Kind::Slides => "Slide Show",
            Kind::Drives => "Drives",
            Kind::Puzzle => "Picture Puzzle",
            Kind::Bin => "Recycle Bin",
            Kind::Time => "Time",
            Kind::Visual => "Visualizer",
            Kind::Month => "Calendar",
            Kind::Song => "Now Playing",
            Kind::Words => "Words",
            Kind::Launcher => "Launcher",
            Kind::Frame => "Picture",
            Kind::Strip => "PC Line",
            Kind::Cpu => "CPU",
            Kind::Gpu => "Graphics Card",
            Kind::Memory => "Memory",
            Kind::Disk => "Disks",
            Kind::Network => "Network",
            Kind::System => "All in One",
            Kind::Sensors => "Temperatures and Fans",
            Kind::Programs => "Busiest Programs",
            Kind::Batteries => "Batteries",
            Kind::Pc => "PC Info",
            Kind::Mixer => "Volume",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Kind::Calendar => "Today, and the month behind it.",
            Kind::Clock => "The time here, or anywhere else. Eight faces.",
            Kind::Meter => "How busy the processor, memory and graphics card are.",
            Kind::Note => "Paper to write on. What you write stays.",
            Kind::Playing => "The song that is playing, with its cover and buttons.",
            Kind::Slides => "Your pictures, one after another.",
            Kind::Drives => "How much space is left on each drive.",
            Kind::Puzzle => "Put the picture back together.",
            Kind::Bin => "Drop files here to delete them.",
            Kind::Time => "The time, in type.",
            Kind::Visual => "What the music looks like.",
            Kind::Month => "The month, in type.",
            Kind::Song => "The song that is playing.",
            Kind::Words => "Words on the desktop.",
            Kind::Launcher => "Programs, folders and files to open. Drop some on it.",
            Kind::Frame => "A picture, or an animated one, in a frame.",
            Kind::Strip => "Processor, memory and network in one thin line.",
            Kind::Cpu => "How busy the processor is, core by core, its speed and how warm it gets.",
            Kind::Gpu => "How busy it is, its memory, temperature, fan and power.",
            Kind::Memory => "How much of it programs use.",
            Kind::Disk => "How full each drive is, and what it reads and writes.",
            Kind::Network => "What comes in and what goes out, with today's sum.",
            Kind::System => {
                "The processor, graphics card, memory, a drive and the network on one card."
            }
            Kind::Sensors => "Those you pick.",
            Kind::Programs => "By processor, memory, graphics card or what they read and write.",
            Kind::Batteries => "Of the mouse, keyboard, headset and controllers.",
            Kind::Pc => "What is in this PC, and how long it has been on.",
            Kind::Mixer => "How loud the PC is, and each program that makes sound.",
        }
    }

    pub fn make(self, kit: &Kit, opts: &Opts) -> Box<dyn Gadget> {
        use crate::watch::{Watch, What};
        let watch = |what| Box::new(Watch::new(what, opts));
        match self {
            Kind::Calendar => Box::new(crate::calendar::Calendar::new(opts)),
            Kind::Clock => Box::new(crate::clock::Clock::new(opts)),
            Kind::Meter => Box::new(crate::meter::Meter::new(opts)),
            Kind::Note => Box::new(crate::note::Note::new(kit, opts)),
            Kind::Playing => Box::new(crate::playing::Playing::new()),
            Kind::Slides => Box::new(crate::slides::Slides::new(opts)),
            Kind::Drives => Box::new(crate::drives::Drives::new()),
            Kind::Puzzle => Box::new(crate::puzzle::Puzzle::new(opts)),
            Kind::Bin => Box::new(crate::bin::Bin::new()),
            Kind::Time => Box::new(crate::time::Time::new(kit, opts)),
            Kind::Visual => Box::new(crate::visual::Visual::new(kit, opts)),
            Kind::Month => Box::new(crate::month::Month::new(kit, opts)),
            Kind::Song => Box::new(crate::song::Song::new(kit, opts)),
            Kind::Words => Box::new(crate::words::Words::new(kit, opts)),
            Kind::Launcher => Box::new(crate::launcher::Launcher::new(opts)),
            Kind::Frame => Box::new(crate::picture::Picture::new(kit, opts)),
            Kind::Strip => Box::new(crate::strip::Strip::new(kit, opts)),
            Kind::Cpu => watch(What::Cpu),
            Kind::Gpu => watch(What::Gpu),
            Kind::Memory => watch(What::Memory),
            Kind::Disk => watch(What::Disk),
            Kind::Network => watch(What::Network),
            Kind::System => watch(What::System),
            Kind::Sensors => watch(What::Sensors),
            Kind::Programs => watch(What::Programs),
            Kind::Batteries => watch(What::Batteries),
            Kind::Pc => watch(What::Pc),
            Kind::Mixer => Box::new(crate::mixer::Mixer::new()),
        }
    }

    /// One that shows something without a desktop, for the gallery and snapshots.
    pub fn sample(self, kit: &Kit, opts: &Opts) -> Box<dyn Gadget> {
        let mut g = self.make(kit, opts);
        g.show_sample(kit);
        g
    }
}

/// How a gadget looks right now.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Look {
    /// The mouse is over the gadget.
    pub over: bool,
    /// What of it the mouse is on ([`Gadget::hit`]).
    pub hot: Option<u32>,
    /// It has the keyboard.
    pub focus: bool,
    /// Only [`Gadget::part`] is drawn: the rest is there from the frame before.
    pub part: bool,
}

/// What pressing the mouse button on a gadget starts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Grab {
    /// The gadget is moved; without moving the mouse it is a click.
    Move,
    /// A click, if it ends on the same thing.
    Click,
    /// The gadget wants to know where the mouse goes ([`Gadget::drag`]).
    Take,
    /// The gadget is resized.
    Resize,
}

/// Messages to a gadget's window that are the gadget's own ([`Gadget::told`]).
pub const TOLD: u32 = crow_win32::msg::WM_APP + 100;
pub const TOLD_END: u32 = TOLD + 16;
/// Ids of a gadget's menu entries start here.
pub const FIRST_ID: usize = 100;

/// Positions are DIPs from the gadget's top left corner.
pub trait Gadget {
    fn size(&self) -> (f32, f32);

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look);

    /// The thing at a point that lights up and can be clicked.
    fn hit(&self, _x: f32, _y: f32) -> Option<u32> {
        None
    }

    /// Its window is there: timers and workers may start.
    fn start(&mut self, _cx: &mut Cx<'_>) {}

    fn timer(&mut self, _cx: &mut Cx<'_>, _id: usize) {}

    /// A message of its own came ([`TOLD`] and up).
    fn told(&mut self, _cx: &mut Cx<'_>, _msg: u32) {}

    /// It can be seen again, or the time, a drive or the power changed: look again.
    fn wake(&mut self, _cx: &mut Cx<'_>) {}

    /// What it asked of the PC ([`crate::live::Live::want`]) is there.
    fn fresh(&mut self, _cx: &mut Cx<'_>, _now: &crate::live::Now) {}

    /// What is drawn again when it sets [`Cx::redraw_part`].
    fn part(&self) -> Option<Rect> {
        None
    }

    fn grab(&mut self, _cx: &mut Cx<'_>, hit: Option<u32>, _x: f32, _y: f32) -> Grab {
        if hit.is_some() {
            Grab::Click
        } else {
            Grab::Move
        }
    }

    fn drag(&mut self, _cx: &mut Cx<'_>, _x: f32, _y: f32) {}

    fn click(&mut self, _cx: &mut Cx<'_>, _hit: Option<u32>) {}

    fn double_click(&mut self, cx: &mut Cx<'_>, hit: Option<u32>) {
        self.click(cx, hit);
    }

    fn wheel(&mut self, _cx: &mut Cx<'_>, _notches: f32) {}

    /// A key went down. Whether it was one of the gadget's.
    fn key(&mut self, _cx: &mut Cx<'_>, _vk: u16) -> bool {
        false
    }

    fn char(&mut self, _cx: &mut Cx<'_>, _unit: u16) {}

    fn focus(&mut self, _cx: &mut Cx<'_>, _on: bool) {}

    /// It is being made this size (only after [`Grab::Resize`]).
    fn resize(&mut self, _cx: &mut Cx<'_>, _w: f32, _h: f32) {}

    fn pointer(&self, _x: f32, _y: f32) -> Pointer {
        Pointer::Arrow
    }

    /// Whether [`Gadget::settings`] has any.
    fn has_settings(&self) -> bool {
        true
    }

    /// Its own entries in the menu.
    fn settings(&self, _opts: &Opts) -> Vec<Entry> {
        Vec::new()
    }

    /// An entry of [`Gadget::settings`] was picked.
    fn pick(&mut self, _cx: &mut Cx<'_>, _id: usize) {}

    /// What it is written in, when that may follow the wallpaper ([`crate::behind`]).
    fn ink(&mut self) -> Option<&mut crate::style::Ink> {
        None
    }

    /// All of it takes the mouse, also where nothing is drawn.
    fn solid(&self) -> bool {
        false
    }

    /// What can be set in the options' panel ([`crate::options`]); none: it has no panel.
    fn controls(&self, _opts: &Opts) -> Vec<Control> {
        Vec::new()
    }

    /// Its settings (`cx.opts`) were changed from outside: read them again.
    fn reload(&mut self, _cx: &mut Cx<'_>) {}

    /// The smallest and largest size it can be made ([`Gadget::resize`]), when that is not
    /// a matter of scale.
    fn free_size(&self) -> Option<((f32, f32), (f32, f32))> {
        None
    }

    /// It has buttons and an edge of its own: no buttons beside it, no size in its menu.
    fn own_buttons(&self) -> bool {
        false
    }

    /// Fills it with something to show in the gallery.
    fn show_sample(&mut self, _kit: &Kit) {}
}

/// What a gadget can do to the world while it answers a message.
pub struct Cx<'a> {
    pub win: Win,
    pub kit: &'a Kit,
    pub opts: &'a mut Opts,
    pub shared: &'a Shared,
    pub id: u32,
    /// Where it is on the screens, in pixels.
    pub body: PxRect,
    /// Pixels per DIP, its size included.
    pub scale: f32,
    /// Set to have it drawn again.
    pub redraw: bool,
    /// Set to have only [`Gadget::part`] of it drawn again.
    pub redraw_part: bool,
    /// Set when `opts` changed and should be saved.
    pub save: bool,
}

/// Whether anyone can see a gadget.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seen {
    Yes,
    /// Other windows cover it.
    Covered,
    /// The display is off, or the PC is locked.
    Off,
}

impl Cx<'_> {
    pub fn seen(&self) -> Seen {
        if !self.shared.display_on.get() || self.shared.live.locked.get() {
            return Seen::Off;
        }
        // A window of Aero-glass hides nothing.
        let glass = crow_render::glass::get().is_some();
        let covered = crow_win32::toplevel::covered(self.win.hwnd(), self.body, |h| {
            glass && h.class_name().starts_with("CrowShell.")
        });
        if covered && !self.shared.hidden {
            Seen::Covered
        } else {
            Seen::Yes
        }
    }

    /// Says that the gadget stopped its work because nobody sees it ([`Gadget::wake`] is
    /// called when that may have changed), or goes on.
    pub fn set_paused(&self, paused: bool) {
        let mut set = self.shared.paused.borrow_mut();
        let changed = if paused {
            set.insert(self.id)
        } else {
            set.remove(&self.id)
        };
        if changed && let Some(h) = self.shared.host.get() {
            h.post(host::PAUSED, 0, 0);
        }
    }

    pub fn is_paused(&self) -> bool {
        self.shared.paused.borrow().contains(&self.id)
    }

    /// Shows the gadget's options.
    pub fn open_options(&self) {
        self.win.post(crate::frame::OPTIONS, 0, 0);
    }

    /// Takes the gadget off the desktop.
    pub fn close(&self) {
        self.tell_host(host::CLOSE);
    }

    /// Opens another note beside this one.
    pub fn another(&self) {
        self.tell_host(host::ANOTHER);
    }

    fn tell_host(&self, msg: u32) {
        if let Some(h) = self.shared.host.get() {
            h.post(msg, self.id as usize, 0);
        }
    }
}

/// Runs `f` on a thread of its own with a COM apartment, and posts `msg` to the window when
/// its answer is there.
pub fn work<T: Send + 'static>(
    win: Win,
    msg: u32,
    f: impl FnOnce() -> T + Send + 'static,
) -> std::sync::mpsc::Receiver<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("gadget".into())
        .spawn(move || {
            let _com = crow_win32::com::init_sta();
            if tx.send(f()).is_ok() {
                win.post(msg, 0, 0);
            }
        });
    if let Err(e) = spawned {
        eprintln!("gadget worker not started: {e}");
    }
    rx
}

/// Opens a folder in Files.
pub fn open_folder(path: &str) {
    let files = std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.join("crowshell-files.exe")))
        .filter(|e| e.is_file());
    let r = match files {
        Some(f) => {
            // A trailing backslash ("C:\") would escape the closing quote: double it.
            let end = if path.ends_with('\\') { "\\" } else { "" };
            crow_win32::shell::run(&f.to_string_lossy(), &format!("\"{path}{end}\""))
        }
        None => crow_win32::shell::open(path),
    };
    if let Err(e) = r {
        eprintln!("{path} not opened: {e}");
    }
}

/// A menu entry with a check mark or without.
pub fn choice(id: usize, label: &str, checked: bool) -> Entry {
    Entry::Rich {
        id,
        glyph: ' ',
        picture: None,
        label: label.into(),
        checked,
        enabled: true,
    }
}

pub fn submenu(glyph: char, label: &str, entries: Vec<Entry>) -> Entry {
    Entry::Sub {
        glyph,
        picture: None,
        label: label.into(),
        entries,
    }
}

pub fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// How text looks.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Type {
    font: &'static str,
    /// Tenths of a DIP.
    size: u32,
    weight: u8,
    align: u8,
    wrap: bool,
}

impl Type {
    pub fn of(font: &'static str, size: f32) -> Self {
        Self {
            font,
            size: (size * 10.0).round() as u32,
            weight: 0,
            align: 0,
            wrap: false,
        }
    }

    pub fn text(size: f32) -> Self {
        Self::of(FONT, size)
    }

    pub fn display(size: f32) -> Self {
        Self::of(FONT_DISPLAY, size)
    }

    /// Symbols.
    pub fn glyph(size: f32) -> Self {
        Self::of(FONT_ICONS, size).center()
    }

    pub fn semibold(self) -> Self {
        Self { weight: 1, ..self }
    }

    pub fn bold(self) -> Self {
        Self { weight: 2, ..self }
    }

    pub fn center(self) -> Self {
        Self { align: 1, ..self }
    }

    pub fn right(self) -> Self {
        Self { align: 2, ..self }
    }

    pub fn wrapped(self) -> Self {
        Self { wrap: true, ..self }
    }
}

/// What drawing needs: one for all gadgets.
pub struct Kit {
    pub r: Renderer,
    styles: RefCell<HashMap<Type, Rc<TextStyle>>>,
    /// Lines of large type ([`Kit::line`]).
    lines: RefCell<HashMap<String, Rc<Line>>>,
}

impl Kit {
    pub fn new() -> crow_render::Result<Self> {
        Ok(Self {
            r: Renderer::new()?,
            styles: Default::default(),
            lines: Default::default(),
        })
    }

    /// A line of text set in a font, kept for the next time.
    pub fn line(&self, s: &str, f: &Face) -> Option<Rc<Line>> {
        let key = format!(
            "{s}\n{}|{}|{}|{}|{}|{}|{}",
            f.family, f.size, f.weight, f.spacing, f.tabular, f.italic, f.stretch
        );
        if let Some(l) = self.lines.borrow().get(&key) {
            return Some(l.clone());
        }
        let l = self.r.line(s, f, None);
        let l = Rc::new(l.inspect_err(|e| eprintln!("text: {e}")).ok()?);
        let mut all = self.lines.borrow_mut();
        if all.len() > 250 {
            all.clear(); // times of the day add up
        }
        all.insert(key, l.clone());
        Some(l)
    }

    pub fn style(&self, t: Type) -> Option<Rc<TextStyle>> {
        if let Some(s) = self.styles.borrow().get(&t) {
            return Some(s.clone());
        }
        let weight = [WEIGHT_NORMAL, WEIGHT_SEMIBOLD, WEIGHT_BOLD][t.weight as usize];
        let align = [Align::Leading, Align::Center, Align::Trailing][t.align as usize];
        let s = self
            .r
            .text_style(t.font, t.size as f32 / 10.0, weight, align)
            .and_then(|s| if t.wrap { s.wrapped() } else { Ok(s) })
            .inspect_err(|e| eprintln!("text style: {e}"))
            .ok()?;
        let s = Rc::new(s);
        self.styles.borrow_mut().insert(t, s.clone());
        Some(s)
    }

    pub fn text(&self, c: &mut Canvas<'_>, s: &str, t: Type, r: Rect, color: Color) {
        if let Some(st) = self.style(t) {
            c.text(&utf16(s), &st, r, color);
        }
    }

    pub fn measure(&self, s: &str, t: Type) -> f32 {
        self.style(t)
            .map_or(0.0, |st| self.r.measure(&utf16(s), &st))
    }
}

pub fn white(a: f32) -> Color {
    Color::rgba(255, 255, 255, a)
}

pub fn black(a: f32) -> Color {
    Color::rgba(0, 0, 0, a)
}

/// The pane most gadgets sit on.
pub fn card(c: &mut Canvas<'_>, r: Rect, radius: f32) {
    c.shadow(r, radius, 3.0, 12.0, black(0.36));
    let glass = c.glass().is_some();
    c.panel(r, radius, Color::rgba(26, 28, 34, 0.86));
    if !glass {
        c.fill_round_rect_vgradient(
            Rect::new(r.x + 1.0, r.y + 1.0, r.w - 2.0, 40.0),
            radius - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
    }
    c.stroke_round_rect(r.inset(0.5, 0.5), radius - 0.5, BORDER, 1.0);
}

/// A round button with a symbol, as the media buttons.
pub fn button(c: &mut Canvas<'_>, kit: &Kit, r: Rect, glyph: char, size: f32, hot: bool) {
    if hot {
        c.fill_round_rect(r, r.h / 2.0, white(0.16));
    }
    kit.text(
        c,
        glyph.encode_utf8(&mut [0; 4]),
        Type::glyph(size),
        r,
        white(if hot { 1.0 } else { 0.85 }),
    );
}

/// "34.0 MB".
pub fn bytes_text(n: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1000.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 || v >= 99.5 {
        format!("{v:.0} {}", UNITS[u])
    } else if v >= 9.95 {
        format!("{v:.1} {}", UNITS[u])
    } else {
        format!("{v:.2} {}", UNITS[u])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_have_one_name_each() {
        for k in Kind::ALL {
            assert_eq!(Kind::from_key(k.key()), Some(k));
        }
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(bytes_text(512), "512 bytes");
        assert_eq!(bytes_text(1536), "1.50 KB");
        assert_eq!(bytes_text(34 * 1024 * 1024), "34.0 MB");
        assert_eq!(bytes_text(1023 * 1024 * 1024), "1.00 GB");
        assert_eq!(bytes_text(931 * 1024 * 1024 * 1024), "931 GB");
    }
}
