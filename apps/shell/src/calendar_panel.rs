//! The calendar behind the dock's date card (replaces Windows' clock flyout and notification
//! center): today's date in full, a month grid in the user's language and first day of the
//! week, previous and next month, and a link to the date and time settings; above it, the
//! notifications ([`crate::notes`]).
//!
//! Windows tells only packaged apps that notifications changed, so the panel watches the
//! folder where it keeps them (only as a hint; nothing in it is read) and reads the list
//! again a moment later through the documented listener. Without that folder the list is
//! read when the panel opens.
//!
//! Its own window and handler: the dock posts [`SHOW`] with the anchor in the [`Mailbox`];
//! the panel posts [`CLOSED`] back, and [`PICKED`] for the settings link.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use crow_config::Edge;
use crow_render::{Align, Canvas, Color, LayeredSurface, Rect, Renderer, TextStyle};
use crow_theme::*;
use crow_win32::clock;
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi, files};

use crate::notes::{self, Act, Ask, Notes, Said};
use crate::place::Spot;
use crow_ui::field::Typed;
use crow_ui::stops;
use crow_win32::toast::Does;

pub const SHOW: u32 = WM_APP + 80;
pub const PICKED: u32 = WM_APP + 81;
pub const CLOSED: u32 = WM_APP + 82;
pub const HIDE: u32 = WM_APP + 83;
const FRAME: u32 = WM_APP + 84;
/// Posted to the dock: how many notifications are unread (`wparam`).
pub const UNREAD: u32 = WM_APP + 85;
/// A worker read the notifications.
const NOTES: u32 = WM_APP + 86;
/// Windows' notification store changed.
const STORE: u32 = WM_APP + 87;
/// Messages were left with [`keep`].
pub const KEPT_ONE: u32 = WM_APP + 88;
/// So many messages of tray icons are kept.
const MOST: usize = 20;
/// The moment between a change and reading the list (several changes come together).
const T_READ: usize = 0x4E01;
/// An app told of a click has had its time ([`notes::TELL_LIMIT`]).
const T_TELL: usize = 0x4E02;
const READ_MS: u32 = 400;
/// Changes that turn out to be about something else (tiles, badges) are looked at less and
/// less soon, but always within this time.
const READ_MAX_MS: u32 = 20_000;
/// Between the notifications and the calendar.
const BETWEEN: f32 = 10.0;

const W: f32 = 330.0;
const H: f32 = 392.0;
const PAD: f32 = 16.0;
const RADIUS: f32 = 16.0;
const MARGIN: f32 = 20.0;
const CELL: f32 = (W - 2.0 * PAD) / 7.0;
const GRID_Y: f32 = 120.0;

pub struct Request {
    pub spot: Spot,
    /// Week numbers are to be shown.
    pub weeks: bool,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

/// A message an app showed at its tray icon, which Windows keeps no list of.
pub struct Kept {
    pub app: String,
    pub image: Option<crow_render::Image>,
    pub title: String,
    pub text: String,
    /// The app's program.
    pub program: Option<String>,
}

thread_local! {
    static KEPT: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
}

/// Leaves a message for the panel, which is told with [`KEPT_ONE`].
pub fn keep(k: Kept) {
    KEPT.with_borrow_mut(|v| v.push(k));
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Prev,
    Next,
    Today,
    Settings,
    Note(notes::Hit),
}

struct Styles {
    big: TextStyle,
    sub: TextStyle,
    month: TextStyle,
    head: TextStyle,
    day: TextStyle,
    week: TextStyle,
    glyph: TextStyle,
    link: TextStyle,
}

pub struct Panel {
    mailbox: Mailbox,
    renderer: Renderer,
    st: Styles,
    surface: Option<LayeredSurface>,
    appear: crate::appear::Appear,
    reply_to: Option<Win>,
    rect: Option<PxRect>,
    visible: bool,
    hover: Option<Hit>,
    /// What Tab went to and where: framed, and what Enter and Space click.
    keyed: Option<(Hit, Rect)>,
    /// The key that went down was Tab's, or clicked: its character is not written.
    eat: bool,
    /// The day the arrow keys went to.
    cursor: Option<(u16, u16, u16)>,
    /// Week numbers are shown.
    weeks: bool,
    /// The month shown.
    year: u16,
    month: u16,
    frame_pending: bool,
    notes: Notes,
    /// Height of the notifications card.
    notes_h: f32,
    /// Where the panel opens.
    spot: Spot,
    /// The dock, told about unread notifications.
    owner: Option<Win>,
    watch: Option<files::Watch>,
    channel: (Sender<notes::Found>, Receiver<notes::Found>),
    /// From a change to the reading after it.
    read_ms: u32,
    read_armed: bool,
    /// The messages of tray icons: how many there were, and whose they are.
    last_own: u32,
    programs: Vec<(u32, String)>,
    halves: Halves,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Panel {
    pub fn new(mailbox: Mailbox, owner: Option<Win>) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let now = clock::now();
        Ok(Self {
            st: Styles {
                big: r.text_style(FONT_DISPLAY, 22.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 12.0, N, Align::Leading)?,
                month: r.text_style(FONT, 13.5, S, Align::Leading)?,
                head: r.text_style(FONT, 11.0, S, Align::Center)?,
                day: r.text_style(FONT, 12.5, N, Align::Center)?,
                week: r.text_style(FONT, 9.0, N, Align::Center)?,
                glyph: r.text_style(FONT_ICONS, 12.0, N, Align::Center)?,
                link: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
            notes: Notes::new(&r)?,
            notes_h: 0.0,
            spot: Spot {
                at: (0, 0),
                edge: Default::default(),
            },
            owner,
            watch: None,
            channel: channel(),
            read_ms: READ_MS,
            read_armed: false,
            last_own: 0,
            programs: Vec::new(),
            renderer: r,
            mailbox,
            surface: None,
            appear: Default::default(),
            reply_to: None,
            rect: None,
            visible: false,
            hover: None,
            keyed: None,
            eat: false,
            cursor: None,
            weeks: crow_config::Settings::load().weeks,
            year: now.year(),
            month: now.month(),
            frame_pending: false,
            halves: Halves::default(),
        })
    }

    fn prev_button() -> Rect {
        Rect::new(
            MARGIN + W - PAD - 2.0 * 30.0 - 4.0,
            MARGIN + 78.0,
            30.0,
            30.0,
        )
    }
    fn next_button() -> Rect {
        Rect::new(MARGIN + W - PAD - 30.0, MARGIN + 78.0, 30.0, 30.0)
    }
    fn today_button() -> Rect {
        Rect::new(
            MARGIN + PAD,
            MARGIN + H - PAD - 34.0,
            (W - 2.0 * PAD - 8.0) / 2.0,
            34.0,
        )
    }
    fn settings_button() -> Rect {
        let t = Self::today_button();
        Rect::new(t.right() + 8.0, t.y, t.w, t.h)
    }

    /// The notifications card.
    fn notes_rect(&self) -> Rect {
        Rect::new(MARGIN, MARGIN, W, self.notes_h)
    }

    /// How far down the calendar card is moved by them.
    fn below(&self) -> f32 {
        self.notes_h + BETWEEN
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(h) = self.notes.hit(self.notes_rect(), x, y) {
            return Some(Hit::Note(h));
        }
        let y = y - self.below();
        [
            (Self::prev_button(), Hit::Prev),
            (Self::next_button(), Hit::Next),
            (Self::today_button(), Hit::Today),
            (Self::settings_button(), Hit::Settings),
        ]
        .into_iter()
        .find(|(r, _)| r.contains(x, y))
        .map(|(_, h)| h)
    }

    /// The arrow keys: to another day, which may be in another month.
    fn walk(&mut self, days: i64) {
        let now = clock::now();
        let from = match self.cursor {
            Some(c) => c,
            None if (now.year(), now.month()) == (self.year, self.month) => {
                (now.year(), now.month(), now.day())
            }
            None => (self.year, self.month, 1),
        };
        let to = clock::date_of(clock::day_number(from.0, from.1, from.2) + days);
        if (1602..=9998).contains(&to.0) {
            self.cursor = Some(to);
            (self.year, self.month) = (to.0, to.1);
        }
    }

    /// The chosen day, and how far from today it is.
    fn cursor_text(&self, (y, m, d): (u16, u16, u16)) -> Vec<u16> {
        let now = clock::now();
        let here = clock::day_number(now.year(), now.month(), now.day());
        let far = match clock::day_number(y, m, d) - here {
            0 => "today".to_string(),
            1 => "tomorrow".to_string(),
            -1 => "yesterday".to_string(),
            n if n > 0 => format!("in {n} days"),
            n => format!("{} days ago", -n),
        };
        let mut t = clock::date(y, m, d).date_words("ddd, MMMM d, yyyy");
        t.extend(utf16(&format!("  ·  {far}")));
        t
    }

    fn step(&mut self, delta: i32) {
        self.cursor = None;
        let m = self.month as i32 - 1 + delta;
        self.year = (self.year as i32 + m.div_euclid(12)) as u16;
        self.month = (m.rem_euclid(12) + 1) as u16;
    }

    fn request_frame(&mut self, win: Win) {
        if self.visible && !self.frame_pending {
            self.frame_pending = true;
            win.post(FRAME, 0, 0);
        }
    }

    fn show(&mut self, win: Win) {
        let Some(req) = self.mailbox.borrow_mut().take() else {
            return;
        };
        self.reply_to = Some(req.reply_to);
        self.cursor = None;
        self.weeks = req.weeks;
        let now = clock::now();
        self.year = now.year();
        self.month = now.month();
        self.spot = req.spot;
        self.notes.mark_seen();
        self.notes.scroll_to_top();
        self.tell();
        self.place(win);
        self.visible = true;
        self.hover = None;
        self.keyed = None;
        self.notes.keyed = None;
        self.appear.begin(win, self.spot.edge);
        self.render(win);
        self.read(win, Ask::Read);
        if !win.show_and_activate() {
            eprintln!("calendar: activation refused");
        }
    }

    /// Sizes the panel to its notifications, as far as the display has room.
    fn place(&mut self, win: Win) {
        // The calendar, and at least a notification or two.
        let d = self.spot.fit(win, W, H + BETWEEN + notes::LEAST + 12.0);
        let (x, y) = self.spot.at;
        let work = crow_win32::monitor::containing(x, y).map(|m| m.work);
        let room = work.map_or(0, |a| match self.spot.edge {
            Edge::Bottom => y - a.top,
            Edge::Top => a.bottom - y,
            Edge::Left | Edge::Right => a.height(),
        });
        let room = dpi::to_dips(room, d) - H - BETWEEN - 12.0;
        self.notes_h = self.notes.height(room);
        self.notes.wheel(0.0, self.notes_rect());
        let w = dpi::to_px(W + 2.0 * MARGIN, d);
        let h = dpi::to_px(self.below() + H + 2.0 * MARGIN, d);
        self.rect = Some(self.spot.window(w, h, dpi::to_px(MARGIN, d)));
    }

    /// Reads the notifications on a worker, after doing `ask`.
    fn read(&mut self, win: Win, ask: Ask) {
        let (tx, known) = (self.channel.0.clone(), self.notes.known_icons());
        if !notes::start(ask, known, tx, win, NOTES) {
            eprintln!("notifications: worker not started");
        }
    }

    fn tell(&self) {
        if let Some(o) = self.owner {
            o.post(UNREAD, self.notes.unread(), 0);
        }
    }

    /// The worker's results.
    fn found(&mut self, win: Win) {
        let mut changed = false;
        for f in self.channel.1.try_iter() {
            changed |= self.notes.take(f, &self.renderer, W);
        }
        if !changed {
            self.read_ms = (self.read_ms * 2).min(READ_MAX_MS);
            return;
        }
        self.read_ms = READ_MS;
        if self.visible {
            self.notes.mark_seen();
            self.place(win);
            self.request_frame(win);
        }
        self.tell();
    }

    /// The one-shot timer to the moment the next app that is told of a click has had its time.
    fn arm_tell(&self, win: Win) {
        win.kill_timer(T_TELL);
        if let Some(due) = self.notes.tell_due(Instant::now()) {
            win.set_timer(T_TELL, (due.as_millis() as u32).max(10));
        }
    }

    fn pick_note(&mut self, win: Win, h: notes::Hit) {
        match h {
            notes::Hit::Clear => {
                self.forget(win, self.notes.own());
                self.read(win, Ask::Clear);
            }
            notes::Hit::Dismiss(id) => self.forget(win, vec![id]),
            notes::Hit::ClearApp(id) => self.forget(win, self.notes.same_app(id)),
            notes::Hit::Open(id) if id & notes::OWN != 0 => {
                // The app of a tray icon shows its window when it is started again.
                let program = self.programs.iter().find(|p| p.0 == id);
                if let Some(Err(e)) = program.map(|(_, p)| crate::opening::open(p)) {
                    eprintln!("message's app: {e}");
                }
                self.forget(win, vec![id]);
                self.hide(win);
            }
            // Nothing more while the app is being told.
            notes::Hit::Open(id) | notes::Hit::Button(id, _) if self.notes.is_busy(id) => {}
            hit @ (notes::Hit::Open(id) | notes::Hit::Button(id, _))
                if self.notes.act(id, hit.button()).is_some() =>
            {
                if let Some(act) = self.notes.act(id, hit.button()) {
                    self.act(win, act);
                }
            }
            notes::Hit::Button(..) | notes::Hit::Input(..) => {}
            notes::Hit::Open(id) => {
                if let Some(app) = self.notes.app_id(id)
                    && let Err(e) = crate::opening::open_app(app)
                {
                    eprintln!("notification's app: {e}");
                }
                self.read(win, Ask::Remove(vec![id]));
                self.hide(win);
            }
            notes::Hit::Allow => {
                if let Err(e) =
                    crate::open_companion_args("crowshell-settings.exe notifications", "")
                {
                    eprintln!("notification settings: {e}");
                }
                self.hide(win);
            }
        }
    }

    /// Does what a click on a notification, or one of its buttons, does. What tells its app
    /// in the background keeps the panel, and the card says how that went.
    fn act(&mut self, win: Win, act: Act) {
        let id = act.id;
        match &act.what {
            Does::Snooze(_) => {
                // The banners bring it back; without them there is nothing that would.
                let minutes = Notes::snooze_minutes(&act);
                let said = match crow_win32::Hwnd::find_by_class(crate::BANNER_CLASS) {
                    Some(b) => {
                        b.post(crate::banner::SNOOZE, id as usize, minutes as isize);
                        Said::Later(notes::later(minutes))
                    }
                    None => Said::Failed("banners are not shown, so it would not come back".into()),
                };
                self.notes.say(id, Some(said), &self.renderer, W);
            }
            Does::Goes => self.forget(win, vec![id]),
            Does::App(_) if !act.opens => {
                self.notes.blur();
                let now = Instant::now();
                self.notes.say(id, Some(Said::Busy(now)), &self.renderer, W);
                self.read(win, Ask::Do(act));
                self.arm_tell(win);
            }
            _ => {
                self.read(win, Ask::Do(act));
                self.hide(win);
                return;
            }
        }
        if self.visible {
            self.place(win);
            self.request_frame(win);
        }
    }

    /// A key, while a box of a notification is typed in.
    fn typed(&mut self, win: Win, m: &Msg) -> bool {
        if !self.notes.typing() {
            return false;
        }
        if m.id == WM_CHAR {
            if let Some(c) = char::from_u32(m.wparam as u32)
                && self.notes.char(c, Some(win))
            {
                self.request_frame(win);
            }
            return true;
        }
        let k = m.vkey();
        if k == VK_RETURN.0 {
            if let Some(hit) = self.notes.enter() {
                self.pick_note(win, hit);
            }
        } else if k == VK_ESCAPE.0 {
            self.notes.blur();
        } else {
            let (ctrl, shift) = (key_down(VK_CONTROL), key_down(VK_SHIFT));
            if self.notes.key(k, ctrl, shift) == Typed::No {
                return false;
            }
        }
        self.request_frame(win);
        true
    }

    /// Removes notifications, Windows' and others.
    fn forget(&mut self, win: Win, ids: Vec<u32>) {
        let (own, theirs): (Vec<u32>, Vec<u32>) =
            ids.into_iter().partition(|id| id & notes::OWN != 0);
        for id in &own {
            self.notes.remove(*id);
        }
        self.programs.retain(|(id, _)| !own.contains(id));
        if !theirs.is_empty() {
            self.read(win, Ask::Remove(theirs));
        }
        if !own.is_empty() && self.visible {
            self.place(win);
            self.request_frame(win);
        }
    }

    /// Takes the messages left by [`keep`].
    fn take_kept(&mut self, win: Win) {
        for k in KEPT.take() {
            self.last_own += 1;
            let id = notes::OWN | self.last_own;
            let note = crow_win32::notify::Note {
                id,
                app_id: format!("message {}", k.app),
                app: k.app,
                title: k.title,
                body: k.text,
                time: notes::now(),
                toast: None,
            };
            self.notes.add(note, k.image, &self.renderer, W);
            if let Some(p) = k.program {
                self.programs.push((id, p));
            }
        }
        let old: Vec<u32> = self.notes.own().split_off(MOST.min(self.notes.own().len()));
        self.forget(win, old);
        if self.visible {
            self.notes.mark_seen();
            self.place(win);
            self.request_frame(win);
        }
        self.tell();
    }

    /// Starts listening for notifications (the window was just created).
    fn listen(&mut self, win: Win) {
        let dir = std::env::var_os("LOCALAPPDATA")
            .map(|d| std::path::Path::new(&d).join(r"Microsoft\Windows\Notifications"))
            .filter(|d| d.is_dir());
        if let Some(dir) = dir {
            match files::Watch::start(&dir, win, STORE) {
                Ok(w) => self.watch = Some(w),
                Err(e) => eprintln!("not watching notifications: {e}"),
            }
        }
        self.read(win, Ask::Read);
    }

    fn hide(&mut self, win: Win) {
        self.appear.stop(win);
        if self.visible {
            self.visible = false;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            if let Some(to) = self.reply_to {
                to.post(CLOSED, 0, 0);
            }
        }
    }

    fn render(&mut self, win: Win) {
        self.frame_pending = false;
        let (Some(rect), true) = (self.rect, self.visible) else {
            return;
        };
        let mut surface = self
            .surface
            .take()
            .unwrap_or_else(|| LayeredSurface::new(win));
        let (alpha, dy) = self.appear.state(win.dpi());
        surface.set_presentation(alpha, dy);
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("calendar draw failed: {e}");
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>) {
        let p = self.notes_rect();
        Self::draw_glass(c, p);
        self.notes.draw(c, &self.renderer, p);
        c.set_origin(0.0, self.below());
        self.draw_calendar(c);
        c.set_origin(0.0, 0.0);
        if let Some((hit, at)) = self.keyed
            && self.hit(at.x + at.w / 2.0, at.y + at.h / 2.0) == Some(hit)
        {
            stops::draw(c, at);
        }
    }

    fn draw_glass(c: &mut Canvas<'_>, p: Rect) {
        c.shadow(p, RADIUS, 6.0, 20.0, Color::rgba(0, 0, 0, 0.45));
        c.panel(p, RADIUS, MENU);
        c.fill_round_rect_vgradient(
            Rect::new(p.x + 1.0, p.y + 1.0, p.w - 2.0, 40.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
    }

    fn draw_calendar(&self, c: &mut Canvas<'_>) {
        let p = Rect::new(MARGIN, MARGIN, W, H);
        Self::draw_glass(c, p);
        let x = p.x + PAD;
        let w = W - 2.0 * PAD;
        let now = clock::now();

        // Today, in full.
        c.text(
            &now.time_short(),
            &self.st.big,
            Rect::new(x, p.y + 14.0, w, 30.0),
            TEXT,
        );
        let day = match self.cursor {
            Some(at) => self.cursor_text(at),
            None => now.date_words("dddd, MMMM d, yyyy"),
        };
        c.text(&day, &self.st.sub, Rect::new(x, p.y + 46.0, w, 20.0), MUTED);
        c.fill_rect(Rect::new(x, p.y + 72.0, w, 1.0), BORDER);

        // Month and navigation.
        let first = clock::date(self.year, self.month, 1);
        c.text(
            &first.date_picture("MMMM yyyy"),
            &self.st.month,
            Rect::new(x, p.y + 78.0, w - 70.0, 30.0),
            TEXT,
        );
        for (r, g, h) in [
            (Self::prev_button(), "\u{E70E}", Hit::Prev),
            (Self::next_button(), "\u{E70D}", Hit::Next),
        ] {
            if self.hover == Some(h) {
                c.fill_round_rect(r, 8.0, CARD_HOVER);
            }
            c.text(&utf16(g), &self.st.glyph, r, TEXT);
        }

        // Weekday heads in the user's order and language (2026-11-01 is a Sunday).
        let first_dow = clock::first_day_of_week();
        for col in 0..7u32 {
            let dow = (first_dow + col) % 7;
            let name = clock::date(2026, 11, 1 + dow as u16).date_picture("ddd");
            let name: Vec<u16> = name.into_iter().take(2).collect();
            c.text(
                &name,
                &self.st.head,
                Rect::new(x + col as f32 * CELL, p.y + GRID_Y - 8.0, CELL, 20.0),
                FAINT,
            );
        }

        // Days.
        let start = (clock::weekday(self.year, self.month, 1) + 7 - first_dow) % 7;
        let days = clock::days_in_month(self.year, self.month);
        let this_month = now.year() == self.year && now.month() == self.month;
        for d in 1..=days {
            let k = start + d as u32 - 1;
            let (row, col) = (k / 7, k % 7);
            let cell = Rect::new(
                x + col as f32 * CELL,
                p.y + GRID_Y + 16.0 + row as f32 * (CELL - 4.0),
                CELL,
                CELL - 4.0,
            );
            let today = this_month && d == now.day();
            if self.weeks && (col == 0 || d == 1) {
                let n =
                    clock::week_number((self.year, self.month, d), first_dow, clock::first_week());
                let at = Rect::new(x - PAD, cell.y, PAD + 4.0, cell.h);
                c.text(&utf16(&n.to_string()), &self.st.week, at, FAINT);
            }
            if self.cursor == Some((self.year, self.month, d)) {
                let r = (CELL - 8.0).min(cell.h - 4.0) / 2.0;
                let (cx, cy) = (cell.x + cell.w / 2.0, cell.y + cell.h / 2.0);
                c.stroke_ellipse(cx, cy, r, r, ACCENT, 1.5);
            }
            if today {
                let r = (CELL - 8.0).min(cell.h - 4.0) / 2.0;
                c.fill_ellipse(cell.x + cell.w / 2.0, cell.y + cell.h / 2.0, r, r, ACCENT);
            }
            let weekend = matches!(clock::weekday(self.year, self.month, d), 0 | 6);
            c.text(
                &utf16(&d.to_string()),
                &self.st.day,
                cell,
                if today {
                    TEXT
                } else if weekend {
                    MUTED
                } else {
                    TEXT
                },
            );
        }

        // Buttons.
        for (r, label, h) in [
            (Self::today_button(), "Today", Hit::Today),
            (
                Self::settings_button(),
                "Date & time settings",
                Hit::Settings,
            ),
        ] {
            c.fill_round_rect(
                r,
                9.0,
                if self.hover == Some(h) {
                    CARD_HOVER
                } else {
                    CARD
                },
            );
            c.text(&utf16(label), &self.st.link, r, TEXT);
        }
    }

    fn press_at(&mut self, win: Win, x: f32, y: f32) {
        let typing = match self.hit(x, y) {
            Some(Hit::Note(n @ notes::Hit::Input(..))) => {
                self.notes.press(n, (x, y), &self.renderer, Some(win))
            }
            _ => false,
        };
        if !typing {
            self.notes.blur();
        }
        self.request_frame(win);
    }

    fn release_at(&mut self, win: Win, x: f32, y: f32) {
        match self.hit(x, y) {
            Some(Hit::Prev) => self.step(-1),
            Some(Hit::Next) => self.step(1),
            Some(Hit::Today) => {
                let now = clock::now();
                self.cursor = None;
                self.year = now.year();
                self.month = now.month();
            }
            Some(Hit::Settings) => {
                self.hide(win);
                if let Some(to) = self.reply_to {
                    to.post(PICKED, 0, 0);
                }
                return;
            }
            Some(Hit::Note(n)) => self.pick_note(win, n),
            None => {
                let cal = Rect::new(MARGIN, MARGIN + self.below(), W, H);
                if !cal.contains(x, y) && !self.notes_rect().contains(x, y) {
                    self.hide(win);
                }
            }
        }
        self.request_frame(win);
    }

    /// What can be clicked in the window, as it was drawn.
    fn stops(&self, win: Win) -> Vec<(Hit, Rect)> {
        let (w, h) = win.client_size_px();
        let d = win.dpi();
        self.stops_in(dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d))
    }

    fn stops_in(&self, w: f32, h: f32) -> Vec<(Hit, Rect)> {
        stops::find(Rect::new(0.0, 0.0, w, h), |x, y| self.hit(x, y))
    }

    /// Tab and Shift+Tab go through the buttons, the notifications and theirs, as in Windows'
    /// notification center; Enter and Space click what Tab is at, Delete takes away the
    /// notification. Whether the key was one of these.
    fn keyed_key(&mut self, win: Win, m: &Msg) -> bool {
        let k = m.vkey();
        if key_down(VK_CONTROL) || key_down(VK_MENU) {
            return false;
        }
        if k == VK_TAB.0 {
            // From a box being written in, too: the box is left.
            self.notes.blur();
            let all = self.stops(win);
            self.keyed = stops::next(&all, self.keyed, key_down(VK_SHIFT));
        } else if (k == VK_RETURN.0 || k == 0x20) && !self.notes.typing() {
            let Some((hit, at)) = self.keyed else {
                return false;
            };
            if !m.repeated() {
                let (x, y) = (at.x + at.w / 2.0, at.y + at.h / 2.0);
                if self.hit(x, y) == Some(hit) {
                    self.press_at(win, x, y);
                    self.release_at(win, x, y);
                }
                // Where it is now, after what it did.
                let now = self.stops(win).into_iter().find(|s| s.0 == hit);
                self.keyed = now.or(self.keyed);
            }
        } else if let (true, Some((Hit::Note(notes::Hit::Open(id)), _))) =
            (k == VK_DELETE.0 && !self.notes.typing(), self.keyed)
        {
            // Delete takes away the notification Tab is at, as in Windows.
            self.pick_note(win, notes::Hit::Dismiss(id));
            let all = self.stops(win);
            self.keyed = stops::next(&all, self.keyed, false);
        } else {
            return false;
        }
        self.keyed_notes();
        // Not Delete's, which writes none: the next letter typed would be lost.
        self.eat = writes_char(k);
        self.request_frame(win);
        true
    }

    /// The notifications are told where Tab is: a card shows its ✕ then.
    fn keyed_notes(&mut self) {
        self.notes.keyed = match self.keyed {
            Some((Hit::Note(n), _)) => Some(n),
            _ => None,
        };
    }

    fn point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }
}

impl WindowHandler for Panel {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let m = self.halves.join(m)?;
        match m.id {
            // Alt+F4 while it has the keyboard, or a program closing it: as Esc does.
            _ if m.is_close() => {
                self.hide(win);
                Some(0)
            }
            WM_CREATE => {
                self.listen(win);
                None
            }
            STORE => {
                if !self.read_armed {
                    self.read_armed = true;
                    win.set_timer(T_READ, self.read_ms);
                }
                Some(0)
            }
            // The app never answered: the card says so, and its buttons work again.
            WM_TIMER if m.wparam == T_TELL => {
                if self.notes.unanswered(Instant::now(), &self.renderer, W) && self.visible {
                    self.place(win);
                    self.request_frame(win);
                }
                self.arm_tell(win);
                Some(0)
            }
            WM_TIMER if m.wparam == T_READ => {
                win.kill_timer(T_READ);
                self.read_armed = false;
                if crate::debug() {
                    eprintln!("notifications: reading, {} ms after a change", self.read_ms);
                }
                self.read(win, Ask::Read);
                Some(0)
            }
            NOTES => {
                self.found(win);
                Some(0)
            }
            KEPT_ONE => {
                self.take_kept(win);
                Some(0)
            }
            SHOW => {
                self.show(win);
                Some(0)
            }
            HIDE => {
                self.hide(win);
                Some(0)
            }
            FRAME => {
                self.render(win);
                Some(0)
            }
            WM_TIMER if m.wparam == crate::appear::TIMER => {
                self.appear.tick(win, self.surface.as_mut());
                Some(0)
            }
            WM_PAINT => {
                win.paint(|| ());
                Some(0)
            }
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.hide(win);
                }
                None
            }
            WM_CHAR if std::mem::take(&mut self.eat) => Some(0),
            WM_KEYDOWN if self.keyed_key(win, &m) => Some(0),
            WM_CHAR | WM_KEYDOWN if self.typed(win, &m) => Some(0),
            WM_KEYDOWN => {
                let k = m.vkey();
                if k == VK_ESCAPE.0 {
                    self.hide(win);
                } else if k == VK_LEFT.0 {
                    self.walk(-1);
                } else if k == VK_RIGHT.0 {
                    self.walk(1);
                } else if k == VK_UP.0 {
                    self.walk(-7);
                } else if k == VK_DOWN.0 {
                    self.walk(7);
                } else if k == VK_PRIOR.0 {
                    self.step(-1);
                } else if k == VK_NEXT.0 {
                    self.step(1);
                } else if k == VK_HOME.0 {
                    let now = clock::now();
                    self.cursor = None;
                    (self.year, self.month) = (now.year(), now.month());
                }
                self.request_frame(win);
                Some(0)
            }
            WM_MOUSEWHEEL => {
                let (sx, sy) = m.point();
                let (cx, cy) = win.screen_to_client(sx, sy);
                let d = win.dpi();
                let p = self.notes_rect();
                if p.contains(dpi::to_dips(cx, d), dpi::to_dips(cy, d)) {
                    self.notes.wheel(m.wheel_delta() as f32 / 120.0, p);
                } else {
                    self.step(if m.wheel_delta() > 0 { -1 } else { 1 });
                }
                self.request_frame(win);
                Some(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.point(win, &m);
                let h = self.hit(x, y);
                if h != self.hover {
                    self.hover = h;
                    self.notes.hover = match h {
                        Some(Hit::Note(n)) => Some(n),
                        _ => None,
                    };
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONDOWN => {
                self.keyed = None;
                self.notes.keyed = None;
                let (x, y) = self.point(win, &m);
                self.press_at(win, x, y);
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(win, &m);
                self.release_at(win, x, y);
                Some(0)
            }
            _ => None,
        }
    }
}

/// Renders the calendar for this month, for design review.
/// Whether a key that went down is followed by its character (`WM_CHAR`): Tab, Enter and
/// Space are, Delete is not. (Pure; unit tested.)
fn writes_char(k: u16) -> bool {
    k == VK_TAB.0 || k == VK_RETURN.0 || k == 0x20
}

pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut p = Panel::new(Default::default(), None)?;
    p.hover = Some(Hit::Next);
    if std::env::var_os("CROWSHELL_SNAPSHOT_EMPTY").is_none() {
        p.notes.demo(&p.renderer, W);
        p.notes.hover = Some(notes::Hit::Open(2));
    }
    if std::env::var_os("CROWSHELL_SNAPSHOT_WEEKS").is_some() {
        p.weeks = true;
        p.walk(12);
    }
    p.notes_h = p.notes.height(600.0);
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let (w, h) = (
        dpi::to_px(W + 2.0 * MARGIN, d) as u32,
        dpi::to_px(p.below() + H + 2.0 * MARGIN, d) as u32,
    );
    // CROWSHELL_SNAPSHOT_TABS=n: Tab pressed so many times.
    let tabs = std::env::var("CROWSHELL_SNAPSHOT_TABS").ok();
    for _ in 0..tabs.and_then(|t| t.parse().ok()).unwrap_or(0) {
        let all = p.stops_in(W + 2.0 * MARGIN, p.below() + H + 2.0 * MARGIN);
        p.keyed = stops::next(&all, p.keyed, false);
        p.keyed_notes();
    }
    p.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        p.draw(c);
    })?;
    println!("calendar snapshot {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Tab, Enter and Space write is not written; after Delete the next letter is.
    #[test]
    fn only_keys_that_write_have_their_character_eaten() {
        assert!(writes_char(VK_TAB.0) && writes_char(VK_RETURN.0) && writes_char(0x20));
        assert!(!writes_char(VK_DELETE.0));
    }
}
