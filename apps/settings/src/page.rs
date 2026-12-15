//! What the simpler Settings pages have in common: [`Page`], which `main` draws and clicks
//! without knowing which page it is; [`ListPage`], a page of titled groups of rows with
//! buttons, switches and text boxes, which only needs to be told what to show ([`Source`]);
//! and [`Worker`], for pages that wait on Windows (never on the window's thread).

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_DISPLAY, FONT_ICONS, GREEN, MUTED, RED, TEXT};
use crow_ui::doing::Doing;
use crow_ui::stops;
use crow_win32::Win;
use crow_win32::inputprefs::rest_of_double_click;

use crate::icons::Icons;

/// Posted to the window when a page's [`Worker`] has something.
pub const READY: u32 = crow_win32::msg::WM_APP + 45;

/// Posted to the window to scroll the page down to `wparam`, from the page's top.
pub const SCROLL_TO: u32 = crow_win32::msg::WM_APP + 46;

/// A message for the bottom of the window, and whether it is bad news.
pub type Note = Option<(String, bool)>;

pub trait Page {
    /// Read what it shows again (the page was opened, or Settings came back to the front).
    fn refresh(&mut self) {}
    /// A worker of the page's has something ([`READY`]).
    fn woke(&mut self) -> Note {
        None
    }
    /// It is in the middle of something, and is kept when another page is shown.
    fn busy(&self) -> bool {
        false
    }
    /// Height of the whole page, for scrolling.
    fn height(&self, area: Rect) -> f32;
    /// What is at a point; `area` is scrolled.
    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize>;
    fn click(&mut self, hit: usize, win: Win) -> Note;
    /// A typed character (also Enter, Esc, Tab and Backspace, as `WM_CHAR` gives them);
    /// `None` when the page has no use for it.
    fn typed(&mut self, _c: char) -> Option<Note> {
        None
    }
    /// A key went down (arrows and the like); whether it used it.
    fn key(&mut self, _vk: u16, _area: Rect) -> bool {
        false
    }
    /// What Tab goes through, from the top, and where it is; `area` is scrolled.
    fn stops(&self, area: Rect) -> Vec<Stop> {
        let all = Rect::new(area.x, area.y, area.w, self.height(area));
        stops::find(all, |x, y| self.hit(area, x, y))
    }
    /// The text box that is typed in.
    fn typing(&self) -> Option<usize> {
        None
    }
    /// Whether a click on `hit` only starts typing there.
    fn is_field(&self, _hit: usize) -> bool {
        false
    }
    /// An arrow key on slider `hit`: so much further (of 1). `None`: it is no slider.
    fn nudge(&mut self, _hit: usize, _by: f32, _area: Rect) -> Option<Note> {
        None
    }
    /// Ctrl+V.
    fn pasted(&mut self, _text: &str) {}
    /// Typing searches a list, which then starts from its top again.
    fn searches(&self) -> bool {
        false
    }
    /// After a click: it shows something else now, from the top.
    fn turned(&mut self) -> bool {
        false
    }
    /// The window, once there is one: pages with workers post to it.
    fn window(&mut self, _win: Win) {}
    /// Do now what a worker would do (snapshots, which have no window).
    fn settle(&mut self) {}
    /// The left button went down; `true`: a drag begins, and no click comes of it.
    fn press(&mut self, _area: Rect, _x: f32, _y: f32) -> bool {
        false
    }
    /// The pointer moved during a drag.
    fn drag(&mut self, _area: Rect, _x: f32, _y: f32) {}
    /// The drag is over.
    fn release(&mut self) -> Note {
        None
    }
    /// The window's page timer (`TIMER_PAGE`, which the page set) went off.
    fn tick(&mut self) -> Note {
        None
    }
    /// The page timer goes on.
    fn ticking(&self) -> bool {
        false
    }
    /// The window closes.
    fn closing(&mut self) {}
    /// Where its row or group called `title` is; `area` is scrolled.
    fn place(&self, _area: Rect, _title: &str) -> Option<Rect> {
        None
    }
    /// The wheel; `true`: something on the page scrolls by itself, and the page doesn't.
    fn wheel(&mut self, _notches: f32, _area: Rect) -> bool {
        false
    }
    /// A click on nothing.
    fn click_away(&mut self) {}
    /// The window was minimized: let go of what pictures keep to be drawn with.
    fn minimized(&self) {}
    /// `view` is the part of the window the page shows in.
    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>);
}

/// What a click on something is, and where it is.
pub type Stop = (usize, Rect);

/// What a link at the end of a page does.
#[derive(Clone, Copy)]
pub enum Act {
    /// Shows another section.
    Go(usize),
}

impl Act {
    pub fn run(self, win: Win) -> Note {
        let Act::Go(section) = self;
        crate::go(win, section);
        None
    }
}

// --- Work off the window's thread -------------------------------------------------------------

/// Where a worker sends what it finds.
pub struct Reply<T> {
    tx: Sender<T>,
    win: Option<Win>,
}

impl<T> Clone for Reply<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            win: self.win,
        }
    }
}

impl<T> Reply<T> {
    pub fn send(&self, t: T) {
        if self.tx.send(t).is_ok()
            && let Some(w) = self.win
        {
            w.post(READY, 0, 0);
        }
    }
}

/// For what reports by itself, from threads of its own.
pub fn reply<T>(win: Option<Win>) -> (Reply<T>, Receiver<T>) {
    let (tx, rx) = channel();
    (Reply { tx, win }, rx)
}

type Job<T> = Box<dyn FnOnce(&Reply<T>) + Send>;

/// What the user asked for, until it ran and what it found was taken.
type Asked = Arc<Doing>;

/// One thread at a time, whose findings come back through [`READY`]. Without a window (in a
/// snapshot) the work is waited for.
pub struct Worker<T> {
    win: Option<Win>,
    rx: Option<Receiver<T>>,
    /// What runs was asked for by the user.
    asked: Option<Asked>,
    /// What waits its turn, the first to start first.
    queued: VecDeque<(Job<T>, Asked)>,
}

impl<T: Send + 'static> Worker<T> {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            win,
            rx: None,
            asked: None,
            queued: VecDeque::new(),
        }
    }

    /// The window, once there is one.
    pub fn set_window(&mut self, win: Win) {
        self.win = Some(win);
    }

    /// Something still runs, or has found something that was not taken yet.
    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    /// Starts `f` in a multithreaded apartment, unless something still runs (which will then
    /// do): for reading.
    pub fn run(&mut self, f: impl FnOnce(&Reply<T>) + Send + 'static) {
        if !self.busy() {
            self.start(Box::new(f), None);
        }
    }

    /// Starts `f` now, or after what still runs and waits: for what the user asked for. It is
    /// done to its end, also when its page is left or the window closed.
    pub fn then(&mut self, f: impl FnOnce(&Reply<T>) + Send + 'static) {
        let asked = Arc::new(Doing::begin());
        if self.busy() {
            self.queued.push_back((Box::new(f), asked));
        } else {
            self.start(Box::new(f), Some(asked));
        }
    }

    /// As [`Worker::then`], in place of what waits: for a slider, of which only the last
    /// place counts.
    pub fn instead(&mut self, f: impl FnOnce(&Reply<T>) + Send + 'static) {
        self.queued.clear();
        self.then(f);
    }

    fn start(&mut self, f: Job<T>, asked: Option<Asked>) {
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.asked = asked.clone();
        let win = self.win;
        let thread = std::thread::Builder::new()
            .name("settings-page".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta();
                let reply = Reply { tx, win };
                f(&reply);
                drop(reply);
                drop(asked);
                if let Some(w) = win {
                    w.post(READY, 0, 0); // free again
                }
            });
        match (thread, win) {
            (Ok(t), None) => {
                let _ = t.join();
            }
            (Ok(_), Some(_)) => {}
            (Err(_), _) => (self.rx, self.asked) = (None, None),
        }
    }

    /// What it has found since the last time.
    pub fn take(&mut self) -> Vec<T> {
        let mut v = Vec::new();
        while let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(t) => v.push(t),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    (self.rx, self.asked) = (None, None);
                    if let Some((f, asked)) = self.queued.pop_front() {
                        self.start(f, Some(asked));
                    }
                }
            }
        }
        v
    }
}

/// Runs this program as an administrator for one thing (`main` knows the arguments), waits for
/// it and says what came of it: worker threads only.
pub fn as_administrator(args: &str, good: &str) -> Note {
    use crow_win32::elevated;
    let r = elevated::this()
        .and_then(|p| elevated::run(&p, args))
        .and_then(elevated::error_of);
    Some(match r {
        Ok(()) => (good.into(), false),
        Err(e) if elevated::cancelled(&e) => ("Nothing was changed".into(), false),
        Err(e) => (format!("It didn't work: {}", e.message()), true),
    })
}

// --- Rows -------------------------------------------------------------------------------------

/// What a button does, or how a line reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tone {
    #[default]
    Plain,
    /// The main thing to do here; good news.
    Good,
    Warning,
    /// Click again to do what can't be undone; bad news.
    Danger,
}

pub struct Button {
    pub label: String,
    /// The choice that is on now.
    pub on: bool,
    pub id: usize,
    pub tone: Tone,
    /// A color to choose: the button is a spot of it.
    pub spot: Option<Color>,
}

/// A color to choose.
pub fn spot(color: Color, on: bool, id: usize) -> Button {
    Button {
        spot: Some(color),
        ..choice("", on, id)
    }
}

pub fn button(label: impl Into<String>, id: usize) -> Button {
    choice(label, false, id)
}

/// One of several, `on` when it is the one chosen.
pub fn choice(label: impl Into<String>, on: bool, id: usize) -> Button {
    Button {
        label: label.into(),
        on,
        id,
        tone: Tone::Plain,
        spot: None,
    }
}

/// The main thing to do.
pub fn primary(label: impl Into<String>, id: usize) -> Button {
    Button {
        tone: Tone::Good,
        ..button(label, id)
    }
}

/// Counts clicks in the window: odd while one does what it does.
static CLICKS: AtomicUsize = AtomicUsize::new(0);

/// Does what a click does.
pub fn clicked<R>(f: impl FnOnce() -> R) -> R {
    CLICKS.fetch_add(1, Ordering::Relaxed);
    let r = f();
    CLICKS.fetch_add(1, Ordering::Relaxed);
    r
}

/// Nothing that was clicked once waits for its second click any more.
fn disarm() {
    CLICKS.fetch_add(2, Ordering::Relaxed);
}

/// "Click again": which button was clicked once, when, and as which of the window's clicks.
/// Only the very next click counts as the second: after one on another account, rule or
/// device, the same button means something else.
#[derive(Default)]
pub struct Armed {
    first: Option<(usize, std::time::Instant, usize)>,
    /// What it asks takes a while to read.
    patient: bool,
}

impl Armed {
    /// One that waits for as long as it takes to read a few sentences.
    pub fn patient() -> Self {
        Self {
            first: None,
            patient: true,
        }
    }

    fn time(&self) -> std::time::Duration {
        std::time::Duration::from_secs(if self.patient { 30 } else { 4 })
    }

    pub fn is(&self, id: usize) -> bool {
        let clicks = CLICKS.load(Ordering::Relaxed);
        self.first.is_some_and(|(i, t, n)| {
            i == id && t.elapsed() < self.time() && clicks.wrapping_sub(n) <= 2
        })
    }

    /// The button, which says so after its first click.
    pub fn button(&self, label: &str, id: usize) -> Button {
        if self.is(id) {
            Button {
                tone: Tone::Danger,
                ..button("Click again", id)
            }
        } else {
            button(label, id)
        }
    }

    /// A click: whether it is the second one (and not the rest of a double click). After the
    /// first, the button goes back by itself (the window's disarm timer).
    pub fn click(&mut self, id: usize, win: Win) -> bool {
        if self.confirms(id) {
            self.first = None;
            return true;
        }
        self.arm(id);
        win.kill_timer(crate::TIMER_DISARM);
        win.set_timer(
            crate::TIMER_DISARM,
            self.time().as_millis() as u32 + 50, // not drawn while it still counts
        );
        false
    }

    fn confirms(&self, id: usize) -> bool {
        self.is(id) && self.first.is_some_and(|a| !rest_of_double_click(a.1))
    }

    fn arm(&mut self, id: usize) {
        let clicks = CLICKS.load(Ordering::Relaxed);
        self.first = Some((id, std::time::Instant::now(), clicks));
    }
}

/// Text being typed.
#[derive(Clone, Default)]
pub struct TextBox(pub String);

impl TextBox {
    const MAX: usize = 256;

    /// A character as `WM_CHAR` gives it; whether it changed the text.
    pub fn type_char(&mut self, c: char) -> bool {
        match c {
            '\u{8}' => self.0.pop().is_some(),
            c if c.is_control() || self.0.chars().count() >= Self::MAX => false,
            c => {
                self.0.push(c);
                true
            }
        }
    }

    pub fn paste(&mut self, t: &str) {
        for c in t.chars().filter(|c| !c.is_control()) {
            self.type_char(c);
        }
    }
}

/// The text boxes of a form, one of which may be typed in.
pub struct Form<const N: usize> {
    pub text: [TextBox; N],
    pub focus: Option<usize>,
}

/// What a typed character did to a [`Form`].
#[derive(PartialEq, Eq, Debug)]
pub enum Typed {
    Nothing,
    Changed,
    /// Enter.
    Done,
    /// Esc.
    Left,
}

impl<const N: usize> Default for Form<N> {
    fn default() -> Self {
        Self {
            text: std::array::from_fn(|_| TextBox::default()),
            focus: None,
        }
    }
}

impl<const N: usize> Form<N> {
    pub fn get(&self, i: usize) -> &str {
        &self.text[i].0
    }

    /// Empties it.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn typed(&mut self, c: char) -> Typed {
        let Some(i) = self.focus else {
            return Typed::Nothing;
        };
        match c {
            '\r' => Typed::Done,
            '\u{1b}' => {
                self.focus = None;
                Typed::Left
            }
            '\t' => {
                self.focus = Some((i + 1) % N);
                Typed::Changed
            }
            c if self.text[i].type_char(c) => Typed::Changed,
            _ => Typed::Nothing,
        }
    }

    pub fn pasted(&mut self, t: &str) {
        if let Some(i) = self.focus {
            self.text[i].paste(t);
        }
    }

    /// Box `i`, whose click is `id`.
    pub fn field(&self, i: usize, hint: &str, id: usize, w: f32) -> Field {
        Field {
            text: self.text[i].0.clone(),
            hint: hint.into(),
            secret: false,
            focus: self.focus == Some(i),
            id,
            w,
        }
    }
}

/// A text box in a row.
pub struct Field {
    pub text: String,
    /// What to type, while it is empty.
    pub hint: String,
    /// Shown as dots.
    pub secret: bool,
    /// Typing goes here.
    pub focus: bool,
    pub id: usize,
    pub w: f32,
}

impl Field {
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }
}

/// A value to drag in a row.
pub struct Slider {
    /// 0 to 1.
    pub value: f32,
    /// What it stands for, right of it.
    pub text: String,
    pub id: usize,
    pub w: f32,
    /// Dimmed: what it sets is off.
    pub off: bool,
    /// Only shows how much of something there is now, such as a microphone's level.
    pub meter: bool,
}

impl Slider {
    /// Room for `text`.
    const TEXT_W: f32 = 64.0;

    pub fn new(value: f32, text: impl Into<String>, id: usize) -> Self {
        Self {
            value: value.clamp(0.0, 1.0),
            text: text.into(),
            id,
            w: 200.0,
            off: false,
            meter: false,
        }
    }
}

#[derive(Default)]
pub struct Row {
    pub glyph: char,
    pub title: String,
    pub sub: String,
    /// How `sub` reads.
    pub tone: Tone,
    /// A line under `sub`.
    pub detail: String,
    pub buttons: Vec<Button>,
    /// On or off, and what a click on it is.
    pub switch: Option<(bool, usize)>,
    pub field: Option<Field>,
    pub slider: Option<Slider>,
    /// A line of an open list of choices: chosen or not, and what a click on it is.
    pub pick: Option<(bool, usize)>,
    /// The title is what the page is about.
    pub large: bool,
    /// The file whose icon is shown instead of the glyph.
    pub icon: Option<String>,
    /// Only room, so high, for a page to draw in ([`ListPage::room`]).
    pub room: f32,
}

impl Row {
    pub fn new(glyph: char, title: impl Into<String>, sub: impl Into<String>) -> Self {
        Self {
            glyph,
            title: title.into(),
            sub: sub.into(),
            ..Default::default()
        }
    }

    /// Room to draw something of the page's own in.
    pub fn room(h: f32) -> Self {
        Self {
            room: h,
            ..Default::default()
        }
    }

    /// A line of an open list of choices.
    pub fn pick(title: impl Into<String>, on: bool, id: usize) -> Self {
        Self {
            title: title.into(),
            pick: Some((on, id)),
            ..Default::default()
        }
    }

    pub fn with(mut self, buttons: Vec<Button>) -> Self {
        self.buttons = buttons;
        self
    }

    pub fn switched(mut self, on: bool, id: usize) -> Self {
        self.switch = Some((on, id));
        self
    }

    pub fn detail(mut self, text: impl Into<String>) -> Self {
        self.detail = text.into();
        self
    }

    pub fn tone(mut self, t: Tone) -> Self {
        self.tone = t;
        self
    }

    pub fn field(mut self, f: Field) -> Self {
        self.field = Some(f);
        self
    }

    pub fn slider(mut self, s: Slider) -> Self {
        self.slider = Some(s);
        self
    }

    pub fn icon(mut self, file: Option<String>) -> Self {
        self.icon = file;
        self
    }

    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    fn height(&self) -> f32 {
        match (&self.pick, self.detail.is_empty()) {
            _ if self.room > 0.0 => self.room,
            (Some(_), _) => PICK_H,
            (_, false) if self.large => LARGE_H + 18.0,
            _ if self.large => LARGE_H,
            (None, true) => ROW_H,
            (None, false) => ROW_H + 18.0,
        }
    }
}

/// Where what is at the right of a row goes.
#[derive(Default)]
struct Placed {
    /// Where it starts: the text ends before that.
    left: f32,
    slider: Option<Rect>,
    field: Option<Rect>,
    buttons: Vec<Rect>,
    /// What the row is higher, with lines under its text.
    under: f32,
}

impl Row {
    /// Places the buttons, as wide as `widths`, and the rest: beside the text, for which
    /// `need` has to be left, or else in lines under it. `top` is the row without those.
    fn place(&self, top: Rect, widths: &[f32], need: f32) -> Placed {
        // From the right: the switch, the buttons, the text box, the slider.
        let mut left = top.right() - 16.0;
        if self.switch.is_some() {
            left -= SWITCH_W + 12.0;
        }
        let text = left - 4.0;
        let mut x = left - widths.iter().map(|w| w + 8.0).sum::<f32>() + 8.0;
        if !widths.is_empty() {
            left = x - 8.0;
        }
        let field = self.field.as_ref().map(|f| {
            left -= f.w;
            let at = Rect::new(left, top.y + (top.h - FIELD_H) / 2.0, f.w, FIELD_H);
            left -= 8.0;
            at
        });
        let slider = self.slider.as_ref().map(|s| {
            left -= s.w + Slider::TEXT_W;
            let at = Rect::new(left, top.y, s.w, top.h);
            left -= 12.0;
            at
        });
        let left = left - 4.0;
        if left >= top.x + TEXT_X + need {
            let y = top.y + (top.h - BUTTON_H) / 2.0;
            let place = |w: &f32| {
                let at = Rect::new(x, y, *w, BUTTON_H);
                x += w + 8.0;
                at
            };
            return Placed {
                left,
                slider,
                field,
                buttons: widths.iter().map(place).collect(),
                under: 0.0,
            };
        }
        // As many in a line as there is room for.
        const LINE: f32 = BUTTON_H + 8.0;
        let inner = (top.w - 32.0).max(0.0);
        let mut lines: Vec<(f32, Vec<f32>)> = Vec::new();
        let all = self.slider.iter().map(|s| s.w + Slider::TEXT_W);
        let all = all.chain(self.field.iter().map(|f| f.w));
        for w in all.chain(widths.iter().copied()).map(|w| w.min(inner)) {
            match lines.last_mut() {
                Some((used, l)) if *used + 8.0 + w <= inner => {
                    *used += 8.0 + w;
                    l.push(w);
                }
                _ => lines.push((w, vec![w])),
            }
        }
        let mut places = lines.iter().enumerate().flat_map(|(i, (used, l))| {
            let y = top.bottom() - 6.0 + i as f32 * LINE;
            let mut x = top.right() - 16.0 - used;
            l.iter().map(move |w| {
                let at = Rect::new(x, y, *w, BUTTON_H);
                x += w + 8.0;
                at
            })
        });
        Placed {
            left: text,
            slider: self.slider.as_ref().and_then(|_| {
                let r = places.next()?;
                let w = (r.w - Slider::TEXT_W).max(0.0);
                Some(Rect::new(r.x, r.y, w, r.h))
            }),
            field: self.field.as_ref().and_then(|_| places.next()),
            buttons: places.collect(),
            under: lines.len() as f32 * LINE,
        }
    }
}

#[derive(Default)]
pub struct Group {
    pub title: String,
    /// A paragraph under the title.
    pub about: String,
    pub rows: Vec<Row>,
}

impl Group {
    pub fn new(title: impl Into<String>, rows: Vec<Row>) -> Self {
        Self {
            title: title.into(),
            about: String::new(),
            rows,
        }
    }

    pub fn about(mut self, text: impl Into<String>) -> Self {
        self.about = text.into();
        self
    }

    /// What is in it needs an administrator: says so where Windows will ask for one.
    pub fn asks(mut self) -> Self {
        if !crow_win32::elevated::already() {
            let dot = if self.about.is_empty() { "" } else { " " };
            self.about = format!("{}{dot}{ASKS}.", self.about);
        }
        self
    }
}

/// Said where what is clicked makes Windows ask for an administrator.
const ASKS: &str = "Windows asks for an administrator";

/// `text`, a line of a row whose button needs an administrator, with that said where Windows
/// will ask for one.
pub fn asks(text: &str) -> String {
    match crow_win32::elevated::already() {
        true => text.into(),
        false if text.is_empty() => ASKS.into(),
        false => format!("{text} \u{B7} {ASKS}"),
    }
}

/// What a [`ListPage`] shows.
pub trait Source {
    /// Read again what is not read by every [`Source::groups`].
    fn refresh(&mut self) {}
    /// A worker has something.
    fn woke(&mut self) -> Note {
        None
    }
    /// As [`Page::busy`].
    fn busy(&self) -> bool {
        false
    }
    fn groups(&mut self) -> Vec<Group>;
    /// Button, switch, text box or choice `id` was clicked.
    fn click(&mut self, id: usize, win: Win) -> Note;
    /// As [`Page::typed`].
    fn typed(&mut self, _c: char) -> Option<Note> {
        None
    }
    fn pasted(&mut self, _text: &str) {}
    /// Slider `id` was dragged to `value`; `done` when it was let go there.
    fn slide(&mut self, _id: usize, _value: f32, _done: bool) -> Note {
        None
    }
    /// As [`Page::tick`].
    fn tick(&mut self) -> Note {
        None
    }
    fn ticking(&self) -> bool {
        false
    }
    fn window(&mut self, _win: Win) {}
}

const HEAD_H: f32 = 34.0;
/// Where the text of a row starts.
const TEXT_X: f32 = 58.0;
const ROW_H: f32 = 64.0;
const PICK_H: f32 = 36.0;
const LARGE_H: f32 = 104.0;
const GAP: f32 = 6.0;
const BUTTON_H: f32 = 32.0;
const FIELD_H: f32 = 34.0;
const SWITCH_W: f32 = 44.0;

pub struct ListPage<S> {
    pub source: S,
    rows: Rows,
}

/// The rows of a [`ListPage`], whatever page they are of: there are sixty, and code that is
/// made for each of them takes a megabyte.
struct Rows {
    groups: Vec<Group>,
    /// Widths of the buttons, in the order of the rows.
    widths: Vec<f32>,
    /// Of each row, how much room its text wants beside its buttons.
    needs: Vec<f32>,
    head: TextStyle,
    about: TextStyle,
    title: TextStyle,
    large: TextStyle,
    sub: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
    measure: Renderer,
    /// Icons of files, read when they are first drawn.
    icons: Icons,
    /// The slider being dragged: its id, where it is and how far.
    dragged: Option<(usize, Rect, f32)>,
    /// What was clicked last, and the title of its row then.
    clicked: Option<(usize, String)>,
    /// The slider the arrow keys moved last, where it was and where it was to go: its steps
    /// may be bigger than theirs.
    nudged: Option<(usize, f32, f32)>,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl<S: Source> ListPage<S> {
    pub fn new(r: &Renderer, mut source: S) -> crow_render::Result<Self> {
        let mut rows = Rows::new(r)?;
        rows.set(source.groups());
        Ok(Self { source, rows })
    }

    /// Lays the rows out again, after something changed.
    pub fn reload(&mut self) {
        let groups = self.source.groups();
        self.rows.set(groups);
    }

    /// How far down group `i` begins.
    pub fn group_top(&self, area: Rect, i: usize) -> f32 {
        self.rows.group_top(area, i)
    }

    pub fn draw(
        &self,
        c: &mut Canvas<'_>,
        renderer: &Renderer,
        area: Rect,
        view: Rect,
        hover: Option<usize>,
    ) {
        self.rows.draw(c, renderer, area, view, hover);
    }

    /// Where the room is that a row left ([`Row::room`]).
    pub fn room(&self, area: Rect) -> Option<Rect> {
        self.rows.room(area)
    }

    /// Where every room is that rows left, from the top.
    pub fn rooms(&self, area: Rect) -> Vec<Rect> {
        let mut v = Vec::new();
        self.rows.lay_out(area, |part, r| {
            if let Part::Room = part {
                v.push(r);
            }
        });
        v
    }

    /// Drags to `x`, or ends the drag.
    fn drag_to(&mut self, x: Option<f32>) -> Note {
        let (id, value) = self.rows.drag_to(x)?;
        let note = self.source.slide(id, value, x.is_none());
        self.reload();
        note
    }
}

impl Rows {
    fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as B};
        Ok(Self {
            groups: Vec::new(),
            widths: Vec::new(),
            needs: Vec::new(),
            head: r.text_style(FONT, 12.5, B, Align::Leading)?,
            about: r.text_style(FONT, 11.5, N, Align::Leading)?.wrapped()?,
            title: r.text_style(FONT, 13.0, B, Align::Leading)?,
            large: r.text_style(FONT_DISPLAY, 36.0, B, Align::Leading)?,
            sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
            button: r.text_style(FONT, 12.0, B, Align::Center)?,
            measure: r.clone(),
            icons: Icons::new(48),
            dragged: None,
            clicked: None,
            nudged: None,
        })
    }

    fn set(&mut self, groups: Vec<Group>) {
        self.groups = groups;
        let rows = self.groups.iter().flat_map(|g| &g.rows);
        self.widths = rows
            .flat_map(|r| &r.buttons)
            .map(|b| match b.spot {
                Some(_) => BUTTON_H - 4.0,
                None => (self.measure.measure(&utf16(&b.label), &self.button) + 28.0).ceil(),
            })
            .collect();
        let rows = self.groups.iter().flat_map(|g| &g.rows);
        self.needs = rows.map(|r| self.need(r)).collect();
    }

    fn need(&self, r: &Row) -> f32 {
        if r.buttons.is_empty() && r.field.is_none() && r.slider.is_none() {
            return 0.0;
        }
        let title = if r.large { &self.large } else { &self.title };
        let title = self.measure.measure(&utf16(&r.title), title);
        let sub = self.measure.measure(&utf16(&r.sub), &self.sub);
        title.max(sub.min(160.0)).min(320.0).ceil()
    }

    /// The title of the row that has button, switch or choice `id`.
    fn title_of(&self, id: usize) -> Option<&str> {
        let has = |r: &&Row| {
            r.buttons.iter().any(|b| b.id == id)
                || r.switch.is_some_and(|s| s.1 == id)
                || r.pick.is_some_and(|p| p.1 == id)
        };
        let mut rows = self.groups.iter().flat_map(|g| &g.rows);
        rows.find(has).map(|r| r.title.as_str())
    }

    fn group_top(&self, area: Rect, i: usize) -> f32 {
        let title = self.groups.get(i).map_or("", |g| &g.title);
        let mut at = 0.0;
        self.lay_out(area, |part, r| {
            if matches!(part, Part::Head(t) if t == title) {
                at = r.y - area.y;
            }
        });
        at
    }

    /// Where the row called `title` is, or the group: from its title to its last row.
    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        let title = title.to_lowercase();
        let called = |t: &str| t.to_lowercase() == title;
        let (mut row, mut group) = (None, None);
        let mut inside = false;
        self.lay_out(area, |part, r| match part {
            Part::Head(t) => {
                inside = group.is_none() && called(t);
                if inside {
                    group = Some(r);
                }
            }
            Part::Row(w, _) if row.is_none() && called(&w.title) => row = Some(r),
            Part::Row(..) | Part::Room if inside => {
                let top = group.map_or(r.y, |g: Rect| g.y);
                group = Some(Rect::new(r.x, top, r.w, r.bottom() - top));
            }
            _ => {}
        });
        row.or(group)
    }

    /// Calls `f` with each part and where it goes.
    fn lay_out(&self, area: Rect, mut f: impl FnMut(Part<'_>, Rect)) -> f32 {
        let mut y = area.y;
        let (mut n, mut m) = (0, 0);
        for g in &self.groups {
            if !g.title.is_empty() {
                let at = Rect::new(area.x + 2.0, y, area.w - 4.0, HEAD_H);
                f(Part::Head(&g.title), at);
                y += HEAD_H;
            }
            if !g.about.is_empty() {
                let w = (area.w - 4.0).max(1.0);
                let h = self
                    .measure
                    .measure_height(&utf16(&g.about), &self.about, w)
                    .ceil();
                f(Part::About(&g.about), Rect::new(area.x + 2.0, y, w, h));
                y += h + 10.0;
            }
            for (i, row) in g.rows.iter().enumerate() {
                let widths = &self.widths[n..n + row.buttons.len()];
                n += row.buttons.len();
                let h = row.height();
                let top = Rect::new(area.x, y, area.w, h);
                let p = row.place(top, widths, self.needs[m]);
                m += 1;
                let card = Rect::new(area.x, y, area.w, h + p.under);
                match row.room > 0.0 {
                    true => f(Part::Room, card),
                    false => f(Part::Row(row, p.left), card),
                }
                if let (Some(s), Some(at)) = (&row.slider, p.slider) {
                    f(Part::Slider(s), at);
                }
                if let (Some(fl), Some(at)) = (&row.field, p.field) {
                    f(Part::Field(fl), at);
                }
                for (b, at) in row.buttons.iter().zip(p.buttons) {
                    f(Part::Button(b), at);
                }
                if let Some((on, id)) = row.switch {
                    let x = card.right() - 16.0 - SWITCH_W;
                    let at = Rect::new(x, y + (h - 22.0) / 2.0, SWITCH_W, 22.0);
                    f(Part::Switch(on, id), at);
                }
                // The lines of a list stand together.
                let next = g.rows.get(i + 1);
                let on = row.pick.is_some() && next.is_none_or(|r| r.pick.is_some());
                y += card.h + if on { 2.0 } else { GAP };
            }
            y += 8.0;
        }
        y - area.y
    }

    fn draw(
        &self,
        c: &mut Canvas<'_>,
        renderer: &Renderer,
        area: Rect,
        view: Rect,
        hover: Option<usize>,
    ) {
        self.lay_out(area, |part, r| {
            if r.bottom() < view.y || r.y > view.bottom() {
                return;
            }
            match part {
                Part::Head(t) => c.text(&utf16(t), &self.head, r, MUTED),
                Part::About(t) => c.text(&utf16(t), &self.about, r, MUTED),
                Part::Row(row, right) => {
                    self.draw_row(c, row, r, right, hover);
                    if let Some(file) = &row.icon {
                        let y = r.y + (row.height() - 24.0) / 2.0;
                        let at = Rect::new(r.x + 18.0, y, 24.0, 24.0);
                        self.icons.with(renderer, file, |img| c.image(img, at, 1.0));
                    }
                }
                Part::Room => {}
                Part::Field(f) => self.draw_field(c, f, r),
                Part::Slider(s) => self.draw_slider(c, s, r, hover == Some(s.id)),
                Part::Switch(on, id) => {
                    let a = if hover == Some(id) { 0.24 } else { 0.16 };
                    let off = Color::rgba(255, 255, 255, a);
                    c.fill_round_rect(r, 11.0, if on { ACCENT } else { off });
                    let kx = if on { r.right() - 11.0 } else { r.x + 11.0 };
                    c.fill_ellipse(kx, r.y + 11.0, 8.0, 8.0, TEXT);
                }
                Part::Button(b) if b.spot.is_some() => {
                    let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                    if b.on || hover == Some(b.id) {
                        let a = if b.on { 1.0 } else { 0.45 };
                        c.stroke_ellipse(x, y, 14.0, 14.0, TEXT.with_alpha(a), 2.0);
                    }
                    c.fill_ellipse(x, y, 10.5, 10.5, b.spot.unwrap_or(TEXT));
                }
                Part::Button(b) => {
                    let over = hover == Some(b.id);
                    let fill = match (b.tone, b.on) {
                        (_, true) => SELECTED,
                        (Tone::Good, _) if over => ACCENT,
                        (Tone::Good, _) => ACCENT.with_alpha(0.75),
                        (Tone::Danger, _) => RED.with_alpha(0.35),
                        _ if over => CARD_HOVER,
                        _ => CARD,
                    };
                    c.fill_round_rect(r, 8.0, fill);
                    c.text(&utf16(&b.label), &self.button, r, TEXT);
                }
            }
        });
    }

    fn draw_row(&self, c: &mut Canvas<'_>, row: &Row, r: Rect, right: f32, hover: Option<usize>) {
        if let Some((on, id)) = row.pick {
            let r = Rect::new(r.x + 12.0, r.y, r.w - 24.0, r.h);
            match (on, hover == Some(id)) {
                (true, _) => c.fill_round_rect(r, 8.0, SELECTED),
                (_, true) => c.fill_round_rect(r, 8.0, CARD_HOVER),
                _ => {}
            }
            let t = Rect::new(r.x + 12.0, r.y, r.w - 24.0, r.h);
            let color = if on { TEXT } else { MUTED };
            c.text(&utf16(&row.title), &self.sub, t, color);
            return;
        }
        c.fill_round_rect(r, 12.0, CARD);
        // Without the lines under it.
        let r = Rect::new(r.x, r.y, r.w, row.height());
        let g = Rect::new(r.x + 14.0, r.y, 32.0, r.h);
        if row.icon.is_none() {
            c.text(&utf16(&row.glyph.to_string()), &self.glyph, g, TEXT);
        }
        let x = r.x + TEXT_X;
        let w = (right - x).max(0.0);
        if row.sub.is_empty() {
            let t = Rect::new(x, r.y, w, r.h);
            c.text(&utf16(&row.title), &self.title, t, TEXT);
            return;
        }
        let color = match row.tone {
            Tone::Plain => MUTED,
            Tone::Good => GREEN,
            Tone::Warning => AMBER,
            Tone::Danger => RED,
        };
        let line = |dy: f32, h: f32| Rect::new(x, r.y + dy, w, h);
        if row.large {
            c.text(&utf16(&row.title), &self.large, line(14.0, 48.0), TEXT);
            c.text(&utf16(&row.sub), &self.sub, line(66.0, 20.0), color);
            c.text(&utf16(&row.detail), &self.sub, line(86.0, 20.0), MUTED);
            return;
        }
        c.text(&utf16(&row.title), &self.title, line(12.0, 21.0), TEXT);
        c.text(&utf16(&row.sub), &self.sub, line(33.0, 18.0), color);
        c.text(&utf16(&row.detail), &self.sub, line(51.0, 18.0), MUTED);
    }

    fn draw_slider(&self, c: &mut Canvas<'_>, s: &Slider, r: Rect, hover: bool) {
        let dragged = self.dragged.filter(|d| d.0 == s.id).map(|d| d.2);
        let value = dragged.unwrap_or(s.value);
        let line = Rect::new(r.x, r.y + r.h / 2.0 - 3.0, r.w, 6.0);
        c.fill_round_rect(line, 3.0, Color::rgba(255, 255, 255, 0.16));
        let full = Rect::new(line.x, line.y, line.w * value, line.h);
        let color = match (s.off, s.meter) {
            (true, _) => FAINT,
            (_, true) => GREEN,
            _ => ACCENT,
        };
        c.fill_round_rect(full, 3.0, color);
        if !s.meter {
            let (x, y) = (full.right(), r.y + r.h / 2.0);
            let big = if hover || dragged.is_some() { 9.0 } else { 8.0 };
            c.fill_ellipse(x, y, big, big, TEXT);
            c.fill_ellipse(x, y, 4.0, 4.0, color);
        }
        let text = Rect::new(r.right() + 14.0, r.y, Slider::TEXT_W - 14.0, r.h);
        let color = if s.off { FAINT } else { TEXT };
        c.text(&utf16(&s.text), &self.sub, text, color);
    }

    fn room(&self, area: Rect) -> Option<Rect> {
        let mut found = None;
        self.lay_out(area, |part, r| {
            if let Part::Room = part {
                found = Some(r);
            }
        });
        found
    }

    /// The slider at a point and where it is.
    fn slider_at(&self, area: Rect, x: f32, y: f32) -> Option<(usize, Rect)> {
        let mut found = None;
        self.lay_out(area, |part, r| {
            if let Part::Slider(s) = part
                && !s.meter
                && r.inset(-10.0, 0.0).contains(x, y)
            {
                found = Some((s.id, r));
            }
        });
        found
    }

    /// The slider that is dragged, and how far it is now.
    fn drag_to(&mut self, x: Option<f32>) -> Option<(usize, f32)> {
        let (id, r, value) = self.dragged.as_mut()?;
        if let Some(x) = x {
            *value = ((x - r.x) / r.w).clamp(0.0, 1.0);
        }
        let (id, value) = (*id, *value);
        if x.is_none() {
            self.dragged = None;
        }
        Some((id, value))
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        let mut found = None;
        self.lay_out(area, |part, r| {
            if !r.contains(x, y) {
                return;
            }
            match part {
                Part::Button(b) => found = Some(b.id),
                Part::Field(f) => found = Some(f.id),
                Part::Switch(_, id) => found = Some(id),
                // A row with nothing else is all switch.
                Part::Slider(s) if !s.meter => found = Some(s.id),
                Part::Row(row, _)
                    if row.buttons.is_empty() && row.field.is_none() && row.slider.is_none() =>
                {
                    found = row.switch.or(row.pick).map(|s| s.1);
                }
                _ => {}
            }
        });
        found
    }

    fn draw_field(&self, c: &mut Canvas<'_>, f: &Field, r: Rect) {
        c.fill_round_rect(r, 8.0, Color::rgba(0, 0, 0, 0.25));
        if f.focus {
            c.stroke_round_rect(r.inset(0.5, 0.5), 7.5, ACCENT, 1.0);
        }
        let at = Rect::new(r.x + 12.0, r.y, r.w - 24.0, r.h);
        let shown = match (f.text.is_empty(), f.secret) {
            (true, _) => f.hint.clone(),
            (_, true) => "\u{2022}".repeat(f.text.chars().count()),
            _ => f.text.clone(),
        };
        let t = utf16(&shown);
        let w = match f.text.is_empty() {
            true => 0.0,
            false => self.measure.measure(&t, &self.sub),
        };
        // The end of a long text is what is being typed.
        let over = match f.focus {
            true => (w + 3.0 - at.w).max(0.0),
            false => 0.0,
        };
        c.clip(at, |c| {
            // What to type is not under the caret.
            let hint = if f.focus && f.text.is_empty() {
                5.0
            } else {
                0.0
            };
            let line = Rect::new(at.x - over + hint, at.y, at.w.max(w + 4.0), at.h);
            let color = if f.text.is_empty() { FAINT } else { TEXT };
            c.text(&t, &self.sub, line, color);
            if f.focus {
                let caret = Rect::new(line.x - hint + w + 1.0, at.y + 8.0, 1.5, at.h - 16.0);
                c.fill_rect(caret, ACCENT);
            }
        });
    }
}

enum Part<'a> {
    Head(&'a str),
    About(&'a str),
    /// A row, and where what is at its right starts.
    Row(&'a Row, f32),
    Button(&'a Button),
    Field(&'a Field),
    Slider(&'a Slider),
    Switch(bool, usize),
    Room,
}

impl<S: Source> Page for ListPage<S> {
    fn window(&mut self, win: Win) {
        self.source.window(win);
    }

    fn tick(&mut self) -> Note {
        if !self.source.ticking() {
            return None;
        }
        let note = self.source.tick();
        self.reload();
        note
    }

    fn ticking(&self) -> bool {
        self.source.ticking()
    }

    fn press(&mut self, area: Rect, x: f32, y: f32) -> bool {
        let Some((id, r)) = self.rows.slider_at(area, x, y) else {
            return false;
        };
        self.rows.dragged = Some((id, r, 0.0));
        self.drag_to(Some(x));
        true
    }

    fn drag(&mut self, _: Rect, x: f32, _: f32) {
        self.drag_to(Some(x));
    }

    fn release(&mut self) -> Note {
        self.drag_to(None)
    }

    fn minimized(&self) {
        self.rows.icons.release();
    }

    fn refresh(&mut self) {
        self.source.refresh();
        self.reload();
    }

    fn woke(&mut self) -> Note {
        let note = self.source.woke();
        self.reload();
        note
    }

    fn busy(&self) -> bool {
        self.source.busy()
    }

    fn settle(&mut self) {
        let _ = self.woke();
    }

    fn height(&self, area: Rect) -> f32 {
        self.rows.lay_out(area, |_, _| ()) + 8.0
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        self.rows.hit(area, x, y)
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        let mut v = Vec::new();
        self.rows.lay_out(area, |part, r| {
            let id = match part {
                Part::Button(b) => b.id,
                Part::Field(f) => f.id,
                Part::Slider(s) if !s.meter => s.id,
                Part::Switch(_, id) => id,
                Part::Row(Row { pick: Some(p), .. }, _) => p.1,
                _ => return,
            };
            let r = match part {
                Part::Slider(_) => r.inset(-10.0, (r.h - 32.0).max(0.0) / 2.0),
                Part::Row(..) => r.inset(12.0, 0.0),
                _ => r,
            };
            // As they are read: the text box comes before the buttons right of it.
            v.push((id, r));
        });
        v
    }

    fn typing(&self) -> Option<usize> {
        let mut rows = self.rows.groups.iter().flat_map(|g| &g.rows);
        rows.find_map(|r| r.field.as_ref().filter(|f| f.focus).map(|f| f.id))
    }

    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        self.rows.place(area, title)
    }

    fn is_field(&self, hit: usize) -> bool {
        let mut rows = self.rows.groups.iter().flat_map(|g| &g.rows);
        rows.any(|r| r.field.as_ref().is_some_and(|f| f.id == hit))
    }

    fn nudge(&mut self, hit: usize, by: f32, _: Rect) -> Option<Note> {
        let mut rows = self.rows.groups.iter().flat_map(|g| &g.rows);
        let has = |r: &Row| r.slider.as_ref().filter(|s| s.id == hit).map(|s| s.value);
        let value = rows.find_map(has)?;
        let from = match self.rows.nudged {
            Some((of, was, to)) if of == hit && was == value => to,
            _ => value,
        };
        let to = (from + by).clamp(0.0, 1.0);
        self.rows.nudged = Some((hit, value, to));
        let note = self.source.slide(hit, to, true);
        self.reload();
        Some(note)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        // Other rows came or went since the first click: this is the button of another thing.
        let now = self.rows.title_of(hit);
        if let Some((id, title)) = &self.rows.clicked
            && *id == hit
            && now != Some(title)
        {
            disarm();
        }
        let note = self.source.click(hit, win);
        self.reload();
        self.rows.clicked = self.rows.title_of(hit).map(|t| (hit, t.to_string()));
        note
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let used = self.source.typed(c)?;
        self.reload();
        Some(used)
    }

    fn pasted(&mut self, text: &str) {
        self.source.pasted(text);
        self.reload();
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        ListPage::draw(self, c, r, area, view, hover);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Two;

    impl Source for Two {
        fn groups(&mut self) -> Vec<Group> {
            let row =
                |id| Row::new('x', "T", "").with(vec![button("One", id), button("Two", id + 1)]);
            let form = Form::<1>::default();
            vec![
                Group::new("A", vec![row(10)]),
                Group::new(
                    "",
                    vec![
                        row(20).field(form.field(0, "Type", 30, 100.0)),
                        Row::new('x', "S", "").switched(true, 40),
                    ],
                ),
            ]
        }
        fn click(&mut self, id: usize, _: Win) -> Note {
            Some((id.to_string(), false))
        }
    }

    #[test]
    fn finds_the_buttons() {
        let r = Renderer::new().unwrap();
        let p = ListPage::new(&r, Two).unwrap();
        let area = Rect::new(100.0, 50.0, 600.0, 400.0);
        let right = area.right() - 20.0;
        let first = area.y + HEAD_H + ROW_H / 2.0;
        assert_eq!(p.hit(area, right, first), Some(11));
        let second = area.y + HEAD_H + ROW_H + GAP + 8.0 + ROW_H / 2.0;
        assert_eq!(p.hit(area, right, second), Some(21));
        assert_eq!(p.hit(area, area.x + 30.0, first), None);
        assert!(p.height(area) > second - area.y);
        // From the left: the text box, then the buttons. A row of only a switch is all switch.
        let found = (0..600).find_map(|i| p.hit(area, area.x + i as f32, second));
        assert_eq!(found, Some(30));
        let third = second + ROW_H + GAP;
        assert_eq!(p.hit(area, area.x + 30.0, third), Some(40));
    }

    #[test]
    fn buttons_go_under_the_text_where_there_is_no_room() {
        let row = Row::new('x', "T", "")
            .with(vec![button("One", 1), button("Two", 2), button("Three", 3)])
            .switched(true, 4);
        let widths = [100.0, 120.0, 90.0];
        let top = |w: f32| Rect::new(10.0, 20.0, w, ROW_H);
        let wide = row.place(top(800.0), &widths, 160.0);
        assert_eq!(wide.under, 0.0);
        assert_eq!(wide.buttons.len(), 3);
        assert_eq!(wide.buttons[2].right(), 810.0 - 16.0 - SWITCH_W - 12.0);
        // The last width it fits at.
        let least = TEXT_X + 160.0 + 4.0 + 8.0 + 326.0 + 12.0 + SWITCH_W + 16.0;
        assert_eq!(row.place(top(least), &widths, 160.0).under, 0.0);
        let narrow = row.place(top(least - 1.0), &widths, 160.0);
        assert_eq!(narrow.under, 40.0);
        assert!(narrow.left > 10.0 + TEXT_X + 160.0, "room for the text");
        for w in [360.0, 250.0, 120.0, 40.0] {
            let p = row.place(top(w), &widths, 160.0);
            assert_eq!(p.buttons.len(), 3, "{w}");
            let end = top(w).bottom() + p.under;
            for (i, b) in p.buttons.iter().enumerate() {
                assert!(b.y >= top(w).bottom() - 6.0 && b.bottom() < end, "{w}");
                assert!(b.x >= 10.0 && b.right() <= 10.0 + w - 16.0, "{w}");
                assert!(!p.buttons[..i].iter().any(|o| o.overlaps(b)), "{w}");
            }
        }
        // The text box and the slider come first.
        let form = Form::<1>::default();
        let row = Row::new('x', "T", "")
            .field(form.field(0, "", 1, 200.0))
            .slider(Slider::new(0.5, "", 2))
            .with(vec![button("One", 3)]);
        let p = row.place(top(400.0), &[100.0], 160.0);
        let (s, f, b) = (p.slider.unwrap(), p.field.unwrap(), p.buttons[0]);
        assert!(s.y < f.y && f.y == b.y && f.right() < b.x);
    }

    #[test]
    fn tab_goes_through_rows() {
        let p = ListPage::new(&Renderer::new().unwrap(), Two).unwrap();
        let area = Rect::new(100.0, 50.0, 600.0, 400.0);
        let ids: Vec<usize> = p.stops(area).iter().map(|s| s.0).collect();
        assert_eq!(ids, [10, 11, 30, 20, 21, 40]);
        // All of them are where a click finds them.
        for (id, r) in p.stops(area) {
            assert_eq!(p.hit(area, r.x + r.w / 2.0, r.y + r.h / 2.0), Some(id));
        }
        assert!(p.is_field(30) && !p.is_field(20));
        assert_eq!(p.typing(), None);
    }

    /// A slider of three steps.
    struct Three(f32);

    impl Source for Three {
        fn groups(&mut self) -> Vec<Group> {
            let row = Row::new('x', "T", "").slider(Slider::new(self.0, "", 5));
            vec![Group::new("", vec![row])]
        }
        fn click(&mut self, _: usize, _: Win) -> Note {
            None
        }
        fn slide(&mut self, _: usize, v: f32, _: bool) -> Note {
            self.0 = (v * 2.0).round() / 2.0;
            None
        }
    }

    #[test]
    fn arrows_move_sliders() {
        let mut p = ListPage::new(&Renderer::new().unwrap(), Three(0.0)).unwrap();
        let area = Rect::new(0.0, 0.0, 600.0, 400.0);
        assert!(p.nudge(6, 0.05, area).is_none());
        for _ in 0..4 {
            p.nudge(5, 0.05, area);
            assert_eq!(p.source.0, 0.0);
        }
        p.nudge(5, 0.05, area);
        assert_eq!(p.source.0, 0.5);
        for _ in 0..20 {
            p.nudge(5, -0.05, area);
        }
        assert_eq!(p.source.0, 0.0);
    }

    #[test]
    fn types_into_forms() {
        let mut f = Form::<2>::default();
        assert_eq!(f.typed('a'), Typed::Nothing);
        f.focus = Some(0);
        assert_eq!(f.typed('a'), Typed::Changed);
        assert_eq!(f.typed('\t'), Typed::Changed);
        f.pasted("x\r\ny");
        assert_eq!(f.typed('\u{8}'), Typed::Changed);
        assert_eq!((f.get(0), f.get(1)), ("a", "x"));
        assert_eq!(f.typed('\r'), Typed::Done);
        assert_eq!(f.typed('\u{1b}'), Typed::Left);
        assert_eq!(f.focus, None);
    }

    #[test]
    fn only_the_next_click_is_the_second() {
        let mut a = Armed::default();
        clicked(|| a.arm(7));
        assert!(a.is(7) && !a.is(8), "the button says \"Click again\"");
        clicked(|| assert!(a.is(7), "the next click does it"));
        // It went to another thing: this button starts anew.
        assert!(!a.is(7));
        clicked(|| assert!(!a.is(7)));
        // What it was for is not there any more.
        clicked(|| a.arm(7));
        clicked(|| {
            disarm();
            assert!(!a.is(7));
        });
    }

    #[test]
    fn rows_are_told_by_what_is_in_them() {
        let p = ListPage::new(&Renderer::new().unwrap(), Two).unwrap();
        for (id, title) in [(11, "T"), (21, "T"), (40, "S")] {
            assert_eq!(p.rows.title_of(id), Some(title), "{id}");
        }
        assert_eq!(p.rows.title_of(99), None);
    }

    #[test]
    fn workers_report() {
        let mut w = Worker::new(None);
        w.run(|r| {
            r.send(1);
            r.send(2);
        });
        assert!(w.busy());
        w.run(|r| r.send(3)); // reading again is not worth a wait
        w.then(|r| r.send(4));
        w.then(|r| r.send(5)); // nothing that was asked for is forgotten
        assert_eq!(w.take(), [1, 2, 4, 5]);
        assert!(!w.busy());
        // Of a slider, only where it was let go.
        w.run(|r| r.send(1));
        w.instead(|r| r.send(2));
        w.instead(|r| r.send(3));
        assert_eq!(w.take(), [1, 3]);
    }

    #[test]
    fn what_was_asked_for_lasts_until_it_was_seen() {
        use crow_ui::doing;
        doing::at(78);
        let mut w = Worker::new(None);
        w.then(|r| r.send(1));
        w.then(|r| r.send(2));
        doing::at(0);
        // The first ran; its page stays until it has seen that, and the second ran too.
        assert!(doing::on(78));
        assert_eq!(w.take(), [1, 2]);
        assert!(!doing::on(78));
    }

    #[test]
    fn a_double_click_confirms_nothing() {
        let mut a = Armed::default();
        a.arm(7);
        assert!(a.is(7) && !a.confirms(7));
        let Some((_, t, _)) = &mut a.first else {
            panic!()
        };
        *t -= std::time::Duration::from_millis(1500);
        assert!(a.confirms(7) && !a.confirms(8));
        // There is time to read what is asked, where that is long.
        for (mut a, waits) in [(Armed::default(), false), (Armed::patient(), true)] {
            a.arm(7);
            let Some((_, t, _)) = &mut a.first else {
                panic!()
            };
            *t -= std::time::Duration::from_secs(20);
            assert_eq!(a.confirms(7), waits);
        }
    }
}
