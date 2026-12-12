//! Notification banners: a card in the bottom right corner for a notification that just
//! arrived. Windows shows its own while Explorer runs, so the dock makes this window only
//! without Explorer, or when `dock.banners` asks for it. It never takes the focus and goes
//! after the time set in Accessibility (one-shot timer), unless the pointer is on it.
//!
//! The dock posts [`CHECK`] when there may be something new, and [`BALLOON`] for a message an
//! app shows at its tray icon, which is not one of Windows' notifications.
//!
//! The buttons a notification has are here (`notes`), and its box to answer in: a click in the
//! box takes the keyboard (the window is activated then, and only then), Enter sends. The app
//! is told on a worker; the card says "Telling ..." meanwhile, goes when that went well, and
//! comes back saying why when it did not, or that it did not answer ([`notes::TELL_LIMIT`]). Windows' Snooze is done here: the card comes back
//! after the minutes chosen (a one-shot timer to the next one), as long as the notification is
//! still there; [`SNOOZE`] asks for that from the Win+N panel.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crow_render::{Canvas, Color, Image, LayeredSurface, Rect, Renderer};
use crow_theme::*;
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi, monitor};

use crate::appear::Appear;
use crate::notes::{self, Act, Ask, Hit, Notes, Said};
use crow_ui::field::Typed;
use crow_win32::toast::Does;

/// `wparam` 1: something fills the display that banners are on.
pub const CHECK: u32 = WM_APP + 140;
const NOTES: u32 = WM_APP + 141;
pub const BALLOON: u32 = WM_APP + 142;
/// To the dock: a balloon is gone. `wparam`: its icon; `lparam` 1: it was clicked.
pub const BALLOON_GONE: u32 = WM_APP + 143;
/// Show notification `wparam` again after `lparam` minutes.
pub const SNOOZE: u32 = WM_APP + 144;
const T_HIDE: usize = 1;
const T_SNOOZE: usize = 2;
/// An app told of a click has had its time ([`notes::TELL_LIMIT`]).
const T_TELL: usize = 3;

const W: f32 = 350.0;
const MARGIN: f32 = 18.0;
/// From the edges of the work area.
const EDGE: f32 = 12.0;
const RADIUS: f32 = 14.0;

/// A message at a tray icon.
pub struct Balloon {
    pub icon: u64,
    pub app: String,
    pub image: Option<Image>,
    pub title: String,
    pub text: String,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Balloon>>>;

pub struct Banner {
    mailbox: Mailbox,
    /// The balloon shown: its id among the notes, its icon, and whom to tell.
    balloon: Option<(u32, u64, Win)>,
    renderer: Renderer,
    notes: Notes,
    surface: Option<LayeredSurface>,
    appear: Appear,
    /// The notification shown.
    shown: Option<u32>,
    rect: Option<PxRect>,
    tracking: bool,
    /// Something fills the display this is on, as the dock knows.
    covered: bool,
    channel: (Sender<notes::Found>, Receiver<notes::Found>),
    /// Notifications put off, and when they come back.
    snoozed: Vec<(u32, Instant)>,
    halves: Halves,
}

/// How long a snoozed notification held back by a full screen waits before it looks again.
const HELD_BACK: Duration = Duration::from_secs(60);

/// What a snoozed notification does when its time comes.
#[derive(Debug, PartialEq, Eq)]
enum Back {
    Show,
    /// Something fills the screen: it waits for it to go.
    Later,
    /// It is only in the Win+N panel, as a new one would be now.
    Panel,
}

/// (pure; unit tested)
fn when_back(s: &crow_config::Settings, app: &str, minute: u16, full: bool) -> Back {
    if s.banner_from(app, minute, full) {
        Back::Show
    } else if s.banner_from(app, minute, false) {
        Back::Later
    } else {
        Back::Panel
    }
}

/// The minute of the day.
fn minute() -> u16 {
    let t = crow_win32::clock::now();
    t.hour() * 60 + t.minute()
}

/// An app fills the screen: a game, a film.
fn fullscreen() -> bool {
    let front = crow_win32::hwnd::foreground();
    front.and_then(monitor::fullscreen_monitor).is_some()
}

impl Banner {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        Ok(Self {
            mailbox,
            balloon: None,
            notes: Notes::new(&renderer)?,
            renderer,
            surface: None,
            appear: Appear::default(),
            shown: None,
            rect: None,
            tracking: false,
            covered: false,
            channel: channel(),
            snoozed: Vec::new(),
            halves: Halves::default(),
        })
    }

    fn read(&self, win: Win, ask: Ask) {
        let (tx, known) = (self.channel.0.clone(), self.notes.known_icons());
        if !notes::start(ask, known, tx, win, NOTES) {
            eprintln!("banner: worker not started");
        }
    }

    fn found(&mut self, win: Win) {
        for f in self.channel.1.try_iter() {
            self.notes.take(f, &self.renderer, W);
        }
        let s = crow_config::Settings::load();
        let (now, full) = (minute(), self.covered || fullscreen());
        let app = |id: u32| self.notes.app_id(id).unwrap_or_default();
        let may = |id: &u32| s.banner_from(app(*id), now, full);
        let news = self.notes.newest_unread().filter(may);
        self.notes.mark_seen();
        // An app that could not be told: its card comes back to say why (the user just
        // clicked it, so quiet hours don't keep it).
        let failed = self.notes.failed_lately().filter(|id| self.notes.has(*id));
        if let Some(id) = failed {
            self.show(win, id, false);
        } else if let Some(id) = news.filter(|_| !self.notes.typing()) {
            // (Not over an answer being typed: the new one is in the Win+N panel.)
            self.show(win, id, true);
        } else if self.shown.is_some_and(|id| !self.notes.has(id)) {
            self.hide(win); // dismissed elsewhere, or done
        } else if self.shown.is_some() {
            self.place(win);
            self.render(win);
        }
        self.arm_tell(win);
    }

    /// The one-shot timer to the moment the next app that is told of a click has had its time.
    fn arm_tell(&self, win: Win) {
        win.kill_timer(T_TELL);
        if let Some(due) = self.notes.tell_due(Instant::now()) {
            win.set_timer(T_TELL, (due.as_millis() as u32).max(10));
        }
    }

    /// Shows the balloon the dock left.
    fn show_balloon(&mut self, win: Win) {
        let Some(b) = self.mailbox.borrow_mut().take() else {
            return;
        };
        let s = crow_config::Settings::load();
        if s.quiet_at(minute()) || (s.quiet_fullscreen && fullscreen()) {
            b.reply_to.post(BALLOON_GONE, b.icon as usize, 0);
            return;
        }
        let id = notes::OWN | b.icon as u32;
        let note = crow_win32::notify::Note {
            id,
            app: b.app,
            app_id: format!("tray icon {}", b.icon),
            title: b.title,
            body: b.text,
            time: notes::now(),
            toast: None,
        };
        self.balloon_gone(false);
        self.notes.add(note, b.image, &self.renderer, W);
        self.balloon = Some((id, b.icon, b.reply_to));
        self.show(win, id, true);
    }

    fn balloon_gone(&mut self, clicked: bool) {
        if let Some((id, icon, to)) = self.balloon.take() {
            self.notes.remove(id);
            to.post(BALLOON_GONE, icon as usize, clicked as isize);
        }
    }

    fn card(&self) -> Option<Rect> {
        let h = self.notes.card_height(self.shown?)?;
        Some(Rect::new(MARGIN, MARGIN, W, h))
    }

    fn show(&mut self, win: Win, id: u32, sound: bool) {
        if self.balloon.is_some_and(|b| b.0 != id) {
            self.balloon_gone(false);
        }
        if self.shown != Some(id) {
            self.notes.blur();
        }
        self.shown = Some(id);
        self.notes.hover = None;
        if !self.place(win) {
            return;
        }
        self.appear.begin(win, Default::default());
        self.render(win);
        win.set_visible(true);
        let s = crow_config::Settings::load();
        let silent = |app: &str| s.silent_apps.iter().any(|a| a == app);
        if sound && s.sound_notify && !self.notes.app_id(id).is_some_and(silent) {
            crow_win32::soundscheme::play_event(crow_win32::soundscheme::NOTIFICATION);
        }
        self.start_clock(win);
    }

    /// Where the card shown goes, as high as it is now: above the bottom right corner.
    fn place(&mut self, win: Win) -> bool {
        let (Some(card), Some(mon)) = (self.card(), monitor::primary()) else {
            return false;
        };
        win.go_to_display((mon.work.left, mon.work.top));
        let d = win.dpi();
        let (w, h) = (
            dpi::to_px(card.w + 2.0 * MARGIN, d),
            dpi::to_px(card.h + 2.0 * MARGIN, d),
        );
        let out = dpi::to_px(MARGIN - EDGE, d);
        let (right, bottom) = (mon.work.right + out, mon.work.bottom + out);
        self.rect = Some(PxRect {
            left: right - w,
            top: bottom - h,
            right,
            bottom,
        });
        true
    }

    /// The card goes after a while, unless something is typed in it.
    fn start_clock(&self, win: Win) {
        if self.notes.typing() {
            return win.kill_timer(T_HIDE);
        }
        let seconds = crow_win32::access::read().message_seconds.unwrap_or(5);
        win.kill_timer(T_HIDE);
        win.set_timer(T_HIDE, seconds.clamp(3, 300) * 1000);
    }

    fn hide(&mut self, win: Win) {
        self.notes.blur();
        self.appear.stop(win);
        win.kill_timer(T_HIDE);
        self.balloon_gone(false);
        self.shown = None;
        self.tracking = false;
        win.set_visible(false);
        if let Some(s) = self.surface.take() {
            s.put_away();
        }
    }

    fn render(&mut self, win: Win) {
        let Some(rect) = self.rect else { return };
        let mut surface = self
            .surface
            .take()
            .unwrap_or_else(|| LayeredSurface::new(win));
        let (alpha, dy) = self.appear.state(win.dpi());
        surface.set_presentation(alpha, dy);
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("banner draw failed: {e}");
        }
    }

    fn draw(&self, c: &mut Canvas<'_>) {
        let (Some(card), Some(id)) = (self.card(), self.shown) else {
            return;
        };
        c.shadow(card, RADIUS, 6.0, 18.0, Color::rgba(0, 0, 0, 0.45));
        c.panel(card, RADIUS, SURFACE_SOLID);
        self.notes.draw_one(c, &self.renderer, id, card);
        c.stroke_round_rect(card.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
    }

    /// Does what a click on the card, or one of its buttons, does.
    fn act(&mut self, win: Win, act: Act) {
        let id = act.id;
        match &act.what {
            Does::Snooze(_) => {
                self.snooze(win, id, Notes::snooze_minutes(&act));
                self.hide(win);
            }
            Does::Goes => {
                self.read(win, Ask::Remove(vec![id]));
                self.hide(win);
            }
            // The card stays and says so until the app answered.
            Does::App(_) if !act.opens => {
                self.notes.blur();
                let now = Instant::now();
                self.notes.say(id, Some(Said::Busy(now)), &self.renderer, W);
                self.read(win, Ask::Do(act));
                self.arm_tell(win);
                self.place(win);
                self.render(win);
                self.start_clock(win);
            }
            _ => {
                self.read(win, Ask::Do(act));
                self.hide(win);
            }
        }
    }

    /// Notification `id` comes again after `minutes`.
    fn snooze(&mut self, win: Win, id: u32, minutes: u32) {
        let at = Instant::now() + Duration::from_secs(u64::from(minutes) * 60);
        self.snoozed.retain(|s| s.0 != id);
        self.snoozed.push((id, at));
        self.arm_snooze(win);
    }

    /// The one-shot timer to the next notification that comes back.
    fn arm_snooze(&self, win: Win) {
        win.kill_timer(T_SNOOZE);
        if let Some(next) = self.snoozed.iter().map(|s| s.1).min() {
            let ms = next.saturating_duration_since(Instant::now()).as_millis();
            win.set_timer(T_SNOOZE, ms.clamp(10, u128::from(u32::MAX)) as u32);
        }
    }

    /// Those whose time came come again; the newest of them is shown. Not over a game or a
    /// film that fills the screen: those wait until it is gone, as long as the user wants it
    /// so; in quiet hours they stay in the Win+N panel only, as new ones do.
    fn snoozed_back(&mut self, win: Win) {
        let now = Instant::now();
        let (due, later): (Vec<_>, Vec<_>) = self.snoozed.iter().partition(|s| s.1 <= now);
        self.snoozed = later;
        let s = crow_config::Settings::load();
        let (minute, full) = (minute(), fullscreen());
        let mut back = None;
        for id in due.iter().map(|s| s.0).filter(|id| self.notes.has(*id)) {
            let app = self.notes.app_id(id).unwrap_or_default();
            match when_back(&s, app, minute, full) {
                Back::Show => back = Some(id),
                Back::Later => self.snoozed.push((id, now + HELD_BACK)),
                Back::Panel => {}
            }
        }
        self.arm_snooze(win);
        if let Some(id) = back {
            self.notes.say(id, None, &self.renderer, W);
            self.show(win, id, true);
        }
    }

    /// Clicks on the card: what is under the pointer.
    fn clicked(&mut self, win: Win, hit: Hit) {
        match hit {
            _ if self.balloon.is_some() => {
                self.balloon_gone(matches!(hit, Hit::Open(_)));
                self.hide(win);
            }
            // Nothing more while the app is being told.
            Hit::Open(id) | Hit::Button(id, _) if self.notes.is_busy(id) => {}
            Hit::Open(id) | Hit::Button(id, _) if self.notes.act(id, hit.button()).is_some() => {
                if let Some(act) = self.notes.act(id, hit.button()) {
                    self.act(win, act);
                }
            }
            Hit::Open(id) => {
                if let Some(app) = self.notes.app_id(id)
                    && let Err(e) = crate::opening::open_app(app)
                {
                    eprintln!("notification's app: {e}");
                }
                self.read(win, Ask::Remove(vec![id]));
                self.hide(win);
            }
            Hit::Dismiss(id) => {
                self.read(win, Ask::Remove(vec![id]));
                self.hide(win);
            }
            _ => {}
        }
    }

    /// A key typed while a box of the card is typed in.
    fn typed(&mut self, win: Win, m: &Msg) -> bool {
        if !self.notes.typing() {
            return false;
        }
        if m.id == WM_CHAR {
            if let Some(c) = char::from_u32(m.wparam as u32)
                && self.notes.char(c, Some(win))
            {
                self.render(win);
            }
            return true;
        }
        let k = m.vkey();
        if k == VK_RETURN.0 {
            if let Some(hit) = self.notes.enter() {
                self.clicked(win, hit);
            }
        } else if k == VK_ESCAPE.0 {
            self.notes.blur();
            self.render(win);
            self.start_clock(win);
        } else {
            let (ctrl, shift) = (key_down(VK_CONTROL), key_down(VK_SHIFT));
            match self.notes.key(k, ctrl, shift) {
                Typed::No => return false,
                _ => self.render(win),
            }
        }
        true
    }

    fn hit(&self, win: Win, m: &Msg) -> Option<Hit> {
        let (x, y) = m.point();
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(x, d), dpi::to_dips(y, d));
        self.notes.hit_one(self.shown?, self.card()?, x, y)
    }

    fn hover(&mut self, win: Win, hit: Option<Hit>) {
        if hit != self.notes.hover {
            self.notes.hover = hit;
            self.render(win);
        }
    }
}

impl WindowHandler for Banner {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let m = self.halves.join(m)?;
        match m.id {
            // Alt+F4 while a reply is typed, or a program closing it: the banner goes.
            _ if m.is_close() => self.hide(win),
            // What is there already is not news.
            WM_CREATE => {
                self.read(win, Ask::Read);
                return None;
            }
            CHECK => {
                self.covered = m.wparam != 0;
                self.read(win, Ask::Read);
            }
            NOTES => self.found(win),
            BALLOON => self.show_balloon(win),
            SNOOZE => self.snooze(win, m.wparam as u32, m.lparam as u32),
            WM_TIMER if m.wparam == T_HIDE => self.hide(win),
            WM_TIMER if m.wparam == T_SNOOZE => self.snoozed_back(win),
            // The app never answered: its card comes back to say so.
            WM_TIMER if m.wparam == T_TELL => {
                if self.notes.unanswered(Instant::now(), &self.renderer, W) {
                    self.found(win);
                } else {
                    self.arm_tell(win);
                }
            }
            WM_CHAR | WM_KEYDOWN if self.typed(win, &m) => {}
            WM_CHAR | WM_KEYDOWN => return None,
            // Clicked elsewhere: what was typed stays, and the card goes after a while.
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE && self.notes.blur() {
                    self.render(win);
                    if !self.tracking {
                        self.start_clock(win);
                    }
                }
                return None;
            }
            WM_LBUTTONDOWN => {
                let at = self.hit(win, &m);
                if let Some(hit @ Hit::Input(..)) = at {
                    let (x, y) = m.point();
                    let d = win.dpi();
                    let pt = (dpi::to_dips(x, d), dpi::to_dips(y, d));
                    // Only a box to type in takes the keyboard.
                    if self.notes.press(hit, pt, &self.renderer, Some(win)) {
                        win.kill_timer(T_HIDE);
                        if !win.hwnd().activate() {
                            eprintln!("banner: activation refused");
                        }
                    }
                    self.render(win);
                }
            }
            WM_TIMER if m.wparam == crate::appear::TIMER => {
                self.appear.tick(win, self.surface.as_mut());
            }
            WM_PAINT => win.paint(|| ()),
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                }
                win.kill_timer(T_HIDE); // being read
                let hit = self.hit(win, &m);
                self.hover(win, hit);
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.hover(win, None);
                if self.shown.is_some() {
                    self.start_clock(win);
                }
            }
            WM_LBUTTONUP => {
                if let Some(hit) = self.hit(win, &m) {
                    self.clicked(win, hit);
                }
            }
            _ => return None,
        }
        Some(0)
    }
}

/// Renders a banner with a made-up notification, for design review.
/// `CROWSHELL_SNAPSHOT_NOTE`: `buttons`, `reply` (an answer typed), `busy`, `failed`,
/// `reminder`; else one with text alone.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut b = Banner::new(Mailbox::default())?;
    b.notes.demo(&b.renderer, W);
    let which = std::env::var("CROWSHELL_SNAPSHOT_NOTE").unwrap_or_default();
    b.shown = Some(match which.as_str() {
        "buttons" => 3,
        "reminder" => 6,
        "reply" | "busy" | "failed" | "silent" => 5,
        _ => 2,
    });
    if b.shown == Some(5) {
        b.notes
            .press(Hit::Input(5, 0), (0.0, 0.0), &b.renderer, None);
        for c in "Sure, sending them now".chars() {
            b.notes.char(c, None);
        }
        b.notes.hover = Some(Hit::Button(5, 0));
        let said = match which.as_str() {
            "busy" | "silent" => Some(Said::Busy(Instant::now())),
            "failed" => Some(Said::Failed("Class not registered.".into())),
            _ => None,
        };
        if said.is_some() {
            b.notes.blur();
            b.notes.hover = None;
            b.notes.say(5, said, &b.renderer, W);
        }
        if which == "silent" {
            let later = Instant::now() + notes::TELL_LIMIT;
            b.notes.unanswered(later, &b.renderer, W);
        }
    }
    let card = b.card().ok_or_else(crow_win32::Error::empty)?;
    let d = crate::snapshot_dpi();
    let (w, h) = (
        dpi::to_px(card.w + 2.0 * MARGIN, d) as u32,
        dpi::to_px(card.h + 2.0 * MARGIN, d) as u32,
    );
    b.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        b.draw(c);
    })?;
    println!("banner snapshot {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snoozed_ones_wait_for_the_game_and_keep_quiet_hours() {
        let mut s = crow_config::Settings::default();
        s.quiet_fullscreen = true;
        assert_eq!(when_back(&s, "a", 600, false), Back::Show);
        // A game in front: not over it, but later.
        assert_eq!(when_back(&s, "a", 600, true), Back::Later);
        // Unless the user wants banners over full screens, or of this app always.
        s.loud_apps = vec!["a".into()];
        assert_eq!(when_back(&s, "a", 600, true), Back::Show);
        s.loud_apps.clear();
        s.quiet_fullscreen = false;
        assert_eq!(when_back(&s, "a", 600, true), Back::Show);
        // Do not disturb, or an app without banners: only in the panel, game or not.
        s.quiet = true;
        assert_eq!(when_back(&s, "a", 600, false), Back::Panel);
        assert_eq!(when_back(&s, "a", 600, true), Back::Panel);
        s.quiet = false;
        s.quiet_apps = vec!["a".into()];
        assert_eq!(when_back(&s, "a", 600, true), Back::Panel);
    }
}
