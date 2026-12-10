//! Dock geometry in DIPs, relative to the bar's top-left corner. Pure, so it is unit tested.
//!
//! ```text
//! | PAD | start | apps ... | GAP | sep | GAP | media | GAP | tray | GAP | status | GAP | hdr | GAP | date | GAP | clock | PAD |
//! ```
//!
//! The cards after the separator are in the user's order ([`Parts::order`]), with those that
//! are extra ([`Parts::extra`]); a place to search may follow Start.
//!
//! On the left or right edge of the screen the same goes from top to bottom. A bar along the
//! whole edge keeps the part from the separator on at its far end, and the apps at its start
//! or in its middle.
//!
//! When the apps do not fit, labels get shorter and then go, then the extra cards and the place
//! to search, and then the trailing apps are behind a tile with three dots (`overflow.rs`).

use std::borrow::Cow;

use crow_config::bar::Card;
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
/// How much of the dock the line between pinned and other apps takes.
pub const SPLIT_W: f32 = 9.0;
/// How long a button of the media card is, beside its end.
pub const MEDIA_BUTTON: f32 = 26.0;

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
    /// Room between apps, more than there is anyway.
    pub apart: f32,
    /// The line between pinned and other apps is after so many.
    pub split: Option<usize>,
    /// No Start tile.
    pub no_start: bool,
    /// No chevron of the background apps.
    pub no_tray: bool,
    /// The place to search.
    pub search: f32,
    /// Previous and next are on the media card.
    pub media_buttons: bool,
    /// One of the two on the network and volume card is not there.
    pub no_network: bool,
    pub no_volume: bool,
    /// Cards that are not there by themselves.
    pub extra: Vec<(Card, f32)>,
    /// The cards' order; empty: the usual one.
    pub order: Vec<Card>,
}

impl Parts {
    fn cards(&self) -> Vec<Card> {
        match self.order.is_empty() {
            true => Card::ALL.to_vec(),
            false => self.order.clone(),
        }
    }

    fn card(&self, card: Card, upright: bool) -> f32 {
        match card {
            Card::Media => self.media,
            Card::Tray => match self.no_tray {
                true => 0.0,
                false => TRAY_W,
            },
            Card::Icons => icons_len(self),
            Card::Pc => self.pc,
            Card::Language => language_len(self),
            Card::Status => self.volume,
            Card::Hdr => hdr_len(self, upright),
            Card::Date => self.date,
            Card::Clock => self.clock,
            _ => self.extra.iter().find(|e| e.0 == card).map_or(0.0, |e| e.1),
        }
    }

    /// Where the first app is.
    fn first(&self) -> f32 {
        let mut at = PAD_X;
        if !self.no_start {
            at += TILE + self.gap();
        }
        if self.search > 0.0 {
            at += self.search + GAP;
        }
        at
    }

    fn gap(&self) -> f32 {
        APP_GAP + self.apart
    }

    /// How long all of it is with apps as short as `app` says.
    fn len(&self, upright: bool, app: impl Fn(f32) -> f32) -> f32 {
        let apps = self.apps.iter().map(|a| app(a.0) + self.gap());
        let split = if self.split.is_some() { SPLIT_W } else { 0.0 };
        self.first() + apps.sum::<f32>() - self.gap() + split + tail(self, upright)
    }

    /// Without the extra things that the apps, as icons, have no room beside.
    fn fitted(&self, room: Room) -> Cow<'_, Self> {
        let mut p = Cow::Borrowed(self);
        let full = |p: &Self| p.len(room.upright, |min| min.min(TILE)) > room.len;
        // What can be missed best goes first.
        use Card::*;
        for card in [Uptime, Focus, Locks, Speed, Batteries] {
            if full(&p) && p.extra.iter().any(|e| e.0 == card) {
                p.to_mut().extra.retain(|e| e.0 != card);
            }
            if card == Locks && p.search > 0.0 && full(&p) {
                p.to_mut().search = 0.0;
            }
        }
        p
    }

    /// The line before app `i`, and after the ones before it.
    fn split_at(&self, i: usize) -> bool {
        i > 0 && i < self.apps.len() && self.split == Some(i)
    }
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
    /// Not the main dock, but one on another display.
    pub other: bool,
}

impl Room {
    /// On another display.
    pub fn other(self) -> Self {
        Self {
            other: true,
            ..self
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub len: f32,
    pub upright: bool,
    pub start: Rect,
    /// Visible app tiles, in app order.
    pub apps: Vec<Rect>,
    /// The tile of the apps there is no room for; zero width when there is.
    pub more: Rect,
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
    /// The line between pinned and other apps, when there is one.
    pub split: Option<Rect>,
    /// The place to search; zero width without it.
    pub search: Rect,
    /// The media card's buttons: previous and next.
    pub media_buttons: Option<[Rect; 2]>,
    /// Cards that are not there by themselves.
    pub extra: Vec<(Card, Rect)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Start,
    App(usize),
    /// The apps there is no room for.
    More,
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
    Search,
    MediaBack,
    MediaNext,
    Extra(Card),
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
    let cards = p.cards().into_iter().map(|c| and_gap(p.card(c, upright)));
    GAP + 1.0 + GAP + (cards.sum::<f32>() - GAP).max(0.0) + end
}

impl Layout {
    /// Whether every app has room, with the labels as short as they may be.
    pub fn fits(p: &Parts, room: Room) -> bool {
        p.fitted(room).len(room.upright, |min| min) <= room.len
    }

    pub fn new(p: &Parts, room: Room) -> Self {
        let p = &*p.fitted(room);
        let tail = tail(p, room.upright);
        let (first, gap) = (p.first(), p.gap());
        let avail = (room.len - first - tail).max(0.0);
        let sum = |f: fn(&(f32, f32)) -> f32| {
            p.apps.iter().map(|a| f(a) + gap).sum::<f32>() - gap
                + if p.split.is_some() { SPLIT_W } else { 0.0 }
        };
        let (short, long) = (sum(|a| a.0), sum(|a| a.1));
        let k = if long > short {
            ((avail - short) / (long - short)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        // Not even the shortest labels fit: icons.
        let icons = avail < short;
        // The apps from the start on, as many as there is room for.
        let mut tiles: Vec<(f32, f32)> = Vec::new();
        let mut split = None;
        let mut at = first;
        for (i, (min, want)) in p.apps.iter().enumerate() {
            let len = match icons {
                true => TILE.min(*min),
                false => (min + (want - min) * k).floor(),
            };
            let line = if p.split_at(i) { SPLIT_W } else { 0.0 };
            if at + line + len > first + avail + 0.5 {
                break;
            }
            if line > 0.0 {
                split = Some(at + (line - gap) / 2.0);
                at += line;
            }
            tiles.push((at, len));
            at += len + gap;
        }
        // The others go behind a tile after the last one.
        let mut more = None;
        while tiles.len() < p.apps.len() && more.is_none() {
            let at = tiles.last().map_or(first, |t| t.0 + t.1 + gap);
            if at + TILE <= first + avail + 0.5 {
                more = Some(at);
            } else if tiles.pop().is_none() {
                break;
            }
        }
        if p.split.is_some_and(|s| s >= tiles.len()) {
            split = None;
        }
        let none = first - if p.search > 0.0 { GAP } else { gap };
        let end = match more {
            Some(at) => at + TILE,
            None => tiles.last().map_or(none.max(PAD_X), |t| t.0 + t.1),
        };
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
        let line = |at: f32| {
            if room.upright {
                Rect::new((UPRIGHT_W - SEP_H) / 2.0, at, SEP_H, 1.0)
            } else {
                Rect::new(at, (BAR_H - SEP_H) / 2.0, 1.0, SEP_H)
            }
        };
        let sep = line(at);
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
        let cards: Vec<(Card, Rect)> = (p.cards().into_iter())
            .map(|c| (c, next(p.card(c, room.upright))))
            .collect();
        let nowhere = Rect::new(0.0, 0.0, 0.0, 0.0);
        let of = |card: Card| cards.iter().find(|c| c.0 == card).map_or(nowhere, |c| c.1);
        let icons = of(Card::Icons);
        let volume = of(Card::Status);
        let media = of(Card::Media);
        // Their own end of the card, or its lower part.
        let media_buttons = (p.media_buttons && media.w > 0.0).then(|| {
            [2.0, 1.0].map(|n| {
                if room.upright {
                    let w = media.w / 2.0;
                    Rect::new(media.right() - n * w, media.bottom() - 24.0, w, 24.0)
                } else {
                    let x = media.right() - 4.0 - n * MEDIA_BUTTON;
                    Rect::new(x, media.y, MEDIA_BUTTON, media.h)
                }
            })
        });
        let network = if p.no_network {
            Rect::new(volume.x, volume.y, 0.0, volume.h)
        } else if p.no_volume {
            volume
        } else if room.upright {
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
            start: match p.no_start {
                true => nowhere,
                false => cell(PAD_X + shift, TILE),
            },
            search: match p.search > 0.0 {
                true => cell(first - GAP - p.search + shift, p.search),
                false => nowhere,
            },
            split: split.map(|at| line(at + shift)),
            media_buttons,
            extra: (cards.iter().copied())
                .filter(|(c, r)| c.extra() && r.w > 0.0)
                .collect(),
            apps: tiles
                .into_iter()
                .map(|(at, len)| cell(at + shift, len))
                .collect(),
            more: more.map_or(nowhere, |at| cell(at + shift, TILE)),
            sep,
            media,
            tray_icons,
            language: of(Card::Language),
            tray: of(Card::Tray),
            pc: of(Card::Pc),
            volume,
            network,
            hdr: of(Card::Hdr),
            hdr_on: p.hdr,
            date: of(Card::Date),
            clock: of(Card::Clock),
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
        if let Some([back, next]) = &self.media_buttons {
            if back.contains(x, y) {
                return Some(Hit::MediaBack);
            }
            if next.contains(x, y) {
                return Some(Hit::MediaNext);
            }
        }
        if let Some((c, _)) = self.extra.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::Extra(*c));
        }
        let cards = [
            (&self.start, Hit::Start),
            (&self.search, Hit::Search),
            (&self.more, Hit::More),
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
        let extra = self.extra.iter().map(|(c, _)| Hit::Extra(*c));
        let cards = [
            Hit::Start,
            Hit::Search,
            Hit::More,
            Hit::Media,
            Hit::MediaBack,
            Hit::MediaNext,
            Hit::Tray,
            Hit::Pc,
            Hit::Language,
            Hit::Volume,
            Hit::Hdr,
            Hit::Date,
            Hit::Clock,
        ];
        let all = cards.into_iter().chain(apps).chain(icons).chain(extra);
        let mut v: Vec<(f32, Hit)> = all
            .filter_map(|h| Some((self.part(h).filter(|r| r.w > 0.0)?, h)))
            .map(|(r, h)| (if self.upright { r.y } else { r.x }, h))
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v.into_iter().map(|(_, h)| h).collect()
    }

    /// Where a part is; of one that is not shown, where the next best is.
    pub fn rect_of(&self, hit: Hit) -> Option<Rect> {
        let r = self.part(hit)?;
        if r.w > 0.0 {
            return Some(r);
        }
        let instead = match hit {
            Hit::Start => [self.search, self.sep, self.clock],
            _ => [self.clock, self.volume, self.sep],
        };
        instead.into_iter().find(|r| r.w > 0.0)
    }

    /// The numbers: what is drawn anew when they change.
    pub fn numbers(&self) -> Rect {
        let speed = self.part(Hit::Extra(Card::Speed)).filter(|r| r.w > 0.0);
        match (self.pc.w > 0.0, speed) {
            (_, None) => self.pc,
            (false, Some(s)) => s,
            (true, Some(s)) => {
                let (x, y) = (self.pc.x.min(s.x), self.pc.y.min(s.y));
                let (r, b) = (
                    self.pc.right().max(s.right()),
                    self.pc.bottom().max(s.bottom()),
                );
                Rect::new(x, y, r - x, b - y)
            }
        }
    }

    fn part(&self, hit: Hit) -> Option<Rect> {
        Some(match hit {
            Hit::Start => self.start,
            Hit::Search => self.search,
            Hit::MediaBack => self.media_buttons?[0],
            Hit::MediaNext => self.media_buttons?[1],
            Hit::Extra(c) => self.extra.iter().find(|e| e.0 == c)?.1,
            Hit::App(i) => *self.apps.get(i)?,
            Hit::More => self.more,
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
            ..Default::default()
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
    fn apps_without_room_are_behind_a_tile() {
        for bar in [false, true] {
            for upright in [false, true] {
                let room = Room {
                    len: 1300.0,
                    upright,
                    bar,
                    ..Default::default()
                };
                let l = Layout::new(&parts(5, None), room);
                assert_eq!((l.apps.len(), l.more.w), (5, 0.0));
                let l = Layout::new(&parts(60, None), room);
                let last = *l.apps.last().unwrap();
                let (from, to, sep) = match upright {
                    true => (last.bottom(), l.more.y, l.sep.y - l.more.bottom()),
                    false => (last.right(), l.more.x, l.sep.x - l.more.right()),
                };
                assert_eq!((to - from, sep), (APP_GAP, GAP), "{bar} {upright}");
                assert!(l.apps.len() < 60 && l.len <= room.len);
                let (x, y) = (l.more.x + 1.0, l.more.y + 1.0);
                assert_eq!(l.hit(x, y), Some(Hit::More));
                assert!(l.stops().contains(&Hit::More));
            }
        }
        // No room for even that.
        let l = Layout::new(&parts(60, None), room(100.0));
        assert!(l.apps.is_empty() && l.more.w == 0.0);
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
        // They go where the user wants them.
        p.order = vec![Card::Language, Card::Clock, Card::Icons];
        let other = Layout::new(&p, room(2000.0));
        assert!(other.language.x < other.clock.x && other.clock.x < other.tray_icons[0].x);
        let stops = other.stops();
        assert_eq!(stops.last(), Some(&Hit::TrayIcon(2)));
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
    fn cards_are_in_the_order_and_number_wanted() {
        let mut p = parts(2, Some(true));
        let usual = Layout::new(&p, room(2000.0));
        p.extra = vec![(Card::Speed, 90.0)];
        let more = Layout::new(&p, room(2000.0));
        assert_eq!(more.len, usual.len + 90.0 + GAP);
        let (_, speed) = more.extra[0];
        assert_eq!(speed.x, more.tray.right() + GAP);
        assert_eq!(more.hit(speed.x + 1.0, 20.0), Some(Hit::Extra(Card::Speed)));
        // The numbers are drawn together.
        assert_eq!(more.numbers(), speed);
        p.pc = 100.0;
        let both = Layout::new(&p, room(2000.0));
        assert!(both.numbers().x < both.pc.x && both.numbers().right() == both.pc.right());

        // The clock first, the date and the chevron not at all.
        p.order = vec![Card::Clock, Card::Media, Card::Status, Card::Hdr];
        (p.date, p.no_tray) = (0.0, true);
        let l = Layout::new(&p, room(2000.0));
        assert_eq!(l.clock.x, l.sep.right() + GAP);
        assert_eq!(l.hdr.right() + PAD_X, l.len);
        assert_eq!((l.date.w, l.tray.w), (0.0, 0.0));
        // What would open from the date opens from the clock.
        assert_eq!(l.rect_of(Hit::Date), Some(l.clock));
    }

    #[test]
    fn extra_cards_go_before_apps_do() {
        let mut p = parts(10, None);
        p.extra = vec![(Card::Uptime, 100.0), (Card::Batteries, 100.0)];
        p.search = 150.0;
        let usual = Layout::new(&parts(10, None), room(2000.0)).len;
        let l = Layout::new(&p, room(usual + 110.0));
        assert_eq!(l.apps.len(), 10);
        assert_eq!((l.extra.len(), l.search.w), (1, 0.0));
        assert_eq!(l.extra[0].0, Card::Batteries);
        assert!(l.len <= usual + 110.0);
        let none = Layout::new(&p, room(usual));
        assert!(none.extra.is_empty() && none.apps.len() == 10);
    }

    #[test]
    fn start_may_go_and_a_place_to_search_come() {
        let mut p = parts(3, None);
        let usual = Layout::new(&p, room(2000.0));
        p.no_start = true;
        let l = Layout::new(&p, room(2000.0));
        assert_eq!(l.apps[0].x, PAD_X);
        assert_eq!(l.len, usual.len - TILE - APP_GAP);
        assert_eq!(l.hit(PAD_X + 1.0, 20.0), Some(Hit::App(0)));
        (p.no_start, p.search) = (false, 150.0);
        let l = Layout::new(&p, room(2000.0));
        assert_eq!(l.search.x, l.start.right() + APP_GAP);
        assert_eq!(l.apps[0].x, l.search.right() + GAP);
        assert_eq!(l.hit(l.search.x + 1.0, 20.0), Some(Hit::Search));
        // With no apps and nothing at all.
        p.apps.clear();
        let l = Layout::new(&p, room(2000.0));
        assert_eq!(l.sep.x, l.search.right() + GAP);
        let none = Parts {
            no_start: true,
            no_tray: true,
            ..Default::default()
        };
        let l = Layout::new(&none, room(2000.0));
        assert!(l.len > 0.0 && l.rect_of(Hit::Clock).is_some());
    }

    #[test]
    fn a_line_parts_the_pinned_apps() {
        let mut p = parts(4, None);
        let usual = Layout::new(&p, room(2000.0));
        (p.split, p.apart) = (Some(2), 4.0);
        let l = Layout::new(&p, room(2000.0));
        let line = l.split.unwrap();
        assert!(line.x > l.apps[1].right() && line.right() < l.apps[2].x);
        let middle = (l.apps[1].right() + l.apps[2].x) / 2.0;
        assert!((line.x - middle).abs() <= 1.5, "{line:?} {middle}");
        assert_eq!(l.len, usual.len + SPLIT_W + 4.0 * 4.0);
        p.split = Some(4); // nothing after it
        assert!(Layout::new(&p, room(2000.0)).split.is_none());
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
        // Then icons, and only then some of the apps go.
        p.apps = vec![(72.0, 180.0); 9];
        let full = Layout::new(&p, room(1000.0));
        assert_eq!(full.apps.len(), 9);
        assert!(full.apps.iter().all(|r| r.w == TILE) && full.len <= 1000.0);
    }

    /// Whatever is on the dock and however little room there is: nothing lies on anything.
    #[test]
    fn any_dock_is_laid_out() {
        use crate::fuzz::{Rng, rounds};
        for seed in 0..rounds(500) {
            let mut g = Rng::new(seed);
            let mut some = |n: usize| {
                if g.one_in(3) {
                    0.0
                } else {
                    20.0 + g.below(n) as f32
                }
            };
            let mut p = Parts {
                media: some(200),
                pc: some(150),
                volume: some(80),
                date: some(100),
                clock: some(120),
                search: some(200),
                ..Parts::default()
            };
            let extra = [
                Card::Batteries,
                Card::Speed,
                Card::Locks,
                Card::Focus,
                Card::Uptime,
            ];
            p.extra = extra.iter().map(|c| (*c, some(80))).collect();
            let n = g.below(40);
            p.apps = (0..n)
                .map(|_| {
                    let short = TILE + g.below(30) as f32;
                    (short, short + g.below(150) as f32)
                })
                .collect();
            p.tray_icons = g.below(8);
            p.language = g.one_in(2);
            p.hdr = [None, Some(true), Some(false)][g.below(3)];
            p.desktop = g.one_in(2);
            p.apart = g.below(10) as f32;
            p.split = g.one_in(2).then(|| g.below(n + 2));
            (p.no_start, p.no_tray) = (g.one_in(3), g.one_in(3));
            (p.no_network, p.no_volume) = (g.one_in(3), g.one_in(3));
            p.media_buttons = g.one_in(2);
            if g.one_in(2) {
                let mut order = Card::ALL.to_vec();
                for i in 0..order.len() {
                    let j = g.below(order.len());
                    order.swap(i, j);
                }
                p.order = order;
            }
            let room = Room {
                len: g.below(3000) as f32,
                upright: g.one_in(3),
                bar: g.one_in(2),
                start: g.one_in(2),
                other: false,
            };
            let l = Layout::new(&p, room);
            let mut all = vec![l.start, l.search, l.sep, l.media, l.tray, l.language, l.pc];
            all.extend([l.volume, l.hdr, l.date, l.clock]);
            all.extend(l.apps.iter().chain(&l.tray_icons).copied());
            all.extend(l.extra.iter().map(|e| e.1).chain(l.split));
            all.retain(|r| r.w > 0.0);
            let (w, h) = l.size();
            let along = |r: &Rect| match room.upright {
                true => (r.y, r.bottom()),
                false => (r.x, r.right()),
            };
            all.sort_by(|a, b| along(a).0.total_cmp(&along(b).0));
            for r in &all {
                assert!(r.x >= 0.0 && r.y >= 0.0, "{seed} {r:?}");
                assert!(
                    r.right() <= w + 0.5 && r.bottom() <= h + 0.5,
                    "{seed} {r:?} {w} {h}"
                );
            }
            for two in all.windows(2) {
                assert!(
                    along(&two[0]).1 <= along(&two[1]).0 + 0.5,
                    "{seed} {two:?} {p:?}"
                );
            }
            // All there is room for is there, and takes no more.
            let bare = Layout::new(
                &Parts {
                    apps: Vec::new(),
                    ..p.clone()
                },
                room,
            );
            if !l.apps.is_empty() || bare.len <= room.len {
                assert!(l.len <= room.len + 0.5, "{seed} {} {room:?}", l.len);
            }
            if Layout::fits(&p, room) {
                assert_eq!(l.apps.len(), n, "{seed}");
            }
            for stop in l.stops() {
                let r = l.rect_of(stop).unwrap();
                let hit = l.hit(r.x + r.w / 2.0, r.y + r.h / 2.0);
                assert!(hit.is_some(), "{seed} {stop:?}");
            }
        }
    }
}
