//! Dock geometry in DIPs, relative to the bar's top-left corner. Pure, so it is unit tested.
//!
//! ```text
//! | PAD | start | apps ... | GAP | sep | GAP | media | GAP | tray | GAP | status | GAP | hdr | GAP | date | GAP | clock | PAD |
//! ```
//!
//! On the left or right edge of the screen the same goes from top to bottom. A bar along the
//! whole edge keeps the part from the separator on at its far end, and the apps at its start
//! or in its middle.
//!
//! When the apps do not fit, labels get shorter, and then the trailing apps are not shown (no
//! overflow menu yet).

use crow_render::Rect;

use crate::theme::{BAR_H, GAP, PAD_X, PAD_Y, TILE};

/// Space between app tiles.
pub const APP_GAP: f32 = 2.0;
const SEP_H: f32 = 22.0;
/// Width of the network part at the left of the quick-status card.
pub const NETWORK_W: f32 = 34.0;
/// Width of the background apps chevron.
pub const TRAY_W: f32 = 30.0;
/// How long an icon beside it is.
pub const TRAY_ICON: f32 = 28.0;
/// The keyboard's language.
pub const LANGUAGE_W: f32 = 38.0;
/// Width of the HDR switch card.
pub const HDR_W: f32 = 26.0;
const HDR_H: f32 = 34.0;
/// How wide the dock is on the left or right edge.
pub const UPRIGHT_W: f32 = 70.0;
/// How long the strip at the end is that shows the desktop, when it is drawn.
pub const DESKTOP_W: f32 = 16.0;

/// How long what is on the dock is, along it. 0 leaves a card out.
#[derive(Clone, Debug, Default)]
pub struct Parts {
    /// Each app's tile: how short it may get, and how long it wants to be.
    pub apps: Vec<(f32, f32)>,
    pub media: f32,
    /// How many icons of background apps there are.
    pub tray_icons: usize,
    pub pc: f32,
    /// The keyboard's language is shown.
    pub language: bool,
    pub volume: f32,
    /// The HDR state of the dock's monitor, `None` to leave the switch out.
    pub hdr: Option<bool>,
    pub date: f32,
    pub clock: f32,
    /// The strip that shows the desktop is always seen, not only where the bar ends.
    pub desktop: bool,
}

/// The room there is, and how the dock stands in it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Room {
    /// How long the dock may be.
    pub len: f32,
    /// Top to bottom instead of left to right.
    pub upright: bool,
    /// As long as the room.
    pub bar: bool,
    /// The apps of a bar are at its start, not in its middle.
    pub start: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub len: f32,
    pub upright: bool,
    pub start: Rect,
    /// Visible app tiles, in app order.
    pub apps: Vec<Rect>,
    pub sep: Rect,
    pub media: Rect,
    /// The chevron that opens the background (tray) apps panel.
    pub tray: Rect,
    /// The icons beside it.
    pub tray_icons: Vec<Rect>,
    /// The keyboard's language; zero width where there is only one.
    pub language: Rect,
    /// CPU / RAM / GPU card; zero width when turned off.
    pub pc: Rect,
    /// The quick-status card; `network` is its left part, the rest is volume.
    pub volume: Rect,
    pub network: Rect,
    /// The HDR switch for this dock's monitor; zero width when the monitor has no HDR.
    pub hdr: Rect,
    /// Whether HDR is on; `None` when the switch is hidden.
    pub hdr_on: Option<bool>,
    pub date: Rect,
    pub clock: Rect,
    /// The very end, which shows the desktop.
    pub desktop: Rect,
    pub desktop_shown: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Start,
    App(usize),
    Media,
    Tray,
    TrayIcon(usize),
    Pc,
    Language,
    Network,
    Volume,
    Hdr,
    Date,
    Clock,
    Desktop,
}

/// A card and the gap after it.
fn and_gap(len: f32) -> f32 {
    if len > 0.0 { len + GAP } else { 0.0 }
}

fn hdr_len(p: &Parts, upright: bool) -> f32 {
    match p.hdr {
        Some(_) if upright => HDR_H,
        Some(_) => HDR_W,
        None => 0.0,
    }
}

fn icons_len(p: &Parts) -> f32 {
    p.tray_icons as f32 * TRAY_ICON
}

fn language_len(p: &Parts) -> f32 {
    if p.language { LANGUAGE_W } else { 0.0 }
}

/// What the cards from the separator on need, the bar's end included.
fn tail(p: &Parts, upright: bool) -> f32 {
    let end = if p.desktop { GAP + DESKTOP_W } else { PAD_X };
    let hdr = hdr_len(p, upright);
    let cards = and_gap(p.media)
        + and_gap(TRAY_W)
        + and_gap(icons_len(p))
        + and_gap(p.pc)
        + and_gap(language_len(p))
        + and_gap(p.volume)
        + and_gap(hdr)
        + and_gap(p.date);
    GAP + 1.0 + GAP + cards + p.clock + end
}

/// Where the first app is.
const FIRST: f32 = PAD_X + TILE + APP_GAP;

impl Layout {
    /// Whether every app has room, with the labels as short as they may be.
    pub fn fits(p: &Parts, room: Room) -> bool {
        let apps: f32 = p.apps.iter().map(|a| a.0 + APP_GAP).sum();
        FIRST + apps - APP_GAP + tail(p, room.upright) <= room.len
    }

    pub fn new(p: &Parts, room: Room) -> Self {
        let tail = tail(p, room.upright);
        let avail = (room.len - FIRST - tail).max(0.0);
        let sum = |f: fn(&(f32, f32)) -> f32| {
            p.apps.iter().map(|a| f(a) + APP_GAP).sum::<f32>() - APP_GAP
        };
        let (short, long) = (sum(|a| a.0), sum(|a| a.1));
        let k = if long > short {
            ((avail - short) / (long - short)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        // The apps from the start on, as many as there is room for.
        let mut tiles: Vec<(f32, f32)> = Vec::new();
        let mut at = FIRST;
        for (min, want) in &p.apps {
            let len = (min + (want - min) * k).floor();
            if at + len > FIRST + avail + 0.5 {
                break;
            }
            tiles.push((at, len));
            at += len + APP_GAP;
        }
        let end = tiles.last().map_or(PAD_X + TILE, |t| t.0 + t.1);
        let len = if room.bar {
            room.len.max(end + tail)
        } else {
            end + tail
        };
        // On a bar the apps may be in the middle, but not under the cards.
        let shift = if room.bar && !room.start {
            let group = end - PAD_X;
            (((len - group) / 2.0).min(len - tail - group) - PAD_X).max(0.0)
        } else {
            0.0
        };

        let cell = |at: f32, len: f32| {
            if room.upright {
                Rect::new(PAD_Y, at, UPRIGHT_W - 2.0 * PAD_Y, len)
            } else {
                Rect::new(at, PAD_Y, len, TILE)
            }
        };
        let mut at = len - tail + GAP;
        let sep = if room.upright {
            Rect::new((UPRIGHT_W - SEP_H) / 2.0, at, SEP_H, 1.0)
        } else {
            Rect::new(at, (BAR_H - SEP_H) / 2.0, 1.0, SEP_H)
        };
        at += 1.0 + GAP;
        let mut next = |len: f32| {
            let r = if len > 0.0 {
                cell(at, len)
            } else {
                Rect::new(0.0, 0.0, 0.0, 0.0)
            };
            at += and_gap(len);
            r
        };
        let media = next(p.media);
        let tray = next(TRAY_W);
        let icons = next(icons_len(p));
        let pc = next(p.pc);
        let language = next(language_len(p));
        let volume = next(p.volume);
        let hdr = next(hdr_len(p, room.upright));
        let date = next(p.date);
        let clock = next(p.clock);
        let network = if room.upright {
            Rect::new(volume.x, volume.y, volume.w / 2.0, volume.h)
        } else {
            Rect::new(volume.x, volume.y, NETWORK_W.min(volume.w), volume.h)
        };
        let tray_icons = (0..p.tray_icons)
            .map(|i| {
                let at = i as f32 * TRAY_ICON;
                if room.upright {
                    Rect::new(icons.x, icons.y + at, icons.w, TRAY_ICON)
                } else {
                    Rect::new(icons.x + at, icons.y, TRAY_ICON, icons.h)
                }
            })
            .collect();
        let end = if p.desktop { DESKTOP_W } else { PAD_X };
        let desktop = if room.upright {
            Rect::new(0.0, len - end, UPRIGHT_W, end)
        } else {
            Rect::new(len - end, 0.0, end, BAR_H)
        };
        Self {
            len,
            upright: room.upright,
            start: cell(PAD_X + shift, TILE),
            apps: tiles
                .into_iter()
                .map(|(at, len)| cell(at + shift, len))
                .collect(),
            sep,
            media,
            tray,
            tray_icons,
            language,
            pc,
            volume,
            network,
            hdr,
            hdr_on: p.hdr,
            date,
            clock,
            desktop,
            desktop_shown: p.desktop,
        }
    }

    /// The bar's width and height.
    pub fn size(&self) -> (f32, f32) {
        if self.upright {
            (UPRIGHT_W, self.len)
        } else {
            (self.len, BAR_H)
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(i) = self.apps.iter().position(|r| r.contains(x, y)) {
            return Some(Hit::App(i));
        }
        if let Some(i) = self.tray_icons.iter().position(|r| r.contains(x, y)) {
            return Some(Hit::TrayIcon(i));
        }
        let cards = [
            (&self.start, Hit::Start),
            (&self.media, Hit::Media),
            (&self.tray, Hit::Tray),
            (&self.pc, Hit::Pc),
            (&self.language, Hit::Language),
            (&self.network, Hit::Network),
            (&self.volume, Hit::Volume),
            (&self.hdr, Hit::Hdr),
            (&self.date, Hit::Date),
            (&self.clock, Hit::Clock),
            (&self.desktop, Hit::Desktop),
        ];
        cards
            .into_iter()
            .find(|(r, _)| r.w > 0.0 && r.contains(x, y))
            .map(|(_, h)| h)
    }

    /// Everything that can be gone through with the keyboard, in order.
    pub fn stops(&self) -> Vec<Hit> {
        let apps = (0..self.apps.len()).map(Hit::App);
        let icons = (0..self.tray_icons.len()).map(Hit::TrayIcon);
        let all = core::iter::once(Hit::Start)
            .chain(apps)
            .chain([Hit::Media, Hit::Tray])
            .chain(icons)
            .chain([
                Hit::Pc,
                Hit::Language,
                Hit::Volume,
                Hit::Hdr,
                Hit::Date,
                Hit::Clock,
            ]);
        all.filter(|h| self.rect_of(*h).is_some_and(|r| r.w > 0.0))
            .collect()
    }

    /// Where a part is.
    pub fn rect_of(&self, hit: Hit) -> Option<Rect> {
        Some(match hit {
            Hit::Start => self.start,
            Hit::App(i) => *self.apps.get(i)?,
            Hit::Media => self.media,
            Hit::Tray => self.tray,
            Hit::TrayIcon(i) => *self.tray_icons.get(i)?,
            Hit::Language => self.language,
            Hit::Pc => self.pc,
            Hit::Network => self.network,
            Hit::Volume => self.volume,
            Hit::Hdr => self.hdr,
            Hit::Date => self.date,
            Hit::Clock => self.clock,
            Hit::Desktop => self.desktop,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(apps: usize, hdr: Option<bool>) -> Parts {
        Parts {
            apps: vec![(TILE, TILE); apps],
            media: 190.0,
            tray_icons: 0,
            pc: 0.0,
            language: false,
            volume: 70.0,
            hdr,
            date: 120.0,
            clock: 70.0,
            desktop: false,
        }
    }

    fn room(len: f32) -> Room {
        Room {
            len,
            ..Default::default()
        }
    }

    #[test]
    fn no_apps_is_start_and_cards() {
        let l = Layout::new(&parts(0, None), room(2000.0));
        assert!(l.apps.is_empty());
        assert_eq!(l.sep.x, l.start.right() + GAP);
        assert_eq!(l.len, l.clock.right() + PAD_X);
    }

    #[test]
    fn apps_sit_between_start_and_separator() {
        let l = Layout::new(&parts(5, None), room(2000.0));
        assert_eq!(l.apps.len(), 5);
        // Start and the apps are one evenly spaced row.
        assert_eq!(l.apps[0].x - l.start.x, l.apps[1].x - l.apps[0].x);
        assert!(l.apps[4].right() < l.sep.x);
        assert_eq!(l.hit(l.apps[2].x + 1.0, 20.0), Some(Hit::App(2)));
        assert_eq!(l.hit(l.clock.x + 1.0, 20.0), Some(Hit::Clock));
        assert_eq!(l.hit(l.sep.x, 2.0), None);
        // The dock's end shows the desktop.
        assert_eq!(l.hit(l.len - 1.0, 1.0), Some(Hit::Desktop));
    }

    #[test]
    fn too_many_apps_are_cut_to_fit() {
        let p = parts(80, None);
        let l = Layout::new(&p, room(1000.0));
        assert!(l.apps.len() < 80);
        assert!(l.len <= 1000.0);
        assert!(!Layout::fits(&p, room(1000.0)));
        assert!(Layout::fits(&parts(5, None), room(1000.0)));
    }

    #[test]
    fn hdr_switch_sits_before_the_date_only_when_present() {
        let without = Layout::new(&parts(2, None), room(2000.0));
        assert_eq!(without.hdr.w, 0.0);
        assert_eq!(without.date.x, without.volume.right() + GAP);
        assert_eq!(without.hit(without.volume.right() + 1.0, 20.0), None);

        let with = Layout::new(&parts(2, Some(true)), room(2000.0));
        assert_eq!(with.hdr_on, Some(true));
        assert_eq!(with.hdr.x, with.volume.right() + GAP);
        assert_eq!(with.date.x, with.hdr.right() + GAP);
        assert_eq!(with.len, without.len + HDR_W + GAP);
        assert_eq!(with.hit(with.hdr.x + 2.0, 20.0), Some(Hit::Hdr));
        assert_eq!(with.hit(with.date.x + 2.0, 20.0), Some(Hit::Date));
    }

    #[test]
    fn icons_and_the_language_have_their_place_only_when_there_are_any() {
        let plain = Layout::new(&parts(2, None), room(2000.0));
        assert!(plain.tray_icons.is_empty() && plain.language.w == 0.0);
        let mut p = parts(2, None);
        (p.tray_icons, p.language) = (3, true);
        let l = Layout::new(&p, room(2000.0));
        assert_eq!(l.len, plain.len + 3.0 * TRAY_ICON + LANGUAGE_W + 2.0 * GAP);
        assert_eq!(l.tray_icons[0].x, l.tray.right() + GAP);
        assert_eq!(l.hit(l.tray_icons[2].x + 1.0, 20.0), Some(Hit::TrayIcon(2)));
        assert_eq!(l.hit(l.language.x + 1.0, 20.0), Some(Hit::Language));
        let stops = l.stops();
        assert_eq!((stops[0], stops[1]), (Hit::Start, Hit::App(0)));
        assert!(stops.contains(&Hit::TrayIcon(2)) && stops.contains(&Hit::Language));
        assert!(!plain.stops().contains(&Hit::Language) && !stops.contains(&Hit::Pc));
    }

    #[test]
    fn tiny_width_shows_no_apps() {
        let l = Layout::new(&parts(3, None), room(100.0));
        assert!(l.apps.is_empty());
    }

    #[test]
    fn a_bar_keeps_its_cards_at_the_end() {
        let mut r = room(2000.0);
        r.bar = true;
        let middle = Layout::new(&parts(4, None), r);
        assert_eq!(middle.len, 2000.0);
        assert_eq!(middle.clock.right() + PAD_X, 2000.0);
        let group = (middle.start.x + middle.apps[3].right()) / 2.0;
        assert!((group - 1000.0).abs() < 1.0);
        r.start = true;
        let start = Layout::new(&parts(4, None), r);
        assert_eq!(start.start.x, PAD_X);
        assert_eq!(start.clock, middle.clock);
        // Many apps: pushed to the start rather than under the cards.
        r.start = false;
        r.len = 900.0;
        let full = Layout::new(&parts(30, None), r);
        assert!(full.apps.last().unwrap().right() < full.sep.x);
    }

    #[test]
    fn an_upright_dock_goes_down() {
        let mut r = room(1400.0);
        r.upright = true;
        let l = Layout::new(&parts(3, None), r);
        assert_eq!(l.size(), (UPRIGHT_W, l.len));
        assert!(l.apps[1].y > l.apps[0].y && l.apps[1].x == l.apps[0].x);
        assert_eq!(l.hit(UPRIGHT_W / 2.0, l.clock.y + 1.0), Some(Hit::Clock));
        assert!(l.network.right() <= l.volume.x + l.volume.w / 2.0);
    }

    #[test]
    fn labels_get_shorter_before_apps_go() {
        let mut p = parts(4, None);
        p.apps = vec![(60.0, 180.0); 4];
        let wide = Layout::new(&p, room(3000.0));
        assert!(wide.apps.iter().all(|r| r.w == 180.0));
        let narrow = Layout::new(&p, room(1000.0));
        assert_eq!(narrow.apps.len(), 4);
        assert!(narrow.apps[0].w < 180.0 && narrow.apps[0].w >= 60.0);
        assert!(narrow.len <= 1000.0);
    }
}
