//! Settings > Display: the displays as they are arranged, and for the chosen one its
//! resolution, refresh rate, orientation, scale (read only), main display and HDR.
//!
//! A change of mode, orientation or main display takes effect at once and must be confirmed:
//! a banner counts down from 15 seconds and the old setting comes back unless the user
//! clicks "Keep changes", as in Windows, so a mode the monitor cannot show never leaves the
//! user with a black screen. HDR needs no countdown (the picture stays visible either way).
//!
//! PARTIAL: scale cannot be changed here (Windows has no documented API for it). Below, what
//! else there is to a display ([`crate::display_more`]); colors that are tried out there are
//! counted down for in the same way.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextLook, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, FONT, FONT_DISPLAY, FONT_ICONS, MUTED, TEXT};
use crow_ui::stops;
use crow_win32::Win;
use crow_win32::display::{self, Mode, Orientation, Output, Project};

use crate::display_more::{CONTRASTS, More, Open};
use crate::page::{Act, ListPage, Note, Page, Stop};

/// Seconds before an unconfirmed change is undone.
const KEEP: Duration = Duration::from_secs(15);

const ROW_H: f32 = 64.0;
const GAP: f32 = 8.0;
const HEAD: f32 = 36.0;
const PICTURE_H: f32 = 190.0;
const PILL_H: f32 = 32.0;
const BANNER_H: f32 = 72.0;

const LINKS: [(&str, Act); 3] = [
    ("Night light", Act::Go(crate::SEC_NIGHT)),
    ("Text size", Act::Go(crate::SEC_ACCESS)),
    ("Gaming & graphics", Act::Go(crate::SEC_GAMING)),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum List {
    Sizes,
    Rates,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Select(usize),
    Expand(List),
    Size(usize),
    Rate(u32),
    Orient(Orientation),
    Scale,
    Project(Project),
    MakePrimary,
    Hdr,
    Link(usize),
    Keep,
    Revert,
    /// A text sample.
    Sample(usize),
    /// Something below.
    More(usize),
}

const MORE: usize = 1_000_000;

impl Hit {
    /// As a page's number of it.
    fn code(self) -> usize {
        let place = |all: &[Orientation], o| all.iter().position(|x| *x == o).unwrap_or(0);
        match self {
            Hit::Expand(List::Sizes) => 1,
            Hit::Expand(List::Rates) => 2,
            Hit::Scale => 3,
            Hit::MakePrimary => 4,
            Hit::Hdr => 5,
            Hit::Keep => 6,
            Hit::Revert => 7,
            Hit::Select(i) => 1000 + i,
            Hit::Size(i) => 2000 + i,
            Hit::Orient(o) => 3000 + place(&Orientation::ALL, o),
            Hit::Project(p) => 4000 + Project::ALL.iter().position(|x| *x == p).unwrap_or(0),
            Hit::Link(i) => 5000 + i,
            Hit::Sample(i) => 6000 + i,
            Hit::Rate(hz) => 100_000 + hz as usize,
            Hit::More(i) => MORE + i,
        }
    }

    fn of(code: usize) -> Option<Self> {
        if let Some(i) = code.checked_sub(MORE) {
            return Some(Hit::More(i));
        }
        if let Some(hz) = code.checked_sub(100_000) {
            return Some(Hit::Rate(hz as u32));
        }
        let i = code % 1000;
        Some(match code / 1000 {
            0 => match i {
                1 => Hit::Expand(List::Sizes),
                2 => Hit::Expand(List::Rates),
                3 => Hit::Scale,
                4 => Hit::MakePrimary,
                5 => Hit::Hdr,
                6 => Hit::Keep,
                7 => Hit::Revert,
                _ => return None,
            },
            1 => Hit::Select(i),
            2 => Hit::Size(i),
            3 => Hit::Orient(*Orientation::ALL.get(i)?),
            4 => Hit::Project(*Project::ALL.get(i)?),
            5 => Hit::Link(i),
            6 => Hit::Sample(i),
            _ => return None,
        })
    }
}

/// How to put things back if the user does not keep a change.
#[derive(Clone, Debug)]
enum Undo {
    Mode {
        device: String,
        mode: Mode,
        orientation: Orientation,
    },
    Primary {
        device: String,
    },
    Project(Project),
}

struct Pending {
    /// Besides the colors that are tried out, if they are.
    undo: Option<Undo>,
    until: Instant,
}

impl Pending {
    fn of(undo: Undo) -> Self {
        Self {
            undo: Some(undo),
            until: Instant::now() + KEEP,
        }
    }

    /// Seconds left.
    fn left(&self) -> u64 {
        let left = self.until.saturating_duration_since(Instant::now());
        left.as_secs_f32().ceil() as u64
    }
}

struct Styles {
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    value: TextStyle,
    pill: TextStyle,
    number: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
    sample: TextStyle,
}

pub struct DisplayPage {
    outputs: Vec<Output>,
    selected: usize,
    expanded: Option<List>,
    pending: Option<Pending>,
    /// How more than one display is used.
    project: Option<Project>,
    st: Styles,
    more: ListPage<More>,
    win: Option<Win>,
    /// The text samples, and what they were made for.
    samples: RefCell<Option<(SampleKey, Vec<Image>)>>,
}

/// ClearType, its order, the size in hundredths and the scale in percent.
type SampleKey = (bool, bool, (i32, i32), u32);

/// Rectangles of everything on the page, from one layout pass.
struct Layout {
    picture: Rect,
    screens: Vec<Rect>,
    sizes_row: Rect,
    size_pills: Vec<Rect>,
    rates_row: Rect,
    rate_pills: Vec<(u32, Rect)>,
    orient_row: Rect,
    orient_pills: Vec<(Orientation, Rect)>,
    scale_row: Rect,
    project_row: Rect,
    project_pills: Vec<(Project, Rect)>,
    primary_row: Rect,
    hdr_row: Rect,
    /// The card with pictures, when something needs one.
    card: Option<Rect>,
    more: Rect,
    links: Vec<Rect>,
    heads: Vec<(f32, &'static str)>,
    bottom: f32,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn orientation_label(o: Orientation) -> &'static str {
    match o {
        Orientation::Landscape => "Landscape",
        Orientation::Portrait => "Portrait",
        Orientation::LandscapeFlipped => "Landscape (flipped)",
        Orientation::PortraitFlipped => "Portrait (flipped)",
    }
}

/// How much of a row the text needs before its pills go below it.
const TEXT_ROOM: f32 = 180.0;

/// A row with pills of these widths at its right: beside its text where they leave it room,
/// else below it, in a row that is taller for them.
fn pills_row(row: Rect, widths: &[f32]) -> (Rect, Vec<Rect>) {
    let total = widths.iter().sum::<f32>() + 4.0 * (widths.len().max(1) - 1) as f32;
    let below = row.w - 14.0 - total - 28.0 < TEXT_ROOM;
    let (row, y) = match below {
        true => (
            Rect::new(row.x, row.y, row.w, ROW_H + 36.0),
            row.y + ROW_H - 8.0,
        ),
        false => (row, row.y + (ROW_H - 30.0) / 2.0),
    };
    let mut x = row.right() - 14.0 - total;
    let rects = widths.iter().map(|&w| {
        let r = Rect::new(x, y, w, 30.0);
        x += w + 4.0;
        r
    });
    (row, rects.collect())
}

/// Where the text of a row whose first pill is `first` ends.
fn beside(row: Rect, first: Option<Rect>) -> f32 {
    first
        .filter(|p| p.y < row.y + ROW_H / 2.0)
        .map_or(row.right(), |p| p.x)
}

/// The number Windows gives a display ("\\.\DISPLAY2" is 2), or its place in the list.
fn number(o: &Output, i: usize) -> String {
    let digits: String = o
        .device
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if digits.is_empty() {
        (i + 1).to_string()
    } else {
        digits
    }
}

/// "16:9", "21:9" and so on, for sizes in the usual ratios.
fn aspect(w: u32, h: u32) -> Option<&'static str> {
    let r = w as f32 / h.max(1) as f32;
    [
        (16.0 / 9.0, "16:9"),
        (16.0 / 10.0, "16:10"),
        (4.0 / 3.0, "4:3"),
        (5.0 / 4.0, "5:4"),
        (64.0 / 27.0, "21:9"),
        (43.0 / 18.0, "21:9"),
        (32.0 / 9.0, "32:9"),
        (9.0 / 16.0, "9:16"),
        (10.0 / 16.0, "10:16"),
    ]
    .iter()
    .find(|(v, _)| (r - v).abs() < 0.02)
    .map(|(_, l)| *l)
}

impl DisplayPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let mut p = Self {
            outputs: Vec::new(),
            selected: 0,
            expanded: None,
            pending: None,
            project: None,
            st: Styles {
                head: r.text_style(FONT, 13.0, S, Align::Leading)?,
                title: r.text_style(FONT, 13.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                value: r.text_style(FONT, 12.5, N, Align::Trailing)?,
                pill: r.text_style(FONT, 12.0, S, Align::Center)?,
                number: r.text_style(FONT_DISPLAY, 28.0, S, Align::Center)?,
                glyph: r.text_style(FONT_ICONS, 12.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
                sample: r.text_style(FONT, 12.0, N, Align::Leading)?.wrapped()?,
            },
            more: ListPage::new(r, More::new(win))?,
            win,
            samples: RefCell::new(None),
        };
        p.read();
        Ok(p)
    }

    /// Reads the displays again, keeping the chosen one when it is still there.
    fn read(&mut self) {
        let keep = self.outputs.get(self.selected).map(|o| o.device.clone());
        self.outputs = display::outputs();
        self.project = display::project();
        self.selected = keep
            .and_then(|d| self.outputs.iter().position(|o| o.device == d))
            .unwrap_or(0);
        self.chosen();
    }

    /// Tells what is below which display it is about.
    fn chosen(&mut self) {
        if let Some(o) = self.outputs.get(self.selected) {
            self.more.source.choose(&o.device);
        }
        self.more.reload();
    }

    fn output(&self) -> Option<&Output> {
        self.outputs.get(self.selected)
    }

    /// After anything: colors may be tried out now, and a change that waits to be kept is
    /// counted down for.
    fn count(&mut self) {
        if self.more.source.tried && self.pending.is_none() {
            self.pending = Some(Pending {
                undo: None,
                until: Instant::now() + KEEP,
            });
        }
        if let (Some(_), Some(win)) = (&self.pending, self.win) {
            win.set_timer(crate::TIMER_PAGE, 1000);
        }
    }

    fn sizes(&self) -> Vec<(u32, u32)> {
        self.output()
            .map(|o| display::sizes(&o.modes))
            .unwrap_or_default()
    }

    fn rates(&self) -> Vec<u32> {
        self.output()
            .map(|o| display::rates_at(&o.modes, o.current.width, o.current.height))
            .unwrap_or_default()
    }

    /// Pills laid out in rows below a row, starting at `y`; returns their rectangles and the
    /// y below them.
    fn grid(area: Rect, y: f32, n: usize, w: f32) -> (Vec<Rect>, f32) {
        if n == 0 {
            return (Vec::new(), y);
        }
        let inner = area.w - 28.0;
        let cols = ((inner + 6.0) / (w + 6.0)).floor().max(1.0) as usize;
        let rects = (0..n)
            .map(|i| {
                let (row, col) = (i / cols, i % cols);
                Rect::new(
                    area.x + 14.0 + col as f32 * (w + 6.0),
                    y + 10.0 + row as f32 * (PILL_H + 6.0),
                    w,
                    PILL_H,
                )
            })
            .collect();
        let rows = n.div_ceil(cols) as f32;
        (rects, y + 10.0 + rows * (PILL_H + 6.0) + 4.0)
    }

    fn layout(&self, area: Rect) -> Layout {
        let mut y = area.y;
        if self.pending.is_some() {
            y += BANNER_H + GAP;
        }
        let picture = Rect::new(area.x, y, area.w, PICTURE_H);
        let screens = self.screen_rects(picture);
        y += PICTURE_H + GAP;
        let mut heads = vec![(y, "Scale & layout")];
        y += HEAD;

        let sizes_row = Rect::new(area.x, y, area.w, ROW_H);
        y += ROW_H;
        let (size_pills, after) = if self.expanded == Some(List::Sizes) {
            Self::grid(area, y, self.sizes().len(), 132.0)
        } else {
            (Vec::new(), y)
        };
        y = after + GAP;

        let rates_row = Rect::new(area.x, y, area.w, ROW_H);
        y += ROW_H;
        let rates = self.rates();
        let (rate_rects, after) = if self.expanded == Some(List::Rates) {
            Self::grid(area, y, rates.len(), 84.0)
        } else {
            (Vec::new(), y)
        };
        let rate_pills = rates.into_iter().zip(rate_rects).collect();
        y = after + GAP;

        // In a small window the text of the row gets its share.
        let widths = match area.w < 620.0 {
            true => [78.0, 62.0, 124.0, 108.0],
            false => [92.0, 82.0, 142.0, 128.0],
        };
        let (orient_row, at) = pills_row(Rect::new(area.x, y, area.w, ROW_H), &widths);
        let orient_pills = Orientation::ALL.iter().copied().zip(at).collect();
        y += orient_row.h + GAP;

        let scale_row = Rect::new(area.x, y, area.w, ROW_H);
        y += ROW_H + GAP;
        heads.push((y, "Multiple displays and HDR"));
        y += HEAD;
        let (project_row, at) = pills_row(Rect::new(area.x, y, area.w, ROW_H), &[104.0; 4]);
        let project_pills = Project::ALL.into_iter().zip(at).collect();
        y += project_row.h + GAP;
        let primary_row = Rect::new(area.x, y, area.w, ROW_H);
        y += ROW_H + GAP;
        let hdr_row = Rect::new(area.x, y, area.w, ROW_H);
        y += ROW_H + GAP;
        let more = Rect::new(area.x, y, area.w, area.h);
        let card = self.more.room(more);
        y += self.more.height(more);
        heads.push((y, "Related settings"));
        y += HEAD;
        let lw = (area.w - 2.0 * 8.0) / 3.0;
        let links = (0..LINKS.len())
            .map(|i| Rect::new(area.x + i as f32 * (lw + 8.0), y, lw, 40.0))
            .collect();
        y += 40.0 + 16.0;
        Layout {
            picture,
            screens,
            sizes_row,
            size_pills,
            rates_row,
            rate_pills,
            orient_row,
            orient_pills,
            scale_row,
            project_row,
            project_pills,
            primary_row,
            hdr_row,
            card,
            more,
            links,
            heads,
            bottom: y,
        }
    }

    /// The displays drawn in their arrangement, scaled to fit the picture card.
    fn screen_rects(&self, card: Rect) -> Vec<Rect> {
        if self.outputs.is_empty() {
            return Vec::new();
        }
        let bounds = |o: &Output| {
            (
                o.position.0 as f32,
                o.position.1 as f32,
                (o.position.0 + o.current.width as i32) as f32,
                (o.position.1 + o.current.height as i32) as f32,
            )
        };
        let (mut l, mut t, mut r, mut b) = bounds(&self.outputs[0]);
        for o in &self.outputs[1..] {
            let (ol, ot, or, ob) = bounds(o);
            (l, t, r, b) = (l.min(ol), t.min(ot), r.max(or), b.max(ob));
        }
        let box_w = card.w - 48.0;
        let box_h = card.h - 64.0;
        let s = (box_w / (r - l).max(1.0)).min(box_h / (b - t).max(1.0));
        let (w, h) = ((r - l) * s, (b - t) * s);
        let (ox, oy) = (
            card.x + (card.w - w) / 2.0,
            card.y + 16.0 + (box_h - h) / 2.0,
        );
        self.outputs
            .iter()
            .map(|o| {
                let (ol, ot, or, ob) = bounds(o);
                Rect::new(
                    ox + (ol - l) * s,
                    oy + (ot - t) * s,
                    (or - ol) * s,
                    (ob - ot) * s,
                )
                .inset(3.0, 3.0)
            })
            .collect()
    }

    fn banner(area: Rect) -> (Rect, Rect, Rect) {
        let b = Rect::new(area.x, area.y, area.w, BANNER_H);
        let revert = Rect::new(
            b.right() - 14.0 - 96.0,
            b.y + (BANNER_H - 34.0) / 2.0,
            96.0,
            34.0,
        );
        let keep = Rect::new(revert.x - 8.0 - 128.0, revert.y, 128.0, 34.0);
        (b, keep, revert)
    }

    fn button(row: Rect, w: f32) -> Rect {
        Rect::new(
            row.right() - 14.0 - w,
            row.y + (ROW_H - 32.0) / 2.0,
            w,
            32.0,
        )
    }

    fn switch(row: Rect) -> Rect {
        Rect::new(
            row.right() - 16.0 - 44.0,
            row.y + (ROW_H - 22.0) / 2.0,
            44.0,
            22.0,
        )
    }

    /// The text samples in their card.
    fn sample_rects(card: Rect) -> Vec<Rect> {
        let (w, h) = ((card.w - 4.0 * 10.0) / 3.0, (card.h - 3.0 * 10.0) / 2.0);
        (0..CONTRASTS.len())
            .map(|i| {
                let (row, col) = ((i / 3) as f32, (i % 3) as f32);
                let x = card.x + 10.0 + col * (w + 10.0);
                // On whole pixels of most displays: what blurs a sample is no sample.
                Rect::new(
                    x.round(),
                    (card.y + 10.0 + row * (h + 10.0)).round(),
                    w.floor(),
                    h.floor(),
                )
            })
            .collect()
    }

    /// `area` is the scrolled page area; the banner stays at the top of the page's part of
    /// the window, however it is scrolled.
    fn find(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        if self.pending.is_some() {
            let fixed = Rect::new(area.x, crate::PAGE_Y, area.w, area.h);
            let (b, keep, revert) = Self::banner(fixed);
            if keep.contains(x, y) {
                return Some(Hit::Keep);
            }
            if revert.contains(x, y) {
                return Some(Hit::Revert);
            }
            if b.contains(x, y) {
                return None;
            }
        }
        let l = self.layout(area);
        if let Some(i) = l.screens.iter().position(|r| r.contains(x, y)) {
            return Some(Hit::Select(i));
        }
        if let Some(i) = l.size_pills.iter().position(|r| r.contains(x, y)) {
            return Some(Hit::Size(i));
        }
        if let Some((hz, _)) = l.rate_pills.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::Rate(*hz));
        }
        if let Some((o, _)) = l.orient_pills.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::Orient(*o));
        }
        if l.sizes_row.contains(x, y) {
            return Some(Hit::Expand(List::Sizes));
        }
        if l.rates_row.contains(x, y) {
            return Some(Hit::Expand(List::Rates));
        }
        if Self::button(l.scale_row, 150.0).contains(x, y) {
            return Some(Hit::Scale);
        }
        if let Some((p, _)) = l.project_pills.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::Project(*p));
        }
        if Self::button(l.primary_row, 196.0).contains(x, y) {
            return Some(Hit::MakePrimary);
        }
        if l.hdr_row.contains(x, y) {
            return Some(Hit::Hdr);
        }
        if let (Open::Text, Some(card)) = (self.more.source.open, l.card) {
            let all = Self::sample_rects(card);
            if let Some(i) = all.iter().position(|r| r.contains(x, y)) {
                return Some(Hit::Sample(i));
            }
        }
        if let Some(i) = l.links.iter().position(|r| r.contains(x, y)) {
            return Some(Hit::Link(i));
        }
        self.more.hit(l.more, x, y).map(Hit::More)
    }

    /// Applies a click; returns a message to show (text, is error), if any.
    fn apply(&mut self, hit: Hit) -> Option<(String, bool)> {
        let err =
            |what: &str, e: crow_win32::Error| Some((format!("{what}: {}", e.message()), true));
        match hit {
            Hit::Select(i) => {
                if i < self.outputs.len() && i != self.selected {
                    self.selected = i;
                    self.expanded = None;
                    self.chosen();
                }
                None
            }
            Hit::Expand(l) => {
                self.expanded = if self.expanded == Some(l) {
                    None
                } else {
                    Some(l)
                };
                None
            }
            Hit::Size(i) => {
                let o = self.output()?.clone();
                let (w, h) = *self.sizes().get(i)?;
                // Keep the refresh rate when the new size offers it, else take the highest.
                let rates = display::rates_at(&o.modes, w, h);
                let hz = if rates.contains(&o.current.hz) {
                    o.current.hz
                } else {
                    *rates.first()?
                };
                self.expanded = None;
                self.change_mode(
                    &o,
                    Mode {
                        width: w,
                        height: h,
                        hz,
                    },
                    o.orientation,
                )
            }
            Hit::Rate(hz) => {
                let o = self.output()?.clone();
                self.expanded = None;
                self.change_mode(&o, Mode { hz, ..o.current }, o.orientation)
            }
            Hit::Orient(to) => {
                let o = self.output()?.clone();
                if to == o.orientation {
                    return None;
                }
                let mut mode = o.current;
                if to.rotated() != o.orientation.rotated() {
                    (mode.width, mode.height) = (mode.height, mode.width);
                }
                self.change_mode(&o, mode, to)
            }
            Hit::Project(p) => {
                if self.project == Some(p) {
                    return None;
                }
                let before = self.project;
                let r = display::set_project(p);
                self.read();
                match (r, before) {
                    (Ok(()), Some(before)) => {
                        self.pending = Some(Pending::of(Undo::Project(before)));
                        None
                    }
                    (Ok(()), None) => None,
                    (Err(e), _) => err("Can't change that", e),
                }
            }
            Hit::MakePrimary => {
                let o = self.output()?.clone();
                if o.primary {
                    return None;
                }
                let old = self.outputs.iter().find(|x| x.primary)?.device.clone();
                let r = display::set_primary(&o.device);
                self.read();
                match r {
                    Ok(()) => {
                        self.pending = Some(Pending::of(Undo::Primary { device: old }));
                        None
                    }
                    Err(e) => err("Can't change the main display", e),
                }
            }
            Hit::Hdr => {
                let o = self.output()?;
                let hdr = o.hdr?;
                if !hdr.supported {
                    return Some(("This display does not support HDR.".into(), true));
                }
                let r = display::set_hdr(&hdr, !hdr.enabled);
                self.read();
                r.err().and_then(|e| err("Can't change HDR", e))
            }
            Hit::Scale | Hit::Link(_) | Hit::More(_) => None, // [`Page::click`] does it
            Hit::Sample(i) => self.more.source.sample(i),
            Hit::Keep => {
                self.pending = None;
                let note = match self.more.source.tried {
                    true => self.more.source.keep_colors(),
                    false => None,
                };
                note.or(Some(("Kept the new display settings.".into(), false)))
            }
            Hit::Revert => self.revert(),
        }
    }

    fn change_mode(
        &mut self,
        o: &Output,
        mode: Mode,
        orientation: Orientation,
    ) -> Option<(String, bool)> {
        if mode == o.current && orientation == o.orientation {
            return None;
        }
        // A second change while one is pending keeps the first undo: "Revert" goes back to
        // what was there before any of them.
        let prev = self.pending.take();
        let undo = prev.as_ref().and_then(|p| p.undo.clone());
        let undo = undo.unwrap_or_else(|| Undo::Mode {
            device: o.device.clone(),
            mode: o.current,
            orientation: o.orientation,
        });
        let r = display::set_mode(&o.device, mode, orientation);
        self.read();
        match r {
            Ok(()) => {
                self.pending = Some(Pending::of(undo));
                None
            }
            Err(e) => {
                self.pending = prev; // nothing changed: an earlier countdown goes on
                Some((format!("Can't change the display: {}", e.message()), true))
            }
        }
    }

    fn revert(&mut self) -> Option<(String, bool)> {
        let p = self.pending.take()?;
        if self.more.source.tried {
            self.more.source.revert_colors();
        }
        let r = match &p.undo {
            None => Ok(()),
            Some(Undo::Mode {
                device,
                mode,
                orientation,
            }) => display::set_mode(device, *mode, *orientation),
            Some(Undo::Primary { device }) => display::set_primary(device),
            Some(Undo::Project(p)) => display::set_project(*p),
        };
        self.read();
        Some(match r {
            Ok(()) => ("Went back to the previous display settings.".into(), false),
            Err(e) => (
                format!("Couldn't go back to the previous settings: {}", e.message()),
                true,
            ),
        })
    }

    /// For `--snapshot`: a countdown and the rate list open, without changing anything.
    fn demo(&mut self) {
        if let Some(o) = self.output() {
            self.pending = Some(Pending::of(Undo::Mode {
                device: o.device.clone(),
                mode: o.current,
                orientation: o.orientation,
            }));
        }
        self.expanded = Some(List::Rates);
    }

    fn row_text(&self, c: &mut Canvas<'_>, r: Rect, title: &str, sub: &str, right: f32) {
        c.text(
            &utf16(title),
            &self.st.title,
            Rect::new(r.x + 18.0, r.y + 12.0, right - r.x - 28.0, 22.0),
            TEXT,
        );
        c.text(
            &utf16(sub),
            &self.st.sub,
            Rect::new(r.x + 18.0, r.y + 34.0, right - r.x - 28.0, 18.0),
            MUTED,
        );
    }

    fn pill(&self, c: &mut Canvas<'_>, r: Rect, label: &str, on: bool, hover: bool) {
        let bg = if on {
            ACCENT
        } else if hover {
            CARD_HOVER
        } else {
            Color::rgba(255, 255, 255, 0.06)
        };
        c.fill_round_rect(r, 8.0, bg);
        c.text(
            &utf16(label),
            &self.st.pill,
            r,
            if on { TEXT } else { MUTED },
        );
    }

    /// A row that opens a list: value on the right, then a chevron.
    /// `text` is (title, subtitle, value); `state` is (open, hovered).
    fn expander(&self, c: &mut Canvas<'_>, r: Rect, text: [&str; 3], state: (bool, bool)) {
        let [title, sub, value] = text;
        let (open, hover) = state;
        c.fill_round_rect(r, 12.0, if hover { CARD_HOVER } else { CARD });
        let chevron = Rect::new(r.right() - 40.0, r.y, 24.0, r.h);
        let vr = Rect::new(chevron.x - 220.0, r.y, 212.0, r.h);
        self.row_text(c, r, title, sub, vr.x);
        c.text(&utf16(value), &self.st.value, vr, TEXT);
        c.text(
            &utf16(if open { "\u{E70E}" } else { "\u{E70D}" }),
            &self.st.glyph,
            chevron,
            MUTED,
        );
    }

    /// What to set the colors by: grays that should look alike, and ones that should not.
    fn draw_pattern(c: &mut Canvas<'_>, card: Rect) {
        let gray = |v: u8| Color::rgba(v, v, v, 1.0);
        c.fill_round_rect(card, 12.0, Color::rgba(0, 0, 0, 1.0));
        let r = card.inset(12.0, 12.0);
        // Lines of black and white, and the gray they make together at a gamma of 2.2.
        let big = Rect::new(r.x, r.y, r.h, r.h);
        let mut y = big.y.round();
        while y < big.bottom() {
            c.fill_rect(Rect::new(big.x, y, big.w, 1.0), gray(255));
            y += 2.0;
        }
        c.fill_rect(big.inset(big.w / 4.0, big.h / 4.0), gray(186));
        // Every step from black to white, then the darkest, then the lightest.
        let x = big.right() + 16.0;
        let w = r.right() - x;
        let h = (r.h - 16.0) / 3.0;
        let row = |c: &mut Canvas<'_>, k: usize, all: &[u8]| {
            let one = w / all.len() as f32;
            for (i, v) in all.iter().enumerate() {
                let y = r.y + k as f32 * (h + 8.0);
                let (left, right) = (x + i as f32 * one, x + (i + 1) as f32 * one);
                let (left, right) = (left.round(), right.round());
                c.fill_rect(Rect::new(left, y, right - left, h), gray(*v));
            }
        };
        let steps: Vec<u8> = (0..16).map(|i| i * 17).collect();
        row(c, 0, &steps);
        row(c, 1, &[0, 4, 8, 12, 16, 20, 24, 32]);
        row(c, 2, &[255, 252, 249, 246, 242, 238, 232, 224]);
    }

    /// The text samples, drawn as Windows would draw them.
    fn draw_samples(&self, c: &mut Canvas<'_>, r: &Renderer, card: Rect, hover: Option<Hit>) {
        c.fill_round_rect(card, 12.0, CARD);
        let rects = Self::sample_rects(card);
        let Some(first) = rects.first() else { return };
        let look = self.more.source.look;
        let dpi = self.win.map_or(96, |w| w.dpi());
        let scale = dpi as f32 / 96.0;
        let key = (
            look.cleartype,
            look.bgr,
            (first.w as i32, first.h as i32),
            dpi,
        );
        let mut kept = self.samples.borrow_mut();
        if kept.as_ref().is_none_or(|(k, _)| *k != key) {
            let text = utf16(
                "The crow sat on the fence and looked at the 24 letters below, lit by a grey morning.",
            );
            let ink = Color::rgba(0, 0, 0, 1.0);
            let paper = Color::rgba(255, 255, 255, 1.0);
            let all = CONTRASTS.iter().filter_map(|contrast| {
                let how = TextLook {
                    cleartype: look.cleartype,
                    bgr: look.bgr,
                    gamma: *contrast as f32 / 1000.0,
                    contrast: 1.0 - (*contrast as f32 - 1000.0) / 1200.0,
                };
                r.text_sample((first.w, first.h), scale, paper, how, |c| {
                    let at = Rect::new(10.0, 12.0, first.w - 20.0, first.h);
                    c.text(&text, &self.st.sample, at, ink);
                })
                .ok()
            });
            *kept = Some((key, all.collect()));
        }
        let now = self.more.source.sample_now();
        for (i, (at, img)) in rects.iter().zip(kept.iter().flat_map(|k| &k.1)).enumerate() {
            c.image(img, *at, 1.0);
            if i == now {
                c.stroke_round_rect(at.inset(-2.0, -2.0), 3.0, ACCENT, 3.0);
            } else if hover == Some(Hit::Sample(i)) {
                c.stroke_round_rect(at.inset(-2.0, -2.0), 3.0, TEXT.with_alpha(0.6), 2.0);
            }
        }
    }

    fn draw_all(
        &self,
        c: &mut Canvas<'_>,
        r: &Renderer,
        area: Rect,
        fixed: Rect,
        hover: Option<Hit>,
    ) {
        let l = self.layout(area);
        let Some(o) = self.output() else {
            c.text(
                &utf16("No displays could be read."),
                &self.st.title,
                Rect::new(area.x, area.y, area.w, 40.0),
                MUTED,
            );
            return;
        };

        // The arrangement.
        c.fill_round_rect(l.picture, 14.0, CARD);
        for (i, (r, out)) in l.screens.iter().zip(&self.outputs).enumerate() {
            let sel = i == self.selected;
            let hov = hover == Some(Hit::Select(i));
            let fill = if sel {
                ACCENT.with_alpha(0.30)
            } else if hov {
                Color::rgba(255, 255, 255, 0.16)
            } else {
                Color::rgba(255, 255, 255, 0.10)
            };
            c.fill_round_rect(*r, 8.0, fill);
            c.stroke_round_rect(
                r.inset(0.5, 0.5),
                7.5,
                if sel {
                    ACCENT
                } else {
                    Color::rgba(255, 255, 255, 0.18)
                },
                if sel { 2.0 } else { 1.0 },
            );
            c.text(&utf16(&number(out, i)), &self.st.number, *r, TEXT);
            if out.primary {
                // A small star in the corner marks the main display.
                c.text(
                    &utf16("\u{E734}"),
                    &self.st.glyph,
                    Rect::new(r.x + 6.0, r.y + 6.0, 16.0, 16.0),
                    AMBER,
                );
            }
        }
        let caption = format!(
            "{}  ·  {}{}",
            o.name,
            o.device.trim_start_matches("\\\\.\\"),
            if o.primary { "  ·  Main display" } else { "" }
        );
        c.text(
            &utf16(&caption),
            &self.st.sub,
            Rect::new(
                l.picture.x + 18.0,
                l.picture.bottom() - 34.0,
                l.picture.w - 36.0,
                24.0,
            ),
            MUTED,
        );

        for (y, title) in &l.heads {
            c.text(
                &utf16(title),
                &self.st.head,
                Rect::new(area.x + 4.0, *y, area.w, HEAD),
                TEXT,
            );
        }

        // Resolution.
        let sizes = self.sizes();
        let best = o.recommended();
        let (w, h) = (o.current.width, o.current.height);
        let value = match aspect(w, h) {
            Some(a) => format!("{w} × {h}  ({a})"),
            None => format!("{w} × {h}"),
        };
        let sub = if best == Some((w, h)) {
            "The one this display is made for (recommended)".to_string()
        } else {
            match best {
                Some((nw, nh)) => format!("Recommended: {nw} × {nh}"),
                None => String::new(),
            }
        };
        self.expander(
            c,
            l.sizes_row,
            ["Display resolution", &sub, &value],
            (
                self.expanded == Some(List::Sizes),
                hover == Some(Hit::Expand(List::Sizes)),
            ),
        );
        for (i, (r, (sw, sh))) in l.size_pills.iter().zip(&sizes).enumerate() {
            let label = format!("{sw} × {sh}");
            self.pill(
                c,
                *r,
                &label,
                (*sw, *sh) == (w, h),
                hover == Some(Hit::Size(i)),
            );
        }

        // Refresh rate.
        let rates = self.rates();
        let sub = match rates.first() {
            Some(max) if *max == o.current.hz => "The highest at this resolution".to_string(),
            Some(max) => format!("Up to {max} Hz at this resolution"),
            None => String::new(),
        };
        self.expander(
            c,
            l.rates_row,
            ["Refresh rate", &sub, &format!("{} Hz", o.current.hz)],
            (
                self.expanded == Some(List::Rates),
                hover == Some(Hit::Expand(List::Rates)),
            ),
        );
        for (hz, r) in &l.rate_pills {
            self.pill(
                c,
                *r,
                &format!("{hz} Hz"),
                *hz == o.current.hz,
                hover == Some(Hit::Rate(*hz)),
            );
        }

        // Orientation.
        c.fill_round_rect(l.orient_row, 12.0, CARD);
        let first = beside(l.orient_row, l.orient_pills.first().map(|p| p.1));
        self.row_text(
            c,
            l.orient_row,
            "Display orientation",
            "Turn the picture for a rotated monitor",
            first,
        );
        for (or, r) in &l.orient_pills {
            self.pill(
                c,
                *r,
                orientation_label(*or),
                *or == o.orientation,
                hover == Some(Hit::Orient(*or)),
            );
        }

        // Scale (read only).
        c.fill_round_rect(l.scale_row, 12.0, CARD);
        let b = Self::button(l.scale_row, 150.0);
        self.row_text(
            c,
            l.scale_row,
            &format!("Scale: {}%", o.scale),
            "Windows lets only its own Settings change it; the size of text can be changed here",
            b.x,
        );
        c.fill_round_rect(
            b,
            8.0,
            if hover == Some(Hit::Scale) {
                CARD_HOVER
            } else {
                Color::rgba(255, 255, 255, 0.06)
            },
        );
        c.text(&utf16("Text size"), &self.st.button, b, TEXT);

        // Which displays show what (Win+P).
        c.fill_round_rect(l.project_row, 12.0, CARD);
        let first = beside(l.project_row, l.project_pills.first().map(|p| p.1));
        let sub = "What each one shows";
        self.row_text(c, l.project_row, "Displays", sub, first);
        for (p, r) in &l.project_pills {
            let label = match p {
                Project::First => "Only the first",
                Project::Duplicate => "The same",
                Project::Extend => "Extended",
                Project::Second => "Only the second",
            };
            let on = self.project == Some(*p);
            self.pill(c, *r, label, on, hover == Some(Hit::Project(*p)));
        }

        // Main display.
        c.fill_round_rect(l.primary_row, 12.0, CARD);
        let b = Self::button(l.primary_row, 196.0);
        let sub = if self.outputs.len() < 2 {
            "Only one display is connected"
        } else if o.primary {
            "This is the main display: the taskbar, sign-in and new windows start here"
        } else {
            "Make this the display the taskbar, sign-in and new windows start on"
        };
        self.row_text(c, l.primary_row, "Main display", sub, b.x);
        if !o.primary {
            c.fill_round_rect(
                b,
                8.0,
                if hover == Some(Hit::MakePrimary) {
                    ACCENT
                } else {
                    ACCENT.with_alpha(0.75)
                },
            );
            c.text(
                &utf16("Make this my main display"),
                &self.st.button,
                b,
                TEXT,
            );
        } else {
            c.text(
                &utf16("Main display"),
                &self.st.value,
                Rect::new(b.x, b.y, b.w - 4.0, b.h),
                MUTED,
            );
        }

        // HDR.
        let hov = hover == Some(Hit::Hdr);
        c.fill_round_rect(l.hdr_row, 12.0, if hov { CARD_HOVER } else { CARD });
        let sw = Self::switch(l.hdr_row);
        let (on, sub) = match o.hdr {
            Some(h) if h.supported => (
                h.enabled,
                "Brighter, more detailed picture in HDR games, videos and apps",
            ),
            Some(_) => (false, "This display does not support HDR"),
            None => (false, "HDR state unavailable for this display"),
        };
        self.row_text(c, l.hdr_row, "Use HDR", sub, sw.x);
        if o.hdr.is_some_and(|h| h.supported) {
            c.fill_round_rect(
                sw,
                11.0,
                if on {
                    ACCENT
                } else {
                    Color::rgba(255, 255, 255, 0.16)
                },
            );
            let kx = if on { sw.right() - 11.0 } else { sw.x + 11.0 };
            c.fill_ellipse(kx, sw.y + 11.0, 8.0, 8.0, TEXT);
        }

        let below = match hover {
            Some(Hit::More(h)) => Some(h),
            _ => None,
        };
        self.more.draw(c, r, l.more, fixed, below);
        match (self.more.source.open, l.card) {
            (Open::Colors, Some(card)) => Self::draw_pattern(c, card),
            (Open::Text, Some(card)) => self.draw_samples(c, r, card, hover),
            _ => {}
        }

        for (i, r) in l.links.iter().enumerate() {
            let bg = if hover == Some(Hit::Link(i)) {
                CARD_HOVER
            } else {
                CARD
            };
            c.fill_round_rect(*r, 10.0, bg);
            c.text(&utf16(LINKS[i].0), &self.st.button, *r, TEXT);
        }

        // The countdown, over everything, where it was when the change was made.
        if let Some(p) = &self.pending {
            let (b, keep, revert) = Self::banner(fixed);
            c.fill_round_rect(b, 14.0, Color::rgba(40, 40, 46, 0.98));
            c.stroke_round_rect(b.inset(0.5, 0.5), 13.5, ACCENT.with_alpha(0.6), 1.0);
            self.row_text(
                c,
                Rect::new(b.x, b.y + 4.0, b.w, b.h),
                "Keep these display settings?",
                &format!(
                    "Going back to the previous settings in {} second{}",
                    p.left(),
                    if p.left() == 1 { "" } else { "s" }
                ),
                keep.x,
            );
            c.fill_round_rect(
                keep,
                8.0,
                if hover == Some(Hit::Keep) {
                    ACCENT
                } else {
                    ACCENT.with_alpha(0.85)
                },
            );
            c.text(&utf16("Keep changes"), &self.st.button, keep, TEXT);
            c.fill_round_rect(
                revert,
                8.0,
                if hover == Some(Hit::Revert) {
                    CARD_HOVER
                } else {
                    Color::rgba(255, 255, 255, 0.08)
                },
            );
            c.text(&utf16("Revert"), &self.st.button, revert, TEXT);
        }
    }
}

impl Page for DisplayPage {
    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        self.more.place(self.layout(area).more, title)
    }

    fn refresh(&mut self) {
        self.read();
        self.more.refresh();
    }

    fn woke(&mut self) -> Note {
        self.more.woke()
    }

    /// A change that waits to be kept goes on waiting on another page.
    fn busy(&self) -> bool {
        self.pending.is_some()
    }

    fn height(&self, area: Rect) -> f32 {
        self.layout(area).bottom - area.y
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        self.find(area, x, y).map(Hit::code)
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        let l = self.layout(area);
        let own = Rect::new(area.x, area.y, area.w, l.more.y - area.y);
        let mut v = stops::find(own, |x, y| self.find(area, x, y).map(Hit::code));
        let more = self.more.stops(l.more).into_iter();
        v.extend(more.map(|(h, r)| (MORE + h, r)));
        let links = l.links.iter().enumerate();
        v.extend(links.map(|(i, r)| (Hit::Link(i).code(), *r)));
        v
    }

    fn typing(&self) -> Option<usize> {
        self.more.typing().map(|h| MORE + h)
    }

    fn is_field(&self, hit: usize) -> bool {
        hit.checked_sub(MORE).is_some_and(|h| self.more.is_field(h))
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        self.more.nudge(hit.checked_sub(MORE)?, by, area)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        let note = match Hit::of(hit)? {
            Hit::Link(i) => LINKS[i].1.run(win),
            Hit::Scale => Act::Go(crate::SEC_ACCESS).run(win),
            Hit::More(h) => self.more.click(h, win),
            h => self.apply(h),
        };
        self.more.reload();
        self.count();
        note
    }

    fn window(&mut self, win: Win) {
        self.win = Some(win);
        self.more.window(win);
    }

    fn settle(&mut self) {
        self.more.settle();
        // CROWSHELL_SNAPSHOT_DISPLAY_DEMO: the countdown and the list of rates;
        // CROWSHELL_SNAPSHOT_OPEN=colors, text or profiles: that part opened. Nothing changes.
        if std::env::var_os("CROWSHELL_SNAPSHOT_DISPLAY_DEMO").is_some() {
            self.demo();
        }
        self.more.source.open = match std::env::var("CROWSHELL_SNAPSHOT_OPEN").as_deref() {
            Ok("colors") => Open::Colors,
            Ok("text") => Open::Text,
            Ok("profiles") => Open::Profiles,
            _ => Open::Nothing,
        };
        self.more.reload();
    }

    /// The countdown; at its end the change is undone.
    fn tick(&mut self) -> Note {
        match &self.pending {
            Some(p) if p.left() == 0 => {
                let note = self.revert();
                self.more.reload();
                note
            }
            _ => None,
        }
    }

    fn ticking(&self) -> bool {
        self.pending.is_some()
    }

    /// Closing with a change still waiting counts as "Revert", as in Windows.
    fn closing(&mut self) {
        let _ = self.revert();
    }

    fn press(&mut self, area: Rect, x: f32, y: f32) -> bool {
        match self.find(area, x, y) {
            Some(Hit::More(_)) => {
                let below = self.layout(area).more;
                let drags = self.more.press(below, x, y);
                self.count();
                drags
            }
            _ => false,
        }
    }

    fn drag(&mut self, area: Rect, x: f32, y: f32) {
        self.more.drag(area, x, y);
        self.count();
    }

    fn release(&mut self) -> Note {
        let note = self.more.release();
        self.count();
        note
    }

    fn minimized(&self) {
        self.more.minimized();
        *self.samples.borrow_mut() = None;
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        self.draw_all(c, r, area, view, hover.and_then(Hit::of));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_have_numbers() {
        for h in [
            Hit::Select(2),
            Hit::Expand(List::Rates),
            Hit::Size(30),
            Hit::Rate(144),
            Hit::Orient(Orientation::PortraitFlipped),
            Hit::Project(Project::Extend),
            Hit::Hdr,
            Hit::Link(2),
            Hit::Revert,
            Hit::Sample(5),
            Hit::More(0),
        ] {
            assert_eq!(Hit::of(h.code()), Some(h));
        }
        assert_eq!(Hit::of(999), None);
    }

    #[test]
    fn common_aspect_ratios() {
        assert_eq!(aspect(2560, 1440), Some("16:9"));
        assert_eq!(aspect(1920, 1200), Some("16:10"));
        assert_eq!(aspect(3440, 1440), Some("21:9"));
        assert_eq!(aspect(1280, 1024), Some("5:4"));
        assert_eq!(aspect(1440, 2560), Some("9:16"));
        assert_eq!(aspect(1366, 768), Some("16:9"));
        assert_eq!(aspect(1000, 1000), None);
    }
}
