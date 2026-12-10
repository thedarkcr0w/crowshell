//! Notification banners: a card in the bottom right corner for a notification that just
//! arrived. Windows shows its own while Explorer runs, so the dock makes this window only
//! without Explorer, or when `dock.banners` asks for it. It never takes the focus and goes
//! after the time set in Accessibility (one-shot timer), unless the pointer is on it.
//!
//! The dock posts [`CHECK`] when there may be something new, and [`BALLOON`] for a message an
//! app shows at its tray icon, which is not one of Windows' notifications.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Canvas, Color, Image, LayeredSurface, Rect, Renderer};
use crow_theme::*;
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi, monitor};

use crate::appear::Appear;
use crate::notes::{self, Ask, Hit, Notes};

/// `wparam` 1: something fills the display that banners are on.
pub const CHECK: u32 = WM_APP + 140;
const NOTES: u32 = WM_APP + 141;
pub const BALLOON: u32 = WM_APP + 142;
/// To the dock: a balloon is gone. `wparam`: its icon; `lparam` 1: it was clicked.
pub const BALLOON_GONE: u32 = WM_APP + 143;
const T_HIDE: usize = 1;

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
        if let Some(id) = news {
            self.show(win, id);
        } else if self.shown.is_some_and(|id| !self.notes.has(id)) {
            self.hide(win); // dismissed elsewhere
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
        self.show(win, id);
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

    fn show(&mut self, win: Win, id: u32) {
        if self.balloon.is_some_and(|b| b.0 != id) {
            self.balloon_gone(false);
        }
        self.shown = Some(id);
        self.notes.hover = None;
        let (Some(card), Some(mon)) = (self.card(), monitor::primary()) else {
            return;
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
        self.appear.begin(win, Default::default());
        self.render(win);
        win.set_visible(true);
        let s = crow_config::Settings::load();
        let silent = |app: &str| s.silent_apps.iter().any(|a| a == app);
        if s.sound_notify && !self.notes.app_id(id).is_some_and(silent) {
            crow_win32::soundscheme::play_event(crow_win32::soundscheme::NOTIFICATION);
        }
        self.start_clock(win);
    }

    fn start_clock(&self, win: Win) {
        let seconds = crow_win32::access::read().message_seconds.unwrap_or(5);
        win.kill_timer(T_HIDE);
        win.set_timer(T_HIDE, seconds.clamp(3, 300) * 1000);
    }

    fn hide(&mut self, win: Win) {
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
        self.notes.draw_one(c, id, card);
        c.stroke_round_rect(card.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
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
        match m.id {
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
            WM_TIMER if m.wparam == T_HIDE => self.hide(win),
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
            WM_LBUTTONUP => match self.hit(win, &m) {
                Some(hit) if self.balloon.is_some() => {
                    self.balloon_gone(matches!(hit, Hit::Open(_)));
                    self.hide(win);
                }
                Some(hit @ (Hit::Open(id) | Hit::Button(id, _)))
                    if self.notes.does(id, hit.button()).is_some() =>
                {
                    if let Some((app_id, what)) = self.notes.does(id, hit.button()) {
                        self.read(win, Ask::Do { id, app_id, what });
                    }
                    self.hide(win);
                }
                Some(Hit::Open(id)) => {
                    if let Some(app) = self.notes.app_id(id)
                        && let Err(e) = crate::opening::open_app(app)
                    {
                        eprintln!("notification's app: {e}");
                    }
                    self.read(win, Ask::Remove(vec![id]));
                    self.hide(win);
                }
                Some(Hit::Dismiss(id)) => {
                    self.read(win, Ask::Remove(vec![id]));
                    self.hide(win);
                }
                _ => {}
            },
            _ => return None,
        }
        Some(0)
    }
}

/// Renders a banner with a made-up notification, for design review.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut b = Banner::new(Mailbox::default())?;
    b.notes.demo(&b.renderer, W);
    b.shown = Some(2);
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
