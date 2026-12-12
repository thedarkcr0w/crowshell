//! What apps say with their button on the dock: how far a download is, a badge in the icon's
//! corner, buttons for the preview (`crow_win32::taskbarlist`, while Explorer is not there to
//! hear it; `dock.marks`), and that they want attention (`crow_win32::shellhook`;
//! `dock.flash`, off).
//!
//! A tile that wants attention pulses three times and then stays amber until its window is in
//! front. Nothing takes the focus. Progress nobody knows the end of, and the pulse, are drawn
//! by a timer that only runs meanwhile.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crow_render::{Canvas, Color, Image, Rect, Renderer};
use crow_win32::shellhook::ShellHook;
use crow_win32::taskbarlist::{self, Face, Progress};
use crow_win32::{Hwnd, Msg, Win};

use crate::preview::ThumbButton;
use crate::theme::*;
use crate::{App, Part, TIMER_MARKS, apps};

/// While something on a tile moves.
const STEP_MS: u32 = 50;
/// How long a pulse is, and how many there are.
const PULSE: Duration = Duration::from_millis(900);
const PULSES: u32 = 3;
/// How long the piece of a progress without an end takes to its other end.
const SWEEP: Duration = Duration::from_millis(1400);
const BADGE: f32 = 15.0;

/// What shows on a tile.
#[derive(Default)]
pub struct TileMark {
    pub attention: bool,
    pub progress: Progress,
    pub badge: Option<Rc<Image>>,
}

impl TileMark {
    fn looks_like(&self, other: &Self) -> bool {
        self.attention == other.attention
            && self.progress == other.progress
            && match (&self.badge, &other.badge) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            }
    }
}

/// What shows on the tiles, by their app's id, and how it moves.
#[derive(Default)]
pub struct Shown {
    pub tiles: HashMap<String, TileMark>,
    /// Of a pulse: 0 to 1.
    pulse: f32,
    /// Where the moving piece of a progress is: 0 to 1.
    sweep: f32,
}

impl Shown {
    /// The color under a tile that wants attention.
    pub fn attention(&self, app: &apps::App) -> Option<Color> {
        let t = self.tiles.get(&app.id())?;
        t.attention
            .then(|| AMBER.with_alpha(0.20 + 0.28 * self.pulse))
    }

    /// Whether the line under the icon is this one's, not the marks of running windows.
    pub fn has_progress(&self, app: &apps::App) -> bool {
        let t = self.tiles.get(&app.id());
        t.is_some_and(|t| t.progress != Progress::None)
    }

    /// The progress under an icon, and its badge. `bottom` is the tile's.
    pub fn draw(&self, c: &mut Canvas<'_>, app: &apps::App, icon: Rect, bottom: f32) {
        let Some(t) = self.tiles.get(&app.id()) else {
            return;
        };
        let line = Rect::new(icon.x, bottom - 4.5, icon.w, 3.0);
        let (at, color) = match t.progress {
            Progress::None => (None, ACCENT),
            Progress::Unknown => {
                let w = line.w * 0.4;
                let x = line.x + (line.w - w) * self.sweep;
                (Some(Rect::new(x, line.y, w, line.h)), ACCENT)
            }
            Progress::Normal(v) => (Some(part(line, v)), ACCENT),
            Progress::Paused(v) => (Some(part(line, v)), AMBER),
            Progress::Error(v) => (Some(part(line, v)), RED),
        };
        if let Some(at) = at {
            c.fill_round_rect(line, 1.5, Color::rgba(255, 255, 255, 0.18));
            c.fill_round_rect(at, 1.5, color);
        }
        if let Some(img) = &t.badge {
            let at = Rect::new(
                icon.right() - BADGE + 4.0,
                icon.bottom() - BADGE + 2.0,
                BADGE,
                BADGE,
            );
            c.photo(img, at, 1.0, false);
        }
    }

    /// Made-up marks for the first tiles, for design review.
    pub fn demo(&mut self, items: &[apps::App], r: &Renderer) {
        use Progress::*;
        let badge = crow_win32::icon::resource("shell32.dll", -16770, 32)
            .and_then(|i| r.image_from_icon(&i).ok())
            .map(Rc::new);
        let all = [Normal(0.6), Paused(0.4), None, Unknown, Error(0.8), None];
        for (i, (app, progress)) in items.iter().zip(all).enumerate() {
            let t = TileMark {
                attention: i == 2,
                progress,
                badge: (i == 5 || i == 0).then(|| badge.clone()).flatten(),
            };
            self.tiles.insert(app.id(), t);
        }
        (self.pulse, self.sweep) = (0.5, 0.5);
    }
}

fn part(line: Rect, v: f32) -> Rect {
    // Something is seen from the start on.
    Rect::new(
        line.x,
        line.y,
        (line.w * v.clamp(0.0, 1.0)).max(3.0),
        line.h,
    )
}

/// What the dock keeps about it.
#[derive(Default)]
pub struct Marks {
    hook: Option<ShellHook>,
    /// Apps are listened to.
    listening: bool,
    /// Windows that were told they have a button.
    told: HashSet<Hwnd>,
    /// Windows that want attention, and since when the last of them does.
    flashing: HashSet<Hwnd>,
    since: Option<Instant>,
    /// The badges, by the number that changes with them.
    badges: HashMap<Hwnd, (u64, Rc<Image>)>,
    started: Option<Instant>,
}

impl App {
    /// Begins or ends to listen, by the settings and by whether Explorer is there.
    pub(crate) fn apply_marks(&mut self, win: Win) {
        let quiet = self.measure.is_some();
        let listen = self.settings.marks && !self.explorer && !quiet;
        if let Some(m) = self.tray_host.as_ref().and_then(|h| h.marks()) {
            m.listen(listen);
            self.marks.listening = listen;
        } else {
            self.marks.listening = false;
        }
        if listen {
            self.tell_windows();
        } else {
            self.marks.told.clear();
            self.marks.badges.clear();
        }
        if self.look_for_unwanted() {
            self.refresh_apps(win);
            self.request_frame(win);
        }
        let flash = self.settings.flash && !quiet && !self.calling_explorer;
        let taskman = flash && !self.explorer;
        if self.marks.hook.as_ref().map(ShellHook::is_taskman) != flash.then_some(taskman) {
            self.marks.hook = None; // before the next one
            if flash {
                match ShellHook::register(win, taskman) {
                    Ok(h) => self.marks.hook = Some(h),
                    Err(e) => eprintln!("apps that flash are not heard: {e}"),
                }
            }
        }
        if !flash {
            self.marks.flashing.clear();
        }
        self.collect_marks();
        self.move_marks(win);
    }

    /// Explorer is about to start, or the dock ends: what only one of them may be is given up.
    pub(crate) fn drop_marks(&mut self) {
        self.marks.hook = None;
        if let Some(m) = self.tray_host.as_ref().and_then(|h| h.marks()) {
            m.listen(false);
        }
        self.marks = Marks::default();
    }

    /// Whether other windows than before want no button on the dock.
    fn look_for_unwanted(&mut self) -> bool {
        let marks = self.tray_host.as_ref().and_then(|h| h.marks());
        let now = match marks.filter(|_| self.marks.listening) {
            Some(m) => m.hidden(),
            None => Default::default(),
        };
        let news = now != self.dock.apps.unwanted;
        self.dock.apps.unwanted = now;
        news
    }

    /// Tells new windows that they have a button now, which apps wait for.
    fn tell_windows(&mut self) {
        if !self.marks.listening {
            return;
        }
        let now: HashSet<Hwnd> = self.dock.list.entries.iter().map(|e| e.hwnd).collect();
        for h in now.difference(&self.marks.told) {
            taskbarlist::button_created(*h);
        }
        let mut gone = self.marks.told.difference(&now).peekable();
        if gone.peek().is_some()
            && let Some(m) = self.tray_host.as_ref().and_then(|h| h.marks())
        {
            gone.for_each(|h| m.forget_hidden(*h));
            m.forget_dead();
        }
        self.marks.told = now;
    }

    /// The windows changed, or another one is in front.
    pub(crate) fn follow_marks(&mut self, win: Win) {
        self.tell_windows();
        if self.look_for_unwanted() {
            self.refresh_apps(win);
        }
        let live = |h: &Hwnd| self.dock.list.entries.iter().any(|e| e.hwnd == *h);
        self.marks.flashing.retain(live);
        self.marks.badges.retain(|h, _| live(h));
        if let Some(h) = self.dock.list.foreground {
            self.marks.flashing.remove(&h);
        }
        let had = !self.dock.marks.tiles.is_empty();
        self.collect_marks();
        self.move_marks(win);
        if had || !self.dock.marks.tiles.is_empty() {
            self.request_tiles_frame(win);
        }
    }

    /// Whether a message was a shell's; then does what it says.
    pub(crate) fn shell_said(&mut self, win: Win, m: &Msg) -> bool {
        let Some(h) = self.marks.hook.as_ref().and_then(|k| k.flashes(m)) else {
            return false;
        };
        let listed = self.dock.list.entries.iter().any(|e| e.hwnd == h);
        if listed && crow_win32::hwnd::foreground() != Some(h) && self.marks.flashing.insert(h) {
            self.marks.since = Some(Instant::now());
            self.collect_marks();
            self.move_marks(win);
            self.request_frame(win);
            if self.settings.flash_shows {
                self.reveal(win, 0);
            }
        }
        true
    }

    /// An app changed what it has on its button.
    pub(crate) fn mark_changed(&mut self, win: Win, h: Option<Hwnd>) {
        if !self.marks.listening {
            return;
        }
        if self.look_for_unwanted() {
            self.refresh_apps(win);
            self.place(win);
        }
        let before = core::mem::take(&mut self.dock.marks.tiles);
        self.collect_marks();
        self.move_marks(win);
        // Some set their preview's buttons every second: that shows on no tile.
        let tiles = &self.dock.marks.tiles;
        let same = |(id, t): (&String, &TileMark)| tiles.get(id).is_some_and(|n| n.looks_like(t));
        if before.len() != tiles.len() || !before.iter().all(same) {
            self.request_tiles_frame(win);
        }
        // Its preview is open: its buttons may be others now.
        let shown = h.zip(self.preview_for.as_ref()).and_then(|(h, id)| {
            let apps = &self.dock.apps.items;
            apps.iter()
                .position(|a| a.id() == *id && a.windows.contains(&h))
        });
        let buttons = |h: Hwnd| {
            let host = self.tray_host.as_ref();
            host.and_then(|t| t.marks())
                .is_some_and(|m| m.of(h).buttons)
        };
        if let (Some(i), Some(true)) = (shown, h.map(buttons)) {
            let there = self.hover_on;
            self.on_dock(there, |app| app.show_preview(win, i));
        }
    }

    /// Puts what the windows of each app have on its tile.
    fn collect_marks(&mut self) {
        let tiles = &mut self.dock.marks.tiles;
        tiles.clear();
        let host = self.tray_host.as_ref();
        let marks = host
            .and_then(|h| h.marks())
            .filter(|_| self.marks.listening);
        if marks.is_none() && self.marks.flashing.is_empty() {
            return;
        }
        for app in &self.dock.apps.items {
            let mut t = TileMark::default();
            for h in &app.windows {
                t.attention |= self.marks.flashing.contains(h);
                let Some(m) = marks else { continue };
                let has = m.of(*h);
                if has.progress.urgency() > t.progress.urgency() {
                    t.progress = has.progress;
                }
                if has.overlay == 0 {
                    self.marks.badges.remove(h);
                    continue;
                }
                let known = self.marks.badges.get(h).filter(|b| b.0 == has.overlay);
                let img = match known {
                    Some((_, img)) => Some(img.clone()),
                    None => m
                        .with_overlay(*h, |i| self.dock.renderer.image_from_icon(i).ok())
                        .flatten()
                        .map(Rc::new),
                };
                if let Some(img) = img {
                    self.marks.badges.insert(*h, (has.overlay, img.clone()));
                    t.badge.get_or_insert(img);
                }
            }
            if t.attention || t.progress != Progress::None || t.badge.is_some() {
                tiles.insert(app.id(), t);
            }
        }
    }

    fn pulsing(&self) -> bool {
        let over = PULSE * PULSES;
        !self.marks.flashing.is_empty() && self.marks.since.is_some_and(|s| s.elapsed() < over)
    }

    /// A dock can be seen again: what moves on the tiles goes on.
    pub(crate) fn marks_back(&mut self, win: Win) {
        if self.marks.started.is_none() {
            self.move_marks(win);
        }
    }

    /// Starts the timer when something on the tiles moves, and a dock can be seen: under a
    /// game it waits ([`App::marks_back`]).
    fn move_marks(&mut self, win: Win) {
        let tiles = self.dock.marks.tiles.values();
        let sweeps = tiles.into_iter().any(|t| t.progress == Progress::Unknown);
        let moves = sweeps || self.pulsing();
        if moves && crow_win32::access::animations() && self.dock_seen() {
            if self.marks.started.is_none() {
                self.marks.started = Some(Instant::now());
                win.set_timer(TIMER_MARKS, STEP_MS);
            }
        } else if self.marks.started.take().is_some() {
            win.kill_timer(TIMER_MARKS);
        }
        if !self.pulsing() {
            self.dock.marks.pulse = 0.0;
        }
        self.dock.marks.sweep = 0.5;
    }

    /// The next step of what moves.
    pub(crate) fn step_marks(&mut self, win: Win) {
        let Some(started) = self.marks.started else {
            win.kill_timer(TIMER_MARKS);
            return;
        };
        self.move_marks(win);
        let turn = |since: Instant, long: Duration| {
            since.elapsed().as_secs_f32() / long.as_secs_f32() % 1.0
        };
        if let Some(since) = self.marks.since.filter(|_| self.pulsing()) {
            let t = turn(since, PULSE);
            self.dock.marks.pulse = 0.5 - 0.5 * (t * std::f32::consts::TAU).cos();
        }
        // There and back.
        let t = turn(started, SWEEP * 2) * 2.0;
        let t = if t > 1.0 { 2.0 - t } else { t };
        self.dock.marks.sweep = t * t * (3.0 - 2.0 * t);
        if self.marks.started.is_some() {
            self.request_tiles_frame(win);
        }
    }

    /// Schedules a frame of only the apps' tiles.
    fn request_tiles_frame(&mut self, win: Win) {
        if !self.frame_pending && !self.tiles_frame_pending {
            self.tiles_frame_pending = true;
            win.post(crate::FRAME, 3, 0);
        }
    }

    pub(crate) fn draw_tiles(&mut self, win: Win) {
        self.tiles_frame_pending = false;
        if !self.frame_pending {
            self.render(win, Part::Tiles);
        }
    }

    /// The buttons an app has for a window's preview.
    pub(crate) fn thumb_buttons(&self, h: Hwnd) -> Vec<ThumbButton> {
        let host = self.tray_host.as_ref();
        let Some(m) = host
            .and_then(|t| t.marks())
            .filter(|_| self.marks.listening)
        else {
            return Vec::new();
        };
        let r = &self.dock.renderer;
        m.buttons(h)
            .into_iter()
            .map(|b| ThumbButton {
                id: b.id,
                enabled: b.enabled && !b.only_shows,
                dim: !b.enabled,
                dismisses: b.dismisses,
                image: match b.face {
                    Face::Icon(i) => r.image_from_icon(&i).ok(),
                    Face::Picture(p) => {
                        let pixels = crow_render::Pixels {
                            width: p.width,
                            height: p.height,
                            data: p.data,
                        };
                        r.image_from_pixels(&pixels, 96.0).ok()
                    }
                    Face::None => None,
                },
            })
            .collect()
    }
}
