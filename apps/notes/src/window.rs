//! A note's window: a small layered window with the sheet in it. It moves and sizes the note
//! with the mouse, writes what is typed, has its menu, and saves it all.
//!
//! The window is larger than the sheet by [`MARGIN`] on every side, for the shadow; the edges
//! of the sheet and a little around them size the note.

use std::rc::Rc;
use std::time::Instant;

use crow_render::{Frame, LayeredSurface, Rect};
use crow_ui::menu::{self, Entry, Placement};
use crow_win32::cursor::{self, Cursor};
use crow_win32::msg::*;
use crow_win32::{
    Layer, Msg, PxRect, Win, WindowHandler, clipboard, dpi, ime, input, monitor, otherwin,
};

use crate::edit::{self, Edit, List, Reach, Side};
use crate::host::{self, Shared};
use crate::paper::{PAPERS, Pixels};
use crate::place::{self, Place};
use crate::sheet::{Bar, Look, Part, Sheet};
use crate::store::{self, MIN, Note, OPACITIES, TEXT_SIZE};
use crate::when;

/// Shows the window; posted to itself once it is made.
const START: u32 = WM_APP + 50;
/// Come to the front; `wparam` 1: and take the keyboard. From the host.
pub const FRONT: u32 = WM_APP + 51;
/// It is time to remind; from the host.
pub const RING: u32 = WM_APP + 52;
/// Come back, after it was thrown away; from the host.
pub const BACK: u32 = WM_APP + 53;

const MARGIN: f32 = 20.0;
/// How far the mouse moves before a press is a drag, in pixels.
const SLACK: i32 = 4;
/// The band around an edge that sizes the note, outside of it and inside.
const EDGE: (f32, f32) = (6.0, 4.0);

const T_SAVE: usize = 1;
/// Saved when nothing was written for so long.
const SAVE_MS: u32 = 400;
const T_BLINK: usize = 2;
/// The caret stops blinking after so many times.
const BLINKS: u32 = 120;
/// The last of a deleted note goes.
const T_GONE: usize = 3;
const GONE_MS: u32 = 10_000;

const M_UNDO: usize = 1;
const M_CUT: usize = 3;
const M_COPY: usize = 4;
const M_PASTE: usize = 5;
const M_ALL: usize = 6;
const M_TOP: usize = 7;
const M_DESKTOP: usize = 8;
const M_NEW: usize = 9;
const M_LIST: usize = 10;
const M_FRONT: usize = 11;
const M_DELETE: usize = 12;
const M_CLOSE: usize = 13;
const M_LARGER: usize = 14;
const M_SMALLER: usize = 15;
const M_REMIND_AT: usize = 16;
const M_REMIND_NOT: usize = 17;
const M_FLAG: usize = 20;
const M_LISTS: usize = 30;
const M_SIDE: usize = 40;
const M_SPACE: usize = 50;
const M_COLOR: usize = 60;
const M_FONT: usize = 80;
const M_SIZE: usize = 100;
const M_OPACITY: usize = 120;
const M_REMIND: usize = 140;
const M_GONE: usize = 200;

const FLAGS: [(u8, &str); 5] = [
    (edit::BOLD, "Bold"),
    (edit::ITALIC, "Italic"),
    (edit::UNDERLINE, "Underlined"),
    (edit::STRIKE, "Struck through"),
    (edit::CAPS, "Capitals"),
];
const LISTS: [(List, &str); 4] = [
    (List::None, "No list"),
    (List::Check(false), "Boxes to tick"),
    (List::Bullet, "Bullets"),
    (List::Number, "Numbers"),
];
const SIDES: [(Side, &str); 3] = [
    (Side::Left, "Left"),
    (Side::Center, "Centered"),
    (Side::Right, "Right"),
];
const SPACES: [&str; 3] = ["Single spaced", "One and a half", "Double spaced"];
const SIZES: [(f32, &str); 4] = [
    (12.0, "Small"),
    (TEXT_SIZE, "Normal"),
    (18.0, "Large"),
    (24.0, "Huge"),
];
/// The most deleted notes the menu offers.
const MOST_GONE: usize = 10;

enum Press {
    Part(Part),
    /// Selecting text.
    Text,
    /// Where on the thumb it was pressed.
    Scroll(f32),
    Move {
        /// From the sheet's corner to the mouse, in pixels.
        grab: (i32, i32),
        from: (i32, i32),
        moved: bool,
    },
    Size {
        /// Which edges: -1 left or top, 1 right or bottom.
        sides: (i32, i32),
        from: (i32, i32),
        was: PxRect,
    },
}

pub struct Sticker {
    shared: Rc<Shared>,
    sheet: Sheet,
    surface: Option<LayeredSurface>,
    /// Its top left corner goes here, whatever its place.
    drop_at: Option<(i32, i32)>,
    /// Take the keyboard when it appears.
    take_focus: bool,
    /// The sheet's top left corner on the screens.
    at: (i32, i32),
    look: Look,
    press: Option<Press>,
    tracking: bool,
    /// On the desktop, but in front to be written on.
    raised: bool,
    /// Where it was put among the windows.
    layered: Option<Layer>,
    /// Where the caret wants to be across, going up and down.
    column: Option<f32>,
    /// When and where a word was selected: a third click selects the paragraph.
    double: Option<(Instant, usize)>,
    unsaved: bool,
    blinks: u32,
    /// The deleted notes its menu offers.
    gone: Vec<u32>,
}

fn item(id: usize, glyph: char, label: &str) -> Entry {
    able(id, glyph, label, true)
}

fn able(id: usize, glyph: char, label: &str, enabled: bool) -> Entry {
    Entry::Rich {
        id,
        glyph,
        picture: None,
        label: label.into(),
        checked: false,
        enabled,
    }
}

fn choice(id: usize, label: &str, checked: bool) -> Entry {
    Entry::Rich {
        id,
        glyph: ' ',
        picture: None,
        label: label.into(),
        checked,
        enabled: true,
    }
}

fn submenu(glyph: char, label: &str, entries: Vec<Entry>) -> Entry {
    Entry::Sub {
        glyph,
        picture: None,
        label: label.into(),
        entries,
    }
}

/// When the menu offers to remind: "In an hour".
fn moments() -> Vec<(String, u64)> {
    let now = store::now();
    let mut v = vec![
        ("In 10 minutes".to_string(), now + 600),
        ("In an hour".to_string(), now + 3600),
    ];
    let evening = when::at(0, 18, 0);
    if evening > now + 600 {
        v.push((format!("This evening, {}", when::words(evening)), evening));
    }
    let morning = when::at(1, 9, 0);
    v.push((format!("Tomorrow, {}", clock_of(morning)), morning));
    v
}

fn clock_of(t: u64) -> String {
    when::local(t).map_or(String::new(), |l| String::from_utf16_lossy(&l.time_short()))
}

/// A note's menu. `gone`: the deleted notes it offers to bring back.
pub fn menu(sheet: &Sheet, fonts: &[&'static str], own: &str, gone: &[&Note]) -> Vec<Entry> {
    let (n, e) = (&sheet.note, &sheet.edit);
    let some = e.has_selection();
    let line = e.line();
    let mut looks: Vec<Entry> = FLAGS
        .iter()
        .enumerate()
        .map(|(i, (f, name))| choice(M_FLAG + i, name, e.has(*f)))
        .collect();
    looks.push(item(M_LARGER, '\u{E8E8}', "Larger"));
    looks.push(item(M_SMALLER, '\u{E8E7}', "Smaller"));
    let same = |l: List| match l {
        List::Check(_) => matches!(line.list, List::Check(_)),
        l => line.list == l,
    };
    let mut lines: Vec<Entry> = LISTS
        .iter()
        .enumerate()
        .map(|(i, (l, name))| choice(M_LISTS + i, name, same(*l)))
        .collect();
    lines.push(Entry::Separator);
    lines.extend(
        SIDES
            .iter()
            .enumerate()
            .map(|(i, (s, name))| choice(M_SIDE + i, name, line.side == *s)),
    );
    lines.push(Entry::Separator);
    lines.extend(
        SPACES
            .iter()
            .enumerate()
            .map(|(i, name)| choice(M_SPACE + i, name, usize::from(line.space) == i)),
    );
    let mut colors: Vec<Entry> = PAPERS
        .iter()
        .enumerate()
        .map(|(i, p)| choice(M_COLOR + i, p.name, i == n.color))
        .collect();
    let font = n.font.as_deref().unwrap_or(own);
    let mut letters: Vec<Entry> = fonts
        .iter()
        .enumerate()
        .map(|(i, f)| choice(M_FONT + i, f, *f == font))
        .collect();
    letters.push(Entry::Separator);
    letters.extend(
        SIZES
            .iter()
            .enumerate()
            .map(|(i, (s, name))| choice(M_SIZE + i, name, *s == n.text_size)),
    );
    let solid = OPACITIES
        .iter()
        .enumerate()
        .map(|(i, o)| choice(M_OPACITY + i, &format!("{o} %"), *o == n.opacity))
        .collect();
    colors.push(Entry::Separator);
    colors.push(submenu('\u{E793}', "Opacity", solid));
    let mut all = vec![
        item(M_LIST, '\u{E8FD}', "List them\u{2026}"),
        item(M_FRONT, '\u{E8A7}', "Bring them to the front"),
        item(M_CLOSE, '\u{E8BB}', "Close Sticky Notes"),
    ];
    if !gone.is_empty() {
        all.push(Entry::Separator);
        all.push(Entry::Header("Deleted notes".into()));
        let gone = gone.iter().take(MOST_GONE).enumerate();
        all.extend(gone.map(|(i, n)| item(M_GONE + i, '\u{E7A7}', &n.title())));
    }
    let mut remind: Vec<Entry> = moments()
        .into_iter()
        .enumerate()
        .map(|(i, (name, _))| item(M_REMIND + i, '\u{EA8F}', &name))
        .collect();
    remind.push(item(M_REMIND_AT, '\u{E823}', "At another time\u{2026}"));
    if let Some(t) = n.remind {
        let label = format!("Not at {} any more", when::words(t));
        remind.push(item(M_REMIND_NOT, '\u{E711}', &label));
    }
    vec![
        able(M_CUT, '\u{E8C6}', "Cut", some),
        able(M_COPY, '\u{E8C8}', "Copy", some),
        item(M_PASTE, '\u{E77F}', "Paste"),
        able(M_ALL, '\u{E8B3}', "Select all", !e.is_empty()),
        able(M_UNDO, '\u{E7A7}', "Undo", e.can_undo()),
        Entry::Separator,
        submenu('\u{E8D2}', "Text", looks),
        submenu('\u{E8FD}', "Lines and lists", lines),
        submenu('\u{E790}', "Color", colors),
        submenu('\u{E8E9}', "Font", letters),
        submenu('\u{EA8F}', "Remind me", remind),
        Entry::Separator,
        choice(M_TOP, "Always on top", n.top),
        choice(M_DESKTOP, "Keep on the desktop", n.desktop),
        Entry::Separator,
        item(M_NEW, '\u{E710}', "New note"),
        submenu('\u{E70B}', "All notes", all),
        Entry::Item {
            id: M_DELETE,
            glyph: '\u{E74D}',
            label: "Delete note".into(),
            danger: true,
        },
    ]
}

impl Sticker {
    pub fn new(shared: Rc<Shared>, note: Note, drop_at: Option<(i32, i32)>, focus: bool) -> Self {
        let mut sheet = Sheet::new(&shared.kit, note);
        sheet.edit.go(usize::MAX, false);
        Self {
            shared,
            sheet,
            surface: None,
            drop_at,
            take_focus: focus,
            at: (0, 0),
            look: Look {
                caret: true,
                ..Default::default()
            },
            press: None,
            tracking: false,
            raised: false,
            layered: None,
            column: None,
            double: None,
            unsaved: false,
            blinks: 0,
            gone: Vec::new(),
        }
    }

    fn id(&self) -> u32 {
        self.sheet.note.id
    }

    fn tell_host(&self, msg: u32) {
        if let Some(h) = self.shared.host.get() {
            h.post(msg, self.id() as usize, 0);
        }
    }

    // --- Where it is ------------------------------------------------------------------------

    fn margin(win: Win) -> i32 {
        dpi::to_px(MARGIN, win.dpi())
    }

    fn pixels(win: Win) -> Pixels {
        Pixels(win.dpi() as f32 / 96.0)
    }

    fn size_px(&self, win: Win) -> (i32, i32) {
        let (w, h) = self.sheet.size();
        (dpi::to_px(w, win.dpi()), dpi::to_px(h, win.dpi()))
    }

    /// Where the sheet is, in pixels.
    fn body(&self, win: Win) -> PxRect {
        place::rect_at(self.at, self.size_px(win))
    }

    fn window_rect(&self, win: Win) -> PxRect {
        let (b, m) = (self.body(win), Self::margin(win));
        PxRect {
            left: b.left - m,
            top: b.top - m,
            right: b.right + m,
            bottom: b.bottom + m,
        }
    }

    /// Other notes' places.
    fn others(&self) -> Vec<PxRect> {
        let bodies = self.shared.bodies.borrow();
        bodies
            .iter()
            .filter(|(id, _)| **id != self.id())
            .map(|(_, r)| *r)
            .collect()
    }

    fn start(&mut self, win: Win) {
        let screens = place::screens();
        let Some(main) = screens.first() else {
            eprintln!("no display for a note");
            return;
        };
        // On its display first, so that the window knows that display's DPI.
        let near = match (self.drop_at, &self.sheet.note.place) {
            (Some(p), _) => p,
            (None, Some(p)) => p.resolve((0, 0), &screens).unwrap_or((0, 0)),
            (None, None) => (main.work.left, main.work.top),
        };
        win.set_rect_px(near.0, near.1, near.0 + 1, near.1 + 1);
        let size = self.size_px(win);
        let fresh = self.sheet.note.place.is_none() || self.drop_at.is_some();
        self.at = match (self.drop_at.take(), &self.sheet.note.place) {
            (Some(at), _) => at,
            (None, Some(p)) => p.resolve(size, &screens).unwrap_or(near),
            (None, None) => place::free(size, main, &self.others()),
        };
        self.settle(win);
        if fresh {
            self.keep_place(win);
        }
        self.render(win);
        self.put_in_layer(win);
        win.set_visible(!self.shared.hidden);
        if self.take_focus {
            self.come(win, true);
        }
    }

    /// To the front, with the keyboard or without.
    fn come(&mut self, win: Win, focus: bool) {
        if self.shared.hidden || std::env::var_os("CROWSHELL_TEST_MONITOR").is_some() {
            return;
        }
        if focus {
            // The messages of it come while this one is being handled.
            if win.show_and_activate() {
                self.raise(win, true);
                self.set_focus(win, true);
            }
        } else if !self.sheet.note.desktop {
            win.set_layer(self.layer());
        }
    }

    /// Notes where it is, for others to keep away from.
    fn settle(&self, win: Win) {
        let mut bodies = self.shared.bodies.borrow_mut();
        bodies.insert(self.id(), self.body(win));
    }

    fn keep_place(&mut self, win: Win) {
        if let Some(p) = Place::of(self.body(win), &place::screens()) {
            self.sheet.note.place = Some(p);
            self.keep(win);
        }
    }

    /// Goes back to its place, after the displays changed.
    fn go_back(&mut self, win: Win) {
        let Some(p) = &self.sheet.note.place else {
            return;
        };
        let screens = place::screens();
        let Some(near) = p.resolve((0, 0), &screens) else {
            return;
        };
        if place::screen_at(&screens, near.0, near.1)
            != place::screen_at(&screens, self.at.0, self.at.1)
        {
            win.set_rect_px(near.0, near.1, near.0 + 1, near.1 + 1);
        }
        if let Some(at) = p.resolve(self.size_px(win), &screens) {
            self.at = at;
        }
        self.settle(win);
        self.render(win);
    }

    fn layer(&self) -> Layer {
        let n = &self.sheet.note;
        if n.top || self.sheet.bar == Bar::Reminder {
            Layer::Topmost
        } else if n.desktop && !self.raised {
            Layer::Desktop
        } else {
            Layer::Front
        }
    }

    /// One on the desktop comes to the front to be written on, and goes back.
    fn raise(&mut self, win: Win, on: bool) {
        self.raised = on;
        self.put_in_layer(win);
    }

    fn put_in_layer(&mut self, win: Win) {
        let to = self.layer();
        match (self.layered.replace(to), to) {
            (Some(from), to) if from == to => {}
            // In front, but no longer of everything.
            (Some(Layer::Topmost), Layer::Front) => otherwin::set_on_top(win.hwnd(), false),
            _ => win.set_layer(to),
        }
    }

    // --- Drawing ----------------------------------------------------------------------------

    /// Draws all of it, or only a part (DIPs on the sheet).
    fn draw(&mut self, win: Win, part: Option<Rect>) {
        let rect = self.window_rect(win);
        let d = win.dpi();
        let off = dpi::to_dips(Self::margin(win), d);
        let mut surface = self
            .surface
            .take()
            .unwrap_or_else(|| LayeredSurface::seldom(win));
        let alpha = if self.look.over || self.look.focus {
            255
        } else {
            (u32::from(self.sheet.note.opacity) * 255 / 100) as u8
        };
        surface.set_presentation(alpha, 0);
        self.look.failed = self.shared.store.borrow().failed();
        let (sheet, look, kit) = (&self.sheet, self.look, &self.shared.kit);
        let px = Self::pixels(win);
        let paint = |c: &mut crow_render::Canvas<'_>| {
            c.set_origin(off, off);
            sheet.draw(c, kit, look, px);
            c.set_origin(0.0, 0.0);
        };
        let mut part = part.map(|p| p.offset(off, off));
        for _ in 0..3 {
            let r = match part.take() {
                Some(p) => surface.draw_part(rect, d, p, paint),
                None => surface.draw(&kit.r, rect, d, paint),
            };
            match r {
                Ok(Frame::DeviceLost) => continue,
                Ok(_) => break,
                Err(e) => {
                    eprintln!("note not drawn: {e}");
                    break;
                }
            }
        }
        if self.shared.trace {
            eprintln!("note {}: frame {}", self.id(), surface.frames());
        }
        self.surface = Some(surface);
    }

    fn render(&mut self, win: Win) {
        self.draw(win, None);
    }

    /// The caret shows, and blinks from now on.
    fn wake_caret(&mut self, win: Win) {
        self.look.caret = true;
        self.blinks = 0;
        if !self.look.focus {
            return;
        }
        match input::caret_blink() {
            Some(ms) => win.set_timer(T_BLINK, ms),
            None => win.kill_timer(T_BLINK),
        }
        // Input methods open there.
        let (r, m) = (self.sheet.caret(), Self::margin(win));
        let d = win.dpi();
        ime::place(win, m + dpi::to_px(r.x, d), m + dpi::to_px(r.y, d));
    }

    fn blink(&mut self, win: Win) {
        self.blinks += 1;
        self.look.caret = !self.look.caret;
        if self.blinks >= BLINKS || !self.look.focus {
            self.look.caret = true;
            win.kill_timer(T_BLINK);
        }
        match self.sheet.bar {
            Bar::None => {
                let r = self.sheet.caret_rect(Self::pixels(win));
                self.draw(win, Some(r.inset(-1.0, -1.0)));
            }
            Bar::Time(..) => self.render(win),
            _ => {}
        }
    }

    // --- Writing ----------------------------------------------------------------------------

    /// What is written changed.
    fn changed(&mut self, win: Win) {
        self.unsaved = true;
        win.set_timer(T_SAVE, SAVE_MS);
        self.column = None;
        self.sheet.lay(&self.shared.kit, true);
        self.wake_caret(win);
        self.render(win);
    }

    /// The caret moved, or what is selected.
    fn moved(&mut self, win: Win) {
        self.sheet.show_caret();
        self.wake_caret(win);
        self.render(win);
    }

    /// Saves it, if anything is new.
    fn keep(&mut self, win: Win) {
        win.kill_timer(T_SAVE);
        if self.sheet.bar == Bar::Gone {
            return;
        }
        if std::mem::take(&mut self.unsaved) {
            let s = &mut self.sheet;
            s.note.text = s.edit.text();
            s.note.looks = s.edit.looks_text();
            s.note.lines = s.edit.lines_text();
            s.note.changed = store::now();
        }
        self.shared.store.borrow_mut().update(&self.sheet.note);
        let failed = self.shared.store.borrow().failed();
        if failed {
            self.unsaved = true; // at the next chance
        }
        if failed != self.look.failed {
            self.render(win);
        }
        host::tell_list();
    }

    fn set_bar(&mut self, win: Win, bar: Bar) {
        let was = self.sheet.size();
        self.sheet.set_bar(&self.shared.kit, bar);
        self.put_in_layer(win);
        if self.sheet.size() != was {
            self.settle(win);
        }
        self.wake_caret(win);
        self.render(win);
    }

    fn copy(&self, win: Win) -> bool {
        let Some(p) = self.sheet.edit.selected() else {
            return false;
        };
        let r = clipboard::set_text(win, &p.as_text().replace('\n', "\r\n"));
        match r {
            Ok(()) => {
                *self.shared.clip.borrow_mut() = Some(p);
                true
            }
            Err(e) => {
                eprintln!("not copied: {e}");
                false
            }
        }
    }

    fn cut(&mut self, win: Win) {
        if self.copy(win) {
            self.sheet.edit.delete(true, Reach::Character);
            self.changed(win);
        }
    }

    fn paste(&mut self, win: Win) {
        let Some(text) = clipboard::get_text(win) else {
            return;
        };
        {
            let clip = self.shared.clip.borrow();
            match clip.as_ref() {
                // Copied from a note: with its looks.
                Some(p) if p.as_text() == text.replace("\r\n", "\n") => {
                    self.sheet.edit.insert_piece(p)
                }
                _ => self.sheet.edit.insert(&text),
            }
        }
        self.changed(win);
    }

    /// Asks whether to throw it away, or does it when there is nothing to lose.
    fn ask(&mut self, win: Win) {
        if self.sheet.edit.is_blank() {
            self.throw_away(win);
        } else if self.sheet.bar == Bar::Delete {
            self.set_bar(win, Bar::None);
        } else {
            self.set_bar(win, Bar::Delete);
        }
    }

    fn throw_away(&mut self, win: Win) {
        self.keep(win);
        self.shared.store.borrow_mut().bury(self.id());
        self.tell_host(host::ARM);
        let blank = self.sheet.edit.is_blank();
        self.look.hot = None;
        self.set_bar(win, Bar::Gone);
        if blank {
            self.tell_host(host::CLOSED);
        } else {
            win.set_timer(T_GONE, GONE_MS);
        }
        host::tell_list();
    }

    /// Brings it back after it was thrown away.
    fn take_back(&mut self, win: Win) {
        if self.sheet.bar != Bar::Gone {
            return;
        }
        win.kill_timer(T_GONE);
        if self.shared.store.borrow_mut().dig(self.id()) {
            self.set_bar(win, Bar::None);
            // Its reminder comes back with it.
            self.keep(win);
            self.tell_host(host::ARM);
        }
    }

    fn remind(&mut self, win: Win, t: Option<u64>) {
        self.sheet.note.remind = t;
        if matches!(self.sheet.bar, Bar::Time(..) | Bar::Reminder) {
            self.set_bar(win, Bar::None);
        }
        self.keep(win);
        self.tell_host(host::ARM);
        self.render(win);
    }

    fn ring(&mut self, win: Win) {
        if self.sheet.bar == Bar::Gone {
            return;
        }
        self.sheet.note.remind = None;
        self.keep(win);
        self.set_bar(win, Bar::Reminder);
    }

    fn set_desktop(&mut self, win: Win, on: bool) {
        self.sheet.note.desktop = on;
        self.keep(win);
        // It needs a window of another kind.
        self.tell_host(host::AGAIN);
    }

    fn click(&mut self, win: Win, part: Part) {
        match (part, self.sheet.bar.clone()) {
            (Part::Another, _) => self.tell_host(host::ANOTHER),
            (Part::Away, _) => self.ask(win),
            (Part::Undo, _) => self.take_back(win),
            (Part::Yes, Bar::Delete) => self.throw_away(win),
            (Part::Yes, Bar::Time(typed, _)) => self.remind_at(win, &typed),
            (Part::Yes, _) => self.set_bar(win, Bar::None),
            (Part::No, Bar::Reminder) => self.remind(win, Some(store::now() + 600)),
            (Part::No, _) => self.set_bar(win, Bar::None),
            (Part::Tick(i), _) => {
                self.sheet.edit.tick(i);
                self.changed(win);
            }
            (Part::Scroll, _) => {}
        }
    }

    fn remind_at(&mut self, win: Win, typed: &str) {
        match when::read(typed) {
            Some((h, m)) => self.remind(win, Some(when::next(h, m))),
            // Not a time: all of it is to be typed over.
            None => self.set_bar(win, Bar::Time(typed.into(), true)),
        }
    }

    /// A key while it asks for a time.
    fn time_key(&mut self, win: Win, vk: u16) -> bool {
        let Bar::Time(typed, all) = &self.sheet.bar else {
            return false;
        };
        let (mut typed, all) = (typed.clone(), *all);
        match vk {
            v if v == VK_RETURN.0 => {
                self.remind_at(win, &typed);
                return true;
            }
            v if v == VK_UP.0 || v == VK_DOWN.0 => {
                let by = if v == VK_UP.0 { 5 } else { -5 };
                typed = when::moved(&typed, by).unwrap_or(typed);
                self.set_bar(win, Bar::Time(typed, true));
            }
            v if v == VK_BACK.0 => {
                if all {
                    typed.clear();
                } else {
                    typed.pop();
                }
                self.set_bar(win, Bar::Time(typed, false));
            }
            _ => return false,
        }
        true
    }

    fn key(&mut self, win: Win, vk: u16) -> bool {
        // Both together are AltGr, which types.
        let ctrl = key_down(VK_CONTROL) && !key_down(VK_MENU);
        let shift = key_down(VK_SHIFT);
        if self.sheet.bar == Bar::Gone {
            if ctrl && vk == 0x5A {
                self.take_back(win);
            }
            return true;
        }
        if self.time_key(win, vk) {
            return true;
        }
        if self.sheet.bar == Bar::Delete && vk == VK_RETURN.0 {
            self.throw_away(win);
            return true;
        }
        if vk == VK_ESCAPE.0 {
            if self.sheet.bar != Bar::None {
                self.set_bar(win, Bar::None);
            }
            return true;
        }
        let reach = if ctrl { Reach::Word } else { Reach::Character };
        if ![VK_UP, VK_DOWN, VK_PRIOR, VK_NEXT]
            .iter()
            .any(|k| k.0 == vk)
        {
            self.column = None;
        }
        let page = self.sheet.page();
        let e = &mut self.sheet.edit;
        match vk {
            v if v == VK_LEFT.0 => e.left(reach, shift),
            v if v == VK_RIGHT.0 => e.right(reach, shift),
            v if v == VK_UP.0 => self.go_lines(-1.0, shift),
            v if v == VK_DOWN.0 => self.go_lines(1.0, shift),
            v if v == VK_PRIOR.0 => self.go_lines(-page, shift),
            v if v == VK_NEXT.0 => self.go_lines(page, shift),
            v if v == VK_HOME.0 || v == VK_END.0 => {
                let (from, to) = match ctrl {
                    true => (0, usize::MAX),
                    false => self.sheet.line_ends(),
                };
                let to = if v == VK_HOME.0 { from } else { to };
                self.sheet.edit.go(to, shift);
            }
            v if v == VK_BACK.0 => {
                if e.delete(true, reach) {
                    self.changed(win);
                }
                return true;
            }
            v if v == VK_DELETE.0 && shift && !ctrl => {
                self.cut(win);
                return true;
            }
            v if v == VK_DELETE.0 => {
                if e.delete(false, reach) {
                    self.changed(win);
                }
                return true;
            }
            v if v == VK_INSERT.0 && shift && !ctrl => {
                self.paste(win);
                return true;
            }
            v if v == VK_INSERT.0 && ctrl => {
                self.copy(win);
                return true;
            }
            0x5D => {
                // The menu key.
                let r = self.sheet.caret();
                let (d, m) = (win.dpi(), Self::margin(win));
                let (x, y) = (m + dpi::to_px(r.x, d), m + dpi::to_px(r.bottom(), d));
                self.open_menu(win, win.client_to_screen(x, y));
                return true;
            }
            _ if ctrl => return self.shortcut(win, vk, shift),
            _ => return false,
        }
        self.moved(win);
        true
    }

    /// Ctrl and a key: Windows 7's, and the usual ones.
    fn shortcut(&mut self, win: Win, vk: u16, shift: bool) -> bool {
        const LARGER: u16 = 0xBE; // > on most keyboards
        const SMALLER: u16 = 0xBC;
        const ANGLES: u16 = 0xE2; // < and > on others
        let e = &mut self.sheet.edit;
        let text = match (vk, shift) {
            (0x41, false) => {
                e.select_all(); // A
                self.look.caret = true;
                self.render(win);
                return true;
            }
            (0x43, false) => {
                self.copy(win);
                return true;
            }
            (0x58, false) => {
                self.cut(win);
                return true;
            }
            (0x56, _) => {
                self.paste(win);
                return true;
            }
            (0x4E, false) => {
                self.tell_host(host::ANOTHER); // N
                return true;
            }
            (0x44, false) => {
                self.ask(win); // D
                return true;
            }
            (0x5A, false) => e.undo(),
            (0x59, false) | (0x5A, true) => e.redo(),
            (0x42, false) => e.toggle(edit::BOLD),
            (0x49, false) => e.toggle(edit::ITALIC),
            (0x55, false) => e.toggle(edit::UNDERLINE),
            (0x54, false) => e.toggle(edit::STRIKE),
            (0x41, true) => e.toggle(edit::CAPS),
            (LARGER, true) | (ANGLES, true) => e.grow(1),
            (SMALLER, true) | (ANGLES, false) => e.grow(-1),
            (0x4C, true) => {
                let next = e.line().list.next(); // L
                e.set_list(next);
                true
            }
            (0x43, true) => {
                let on = !matches!(e.line().list, List::Check(_)); // C
                e.set_list(if on { List::Check(false) } else { List::None });
                true
            }
            (0x4C, false) => side(e, Side::Left),
            (0x45, false) => side(e, Side::Center),
            (0x52, false) => side(e, Side::Right),
            (0x31, false) => space(e, 0),
            (0x32, false) => space(e, 2),
            (0x35, false) => space(e, 1),
            (v, false) if v == VK_RETURN.0 => {
                let line = e.line_of(e.caret());
                e.tick(line);
                true
            }
            _ => return false,
        };
        // Otherwise it is how what is typed next looks.
        if text {
            self.changed(win);
        }
        true
    }

    fn go_lines(&mut self, lines: f32, extend: bool) {
        let (to, column) = self.sheet.lines_away(lines, self.column);
        self.column = Some(column);
        self.sheet.edit.go(to, extend);
    }

    fn char(&mut self, win: Win, unit: u16) {
        match &self.sheet.bar {
            Bar::Gone => return,
            Bar::Time(typed, all) => {
                let c = char::from_u32(u32::from(unit)).filter(|c| !c.is_control());
                if let Some(c) = c {
                    let mut t = if *all { String::new() } else { typed.clone() };
                    if t.len() < 8 {
                        t.push(c);
                    }
                    self.set_bar(win, Bar::Time(t, false));
                }
                return;
            }
            Bar::Delete if unit >= 32 => self.set_bar(win, Bar::None),
            Bar::Delete => return,
            Bar::None | Bar::Reminder => {}
        }
        // Ctrl+I is a tab too, Ctrl+M an Enter.
        if unit < 32 && key_down(VK_CONTROL) && !key_down(VK_MENU) {
            return;
        }
        let unit = match unit {
            13 => 10,
            9 => 9,
            0..32 | 127 => return,
            u => u,
        };
        self.sheet.edit.write(unit);
        self.changed(win);
    }

    fn set_focus(&mut self, win: Win, on: bool) {
        if self.look.focus == on {
            return;
        }
        self.look.focus = on;
        if on {
            self.look.marked = false;
            self.wake_caret(win);
            self.tell_host(host::FOCUSED);
        } else {
            win.kill_timer(T_BLINK);
            if self.unsaved {
                self.tell_host(host::COLORED); // another picture of it
            }
            self.keep(win);
        }
        self.render(win);
    }

    // --- The mouse --------------------------------------------------------------------------

    /// A point of the window, in DIPs on the sheet.
    fn point(win: Win, (x, y): (i32, i32)) -> (f32, f32) {
        let (d, m) = (win.dpi(), Self::margin(win));
        (dpi::to_dips(x - m, d), dpi::to_dips(y - m, d))
    }

    fn inside(&self, (x, y): (f32, f32)) -> bool {
        let (w, h) = self.sheet.size();
        Rect::new(0.0, 0.0, w, h).contains(x, y)
    }

    /// The edges at a point that size the note.
    fn sides(&self, (x, y): (f32, f32)) -> Option<(i32, i32)> {
        const CORNER: f32 = 14.0;
        if self.sheet.bar == Bar::Gone {
            return None;
        }
        let (w, h) = self.sheet.size();
        let side = |v: f32, len: f32, reach: f32| i32::from(v > len - reach) - i32::from(v < reach);
        if x < -EDGE.0 || y < -EDGE.0 || x > w + EDGE.0 || y > h + EDGE.0 {
            return None;
        }
        let (sx, sy) = (side(x, w, EDGE.1), side(y, h, EDGE.1));
        match (sx, sy) {
            (0, 0) => {
                // The grip.
                let grip = self.sheet.bar == Bar::None && x > w - CORNER && y > h - CORNER;
                grip.then_some((1, 1))
            }
            (0, sy) => Some((side(x, w, CORNER), sy)),
            (sx, 0) => Some((sx, side(y, h, CORNER))),
            both => Some(both),
        }
    }

    fn hit(&self, p: (f32, f32)) -> Option<Part> {
        if self.inside(p) && self.sides(p).is_none() {
            self.sheet.hit(p.0, p.1)
        } else {
            None
        }
    }

    fn pointer(&self, p: (f32, f32)) -> Cursor {
        if let Some(sides) = self.sides(p) {
            return match sides {
                (0, _) => Cursor::Vertical,
                (_, 0) => Cursor::Horizontal,
                (x, y) if x == y => Cursor::Falling,
                _ => Cursor::Rising,
            };
        }
        match self.sheet.hit(p.0, p.1) {
            Some(Part::Tick(_)) => Cursor::Hand,
            Some(_) => Cursor::Arrow,
            None if self.sheet.on_strip(p.1) => Cursor::Arrow,
            None if key_down(VK_CONTROL) && self.sheet.link_at(p.0, p.1).is_some() => Cursor::Hand,
            None if p.1 < self.sheet.text_rect().bottom() => Cursor::Text,
            None => Cursor::Arrow,
        }
    }

    fn mouse_moved(&mut self, win: Win, at: (i32, i32)) {
        if !self.tracking {
            self.tracking = true;
            win.track_mouse_leave();
        }
        let p = Self::point(win, at);
        match &mut self.press {
            Some(Press::Move { grab, from, moved }) => {
                let Some((x, y)) = monitor::cursor() else {
                    return;
                };
                if !*moved && (x - from.0).abs().max((y - from.1).abs()) < SLACK {
                    return;
                }
                *moved = true;
                let to = (x - grab.0, y - grab.1);
                self.move_to(win, to);
                return;
            }
            Some(Press::Size { sides, from, was }) => {
                let (sides, from, was) = (*sides, *from, *was);
                if let Some((x, y)) = monitor::cursor() {
                    self.size_to(win, sides, was, (x - from.0, y - from.1));
                }
                return;
            }
            Some(Press::Text) => {
                let to = self.sheet.at(p.0, p.1);
                if to != self.sheet.edit.caret() {
                    self.sheet.edit.go(to, true);
                    self.moved(win);
                }
                return;
            }
            Some(Press::Scroll(grab)) => {
                let y = p.1 - *grab;
                if self.sheet.drag_thumb(y) {
                    self.render(win);
                }
                return;
            }
            Some(Press::Part(_)) | None => {}
        }
        let over = self.inside(p) || self.sides(p).is_some();
        let look = Look {
            over,
            hot: self.hit(p),
            ..self.look
        };
        if look != self.look {
            self.look = look;
            self.render(win);
        }
    }

    fn move_to(&mut self, win: Win, to: (i32, i32)) {
        let at = place::rect_at(to, self.size_px(win));
        // Alt: exactly there.
        self.at = if key_down(VK_MENU) {
            to
        } else {
            place::snap(at, &place::screens(), &self.others())
        };
        let before = win.dpi();
        let r = self.window_rect(win);
        win.set_rect_px(r.left, r.top, r.right, r.bottom);
        if win.dpi() != before {
            self.render(win); // on a display with another scale
        }
    }

    /// An edge or a corner was dragged by some pixels from where the note was.
    fn size_to(&mut self, win: Win, sides: (i32, i32), was: PxRect, by: (i32, i32)) {
        let d = win.dpi();
        let least = (dpi::to_px(MIN.0, d), dpi::to_px(MIN.1, d));
        let w = (was.width() + sides.0 * by.0).max(least.0);
        let h = (was.height() + sides.1 * by.1).max(least.1);
        let size = (dpi::to_dips(w, d), dpi::to_dips(h, d));
        self.sheet.resize(&self.shared.kit, size);
        let (w, h) = self.size_px(win);
        // The opposite edge stays.
        self.at = (
            if sides.0 < 0 { was.right - w } else { was.left },
            if sides.1 < 0 { was.bottom - h } else { was.top },
        );
        self.render(win);
    }

    fn pressed(&mut self, win: Win, at: (i32, i32)) {
        let p = Self::point(win, at);
        let Some(from) = monitor::cursor() else {
            return;
        };
        let press = if let Some(sides) = self.sides(p) {
            Press::Size {
                sides,
                from,
                was: self.body(win),
            }
        } else if !self.inside(p) {
            return;
        } else if let Some(part) = self.sheet.hit(p.0, p.1) {
            match (part, self.sheet.thumb()) {
                (Part::Scroll, Some(t)) => Press::Scroll(p.1 - t.y),
                _ => Press::Part(part),
            }
        } else if self.sheet.on_strip(p.1) {
            Press::Move {
                grab: (from.0 - self.at.0, from.1 - self.at.1),
                from,
                moved: false,
            }
        } else if p.1 > self.sheet.text_rect().bottom() && self.sheet.bar != Bar::None {
            return;
        } else {
            if key_down(VK_CONTROL)
                && let Some(link) = self.sheet.link_at(p.0, p.1)
            {
                let link = match link.to_ascii_lowercase().starts_with("www.") {
                    true => format!("https://{link}"),
                    false => link,
                };
                if let Err(e) = crow_win32::shell::open(&link) {
                    eprintln!("{link} not opened: {e}");
                }
                return;
            }
            self.column = None;
            let to = self.sheet.at(p.0, p.1);
            // The third click in a row.
            let third = self
                .double
                .take()
                .is_some_and(|(t, i)| t.elapsed().as_millis() < 500 && i.abs_diff(to) <= 1);
            if third {
                self.sheet.edit.select_line(to);
            } else {
                self.sheet.edit.go(to, key_down(VK_SHIFT));
            }
            if self.sheet.bar == Bar::Delete || matches!(self.sheet.bar, Bar::Time(..)) {
                self.set_bar(win, Bar::None);
            }
            self.moved(win);
            if third {
                return;
            }
            Press::Text
        };
        self.press = Some(press);
        win.set_capture();
    }

    fn double_pressed(&mut self, win: Win, at: (i32, i32)) {
        let p = Self::point(win, at);
        let text = self.inside(p)
            && self.sides(p).is_none()
            && self.sheet.hit(p.0, p.1).is_none()
            && !self.sheet.on_strip(p.1)
            && p.1 < self.sheet.text_rect().bottom();
        if !text {
            return self.pressed(win, at);
        }
        let to = self.sheet.at(p.0, p.1);
        self.sheet.edit.select_word(to);
        self.double = Some((Instant::now(), to));
        self.moved(win);
    }

    fn released(&mut self, win: Win, at: (i32, i32)) {
        let Some(press) = self.press.take() else {
            return;
        };
        win.release_capture();
        let p = Self::point(win, at);
        match press {
            Press::Part(part) => {
                if self.hit(p) == Some(part) {
                    self.click(win, part);
                }
            }
            Press::Move { moved: true, .. } | Press::Size { .. } => {
                self.settle(win);
                self.keep_place(win);
                self.render(win);
            }
            Press::Move { .. } | Press::Text | Press::Scroll(_) => {}
        }
    }

    // --- The menu ---------------------------------------------------------------------------

    fn open_menu(&mut self, win: Win, at: (i32, i32)) {
        if self.sheet.bar == Bar::Gone || self.shared.hidden {
            return;
        }
        let entries = {
            let store = self.shared.store.borrow();
            let gone = store.deleted();
            self.gone = gone.iter().map(|n| n.id).collect();
            let kit = &self.shared.kit;
            menu(&self.sheet, kit.fonts(), kit.font(), &gone)
        };
        if let Some((menu, mailbox)) = self.shared.menu() {
            self.look.marked = true;
            *mailbox.borrow_mut() = Some(menu::Request {
                entries,
                at,
                placement: Placement::AtCursor,
                reply_to: win,
            });
            menu.post(menu::SHOW, 0, 0);
        }
    }

    fn picked(&mut self, win: Win, id: usize) {
        if self.sheet.bar == Bar::Gone {
            return;
        }
        // The menu had the keyboard.
        if !self.shared.hidden {
            win.hwnd().activate();
        }
        let of = |base: usize, n: usize| id.checked_sub(base).filter(|i| *i < n);
        let e = &mut self.sheet.edit;
        let text = match id {
            M_UNDO => e.undo(),
            M_LARGER => e.grow(1),
            M_SMALLER => e.grow(-1),
            M_CUT => return self.cut(win),
            M_PASTE => return self.paste(win),
            M_COPY => {
                self.copy(win);
                return;
            }
            M_ALL => {
                e.select_all();
                return self.render(win);
            }
            M_DELETE => return self.ask(win),
            M_NEW => return self.tell_host(host::ANOTHER),
            M_LIST => return host::open_list(),
            M_FRONT => return self.tell_host(host::RAISE),
            M_CLOSE => return self.tell_host(host::END),
            M_TOP => {
                self.sheet.note.top = !self.sheet.note.top;
                self.keep(win);
                return self.put_in_layer(win);
            }
            M_DESKTOP => {
                let on = !self.sheet.note.desktop;
                return self.set_desktop(win, on);
            }
            M_REMIND_AT => return self.set_bar(win, Bar::Time(when::suggestion(), true)),
            M_REMIND_NOT => return self.remind(win, None),
            _ => {
                if let Some(i) = of(M_FLAG, FLAGS.len()) {
                    e.toggle(FLAGS[i].0)
                } else if let Some(i) = of(M_LISTS, LISTS.len()) {
                    e.set_list(LISTS[i].0);
                    true
                } else if let Some(i) = of(M_SIDE, SIDES.len()) {
                    side(e, SIDES[i].0)
                } else if let Some(i) = of(M_SPACE, SPACES.len()) {
                    space(e, i as u8)
                } else {
                    return self.picked_look(win, id);
                }
            }
        };
        if text {
            self.changed(win);
        }
    }

    fn picked_look(&mut self, win: Win, id: usize) {
        let of = |base: usize, n: usize| id.checked_sub(base).filter(|i| *i < n);
        let fonts = self.shared.kit.fonts();
        let n = &mut self.sheet.note;
        if let Some(i) = of(M_COLOR, PAPERS.len()) {
            n.color = i;
            self.tell_host(host::COLORED);
        } else if let Some(i) = of(M_FONT, fonts.len()) {
            n.font = Some(fonts[i].into());
        } else if let Some(i) = of(M_SIZE, SIZES.len()) {
            n.text_size = SIZES[i].0;
        } else if let Some(i) = of(M_OPACITY, OPACITIES.len()) {
            n.opacity = OPACITIES[i];
        } else if let Some(i) = of(M_REMIND, moments().len()) {
            let t = moments()[i].1;
            return self.remind(win, Some(t));
        } else if let Some(i) = of(M_GONE, self.gone.len().min(MOST_GONE)) {
            if let Some(h) = self.shared.host.get() {
                h.post(host::RESTORE, self.gone[i] as usize, 0);
            }
            return;
        }
        self.sheet.lay(&self.shared.kit, true);
        self.keep(win);
        self.render(win);
    }
}

fn side(e: &mut Edit, side: Side) -> bool {
    e.set_side(side);
    true
}

fn space(e: &mut Edit, space: u8) -> bool {
    e.set_space(space);
    true
}

impl WindowHandler for Sticker {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        /// `WM_SETTINGCHANGE` for a new work area (`SPI_SETWORKAREA`).
        const WORK_AREA: usize = 0x2F;
        match m.id {
            WM_CREATE => win.post(START, 0, 0),
            START => self.start(win),
            FRONT => {
                let focus = m.wparam != 0;
                self.come(win, focus);
            }
            RING => self.ring(win),
            BACK => self.take_back(win),
            WM_PAINT => win.paint(|| ()),
            WM_ERASEBKGND => return Some(1),
            WM_MOUSEMOVE => self.mouse_moved(win, m.point()),
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.press.is_none() && self.look.over {
                    self.look.over = false;
                    self.look.hot = None;
                    self.render(win);
                }
            }
            WM_TIMER => match m.wparam {
                T_SAVE => self.keep(win),
                T_BLINK => self.blink(win),
                T_GONE => {
                    win.kill_timer(T_GONE);
                    self.tell_host(host::CLOSED);
                }
                _ => {}
            },
            WM_LBUTTONDOWN => self.pressed(win, m.point()),
            WM_LBUTTONUP => self.released(win, m.point()),
            WM_LBUTTONDBLCLK => self.double_pressed(win, m.point()),
            WM_CAPTURECHANGED => {
                if matches!(
                    self.press.take(),
                    Some(Press::Move { moved: true, .. } | Press::Size { .. })
                ) {
                    self.settle(win);
                    self.keep_place(win);
                }
            }
            WM_RBUTTONDOWN => {
                // Where nothing is selected, the caret goes there.
                let p = Self::point(win, m.point());
                let (a, b) = self.sheet.edit.selection();
                let to = self.sheet.at(p.0, p.1);
                if self.sheet.text_rect().contains(p.0, p.1) && !(a..b).contains(&to) {
                    self.sheet.edit.go(to, false);
                    self.moved(win);
                }
            }
            WM_RBUTTONUP => {
                let (x, y) = m.point();
                if self.inside(Self::point(win, (x, y))) {
                    self.open_menu(win, win.client_to_screen(x, y));
                }
            }
            menu::PICKED => self.picked(win, m.wparam),
            WM_MOUSEWHEEL => {
                let n = m.wheel_delta() as f32 / 120.0;
                if key_down(VK_CONTROL) && self.sheet.bar != Bar::Gone {
                    let size = self.sheet.note.text_size + n.signum();
                    self.sheet.set_text_size(&self.shared.kit, size);
                    win.set_timer(T_SAVE, SAVE_MS);
                    self.render(win);
                } else if self.sheet.scroll_by(-crow_win32::wheel::by(
                    n,
                    self.sheet.note.text_size * 4.5,
                    self.sheet.size().1 - 50.0,
                )) {
                    self.render(win);
                }
            }
            WM_SETCURSOR => {
                if !m.over_client() {
                    return None;
                }
                let at = monitor::cursor().map(|(x, y)| win.screen_to_client(x, y));
                let p = at.map(|at| Self::point(win, at));
                cursor::set(p.map_or(Cursor::Arrow, |p| self.pointer(p)));
                return Some(1);
            }
            WM_KEYDOWN => return self.key(win, m.vkey()).then_some(0),
            // Shift+F10 is the menu key too.
            WM_SYSKEYDOWN if m.vkey() == VK_F10.0 && key_down(VK_SHIFT) => {
                return self.key(win, VK_APPS.0).then_some(0);
            }
            WM_CHAR => self.char(win, m.wparam as u16),
            WM_ACTIVATE => {
                let on = (m.wparam & 0xFFFF) as u32 != WA_INACTIVE;
                self.raise(win, on);
                return None;
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                self.set_focus(win, m.id == WM_SETFOCUS);
                return None;
            }
            WM_DPICHANGED => {
                if self.press.is_none() {
                    self.go_back(win);
                }
            }
            WM_DISPLAYCHANGE => self.go_back(win),
            WM_SETTINGCHANGE if m.wparam == WORK_AREA => self.go_back(win),
            WM_ENDSESSION => self.keep(win),
            // Alt+F4: all of them are put away. One of the desktop's stays.
            WM_CLOSE => {
                if !self.sheet.note.desktop {
                    self.tell_host(host::END);
                }
            }
            WM_DESTROY => {
                // What was written last is kept.
                self.keep(win);
                self.shared.bodies.borrow_mut().remove(&self.id());
                self.surface = None;
            }
            _ => return None,
        }
        Some(0)
    }
}
