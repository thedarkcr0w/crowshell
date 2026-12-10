//! The dock's model and drawing, shared by the live window and `--snapshot`.

use std::collections::HashMap;

use crow_config::{Combine, Edge};
use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextStyle};
use crow_tasklist::WindowList;
use crow_win32::{Hwnd, clock, icon};

use crate::apps::{App, Apps};
use crate::layout::{Hit, Layout, Parts, Room};
use crate::place::Shape;
use crate::theme::*;

pub struct Styles {
    pub letter: TextStyle,
    pub cal_head: TextStyle,
    pub cal_day: TextStyle,
    pub card_title: TextStyle,
    pub card_sub: TextStyle,
    pub time: TextStyle,
    pub date: TextStyle,
    pub badge: TextStyle,
    pub tooltip: TextStyle,
    pub glyph: TextStyle,
    pub card_value: TextStyle,
    pub pc_value: TextStyle,
    pub label: TextStyle,
    pub mini: TextStyle,
    pub mini_value: TextStyle,
}

impl Styles {
    fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            letter: r.text_style(FONT, 13.0, S, Align::Center)?,
            cal_head: r.text_style(FONT, 8.0, S, Align::Center)?,
            cal_day: r.text_style(FONT_DISPLAY, 14.0, S, Align::Center)?,
            card_title: r.text_style(FONT, 12.0, S, Align::Leading)?,
            card_sub: r.text_style(FONT, 10.0, N, Align::Leading)?,
            time: r.text_style(FONT_DISPLAY, 13.0, S, Align::Center)?,
            date: r.text_style(FONT, 10.0, N, Align::Center)?,
            badge: r.text_style(FONT, 9.0, S, Align::Center)?,
            tooltip: r.text_style(FONT, 12.0, N, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 16.0, N, Align::Center)?,
            card_value: r.text_style(FONT, 12.0, S, Align::Leading)?,
            pc_value: r.text_style(FONT_DISPLAY, 12.5, S, Align::Center)?,
            label: r.text_style(FONT, 12.0, N, Align::Leading)?,
            mini: r.text_style(FONT, 9.5, N, Align::Leading)?,
            mini_value: r.text_style(FONT, 10.0, S, Align::Trailing)?,
        })
    }
}

/// Text the cards show, refreshed each minute.
#[derive(Default, PartialEq)]
pub struct Calendar {
    pub time: Vec<u16>,
    pub date: Vec<u16>,
    pub weekday: Vec<u16>,
    pub weekday_abbr: Vec<u16>,
    pub day: Vec<u16>,
    pub month_day: Vec<u16>,
}

impl Calendar {
    /// The time now, with seconds or without, and how long until it changes.
    pub fn now(seconds: bool) -> (Self, u32) {
        let t = clock::now();
        let upper = |v: Vec<u16>| -> Vec<u16> {
            String::from_utf16_lossy(&v)
                .trim_end_matches('.')
                .to_uppercase()
                .encode_utf16()
                .collect()
        };
        (
            Self {
                time: if seconds {
                    t.time_long()
                } else {
                    t.time_short()
                },
                date: t.date_short(),
                weekday: capitalize(t.date_picture("dddd")),
                weekday_abbr: upper(t.date_picture("ddd")),
                day: t.date_picture("d"),
                month_day: t.month_day(),
            },
            if seconds {
                t.ms_until_next_second()
            } else {
                t.ms_until_next_minute()
            },
        )
    }
}

fn capitalize(v: Vec<u16>) -> Vec<u16> {
    let s = String::from_utf16_lossy(&v);
    let mut c = s.chars();
    match c.next() {
        Some(f) => f
            .to_uppercase()
            .chain(c)
            .collect::<String>()
            .encode_utf16()
            .collect(),
        None => v,
    }
}

/// Width of the media card, in DIPs (titles are trimmed to fit).
const MEDIA_W: f32 = 196.0;
/// Width of the CPU / RAM / GPU card.
const PC_W: f32 = 168.0;
/// The PC card with the temperature gauge.
const PC_TEMP_W: f32 = 222.0;

/// A labelled tile: how short its window's title may be cut, and how long it may get.
const LABEL_MIN: f32 = 72.0;
const LABEL_MAX: f32 = 176.0;
/// Where the title starts in it, and how far from its end it stops.
const LABEL_X: f32 = 38.0;
const LABEL_END: f32 = 10.0;
/// A line of a tooltip with several.
const TIP_LINE: f32 = 20.0;
/// A line of the PC card where the dock stands upright.
const MINI_H: f32 = 15.0;

pub fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// What shows of an app: key, name, windows, in front, minimized.
pub type Seen = (String, Vec<u16>, usize, bool, bool);

pub struct Dock {
    pub renderer: Renderer,
    pub styles: Styles,
    pub list: WindowList,
    pub apps: Apps,
    /// Icon per app key; `None` when no icon could be read (an initial is drawn).
    icons: HashMap<String, Option<Image>>,
    icon_px: u32,
    pub cal: Calendar,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    /// The app tile being dragged: drawn lifted.
    pub lifted: Option<usize>,
    /// Speaker level and mute; `None` when there is no output device (shown as unavailable,
    /// not as zero).
    pub volume: Option<(f32, bool)>,
    /// What is playing; `None` when nothing is.
    pub media: Option<crow_win32::media::NowPlaying>,
    /// Notifications that arrived since the user last looked.
    pub unread: usize,
    /// Internet connection; `None` when offline.
    pub network: Option<crow_win32::network::Status>,
    /// CPU %, RAM %, GPU % (None without GPU counters); `None` when the card is off.
    pub pc: Option<(f32, f32, Option<f32>)>,
    /// Temperature shown as a fourth gauge, °C: the CPU's when the firmware reports it, else
    /// the GPU's (label "GPU °C").
    pub pc_temp: Option<(f32, &'static str)>,
    /// Window titles beside the icons of running apps.
    pub labels: bool,
    /// The strip that shows the desktop is drawn, not only felt.
    pub desktop_strip: bool,
    /// The clock shows seconds.
    pub seconds: bool,
    /// Other places' clocks: a name, and Windows' time zone.
    pub zones: Vec<(String, String)>,
    /// What apps show on their tiles.
    pub marks: crate::marks::Shown,
    /// The icons of background apps that stand on the dock.
    pub tray: Vec<crate::tray_icons::TrayIcon>,
    /// The keyboard's language in short and in full, where there is more than one.
    pub language: Option<(Vec<u16>, String)>,
}

impl Dock {
    pub fn new() -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        let styles = Styles::new(&renderer)?;
        Ok(Self {
            renderer,
            styles,
            list: WindowList::default(),
            apps: Apps::default(),
            icons: HashMap::new(),
            icon_px: 0,
            cal: Calendar::default(),
            hover: None,
            pressed: None,
            lifted: None,
            volume: None,
            media: None,
            unread: 0,
            network: None,
            pc: None,
            pc_temp: None,
            labels: false,
            desktop_strip: false,
            seconds: false,
            zones: Vec::new(),
            marks: Default::default(),
            tray: Vec::new(),
            language: None,
        })
    }

    /// Regroups apps and loads icons for new ones, at the size `dpi` needs. `room` is what
    /// the dock has, for windows that share a button only where there is none.
    pub fn refresh_apps(&mut self, dpi: u32, room: Option<(Room, Option<bool>)>) {
        self.apps.together.clear();
        self.apps.rebuild(&self.list);
        if self.apps.combine == Combine::WhenFull
            && let Some((room, hdr)) = room
        {
            // The app with the most windows first.
            while !Layout::fits(&self.parts(room, hdr), room) && self.apps.put_together() {
                self.apps.rebuild(&self.list);
            }
        }
        let px = crow_win32::dpi::to_px(ICON, dpi).max(16) as u32;
        if px != self.icon_px {
            self.icons.clear();
            self.icon_px = px;
        }
        let keys: std::collections::HashSet<&str> =
            self.apps.items.iter().map(|a| a.key.as_str()).collect();
        self.icons.retain(|k, _| keys.contains(k.as_str()));
        for app in &self.apps.items {
            if !self.icons.contains_key(&app.key) {
                let img = load_icon(&self.renderer, app, px);
                if std::env::var_os("CROWSHELL_DEBUG").is_some() {
                    eprintln!(
                        "icon {}: {}",
                        String::from_utf16_lossy(&app.name),
                        if img.is_some() {
                            "loaded"
                        } else {
                            "unavailable"
                        }
                    );
                }
                self.icons.insert(app.key.clone(), img);
            }
        }
    }

    /// The gauges on the PC card: what it is, how much, its color, and whether it is a
    /// temperature.
    fn gauges(&self) -> Vec<(&'static str, Option<f32>, Color, bool)> {
        let Some((cpu, ram, gpu)) = self.pc else {
            return Vec::new();
        };
        let mut v = vec![
            ("CPU", Some(cpu), ACCENT, false),
            ("RAM", Some(ram), GREEN, false),
            ("GPU", gpu, AMBER, false),
        ];
        if let Some((t, label)) = self.pc_temp {
            v.push((label, Some(t), RED, true));
        }
        v
    }

    /// What is written beside an app's icon: the title of its window, or its name when it
    /// has several.
    fn label<'a>(&'a self, app: &'a App) -> &'a [u16] {
        match app.windows.as_slice() {
            [one] => self
                .list
                .entries
                .iter()
                .find(|e| e.hwnd == *one)
                .map_or(&app.name, |e| &e.title),
            _ => &app.name,
        }
    }

    /// Whether this app's title is written beside its icon.
    fn labelled(&self, app: &App, upright: bool) -> bool {
        self.labels && !upright && !app.windows.is_empty()
    }

    /// How long everything on the dock is.
    pub fn parts(&self, room: Room, hdr: Option<bool>) -> Parts {
        let r = &self.renderer;
        let st = &self.styles;
        let up = room.upright;
        let apps = self.apps.items.iter().map(|a| {
            if self.labelled(a, up) {
                let w = LABEL_X + r.measure(self.label(a), &st.label) + LABEL_END;
                (LABEL_MIN, w.ceil().clamp(LABEL_MIN, LABEL_MAX))
            } else {
                (TILE, TILE)
            }
        });
        let pc = match (up, self.gauges().len()) {
            (_, 0) => 0.0,
            (true, n) => n as f32 * MINI_H + 8.0,
            (false, 4) => PC_TEMP_W,
            _ => PC_W,
        };
        // Only while something plays: no "nothing playing" card taking room.
        let media = match &self.media {
            None => 0.0,
            Some(_) if up => TILE,
            Some(_) => MEDIA_W,
        };
        let (volume, date, clock) = if up {
            (34.0, TILE, TILE)
        } else {
            let text_w = r
                .measure(&self.cal.weekday, &st.card_title)
                .max(r.measure(&self.cal.month_day, &st.card_sub));
            (
                crate::layout::NETWORK_W
                    + 22.0
                    + 6.0
                    + r.measure(&utf16("100%"), &st.card_value)
                    + 12.0,
                4.0 + 30.0 + 9.0 + text_w + 12.0,
                (self.time_width().max(r.measure(&self.cal.date, &st.date)) + 24.0).max(64.0),
            )
        };
        Parts {
            apps: apps.collect(),
            media,
            tray_icons: self.tray.len(),
            pc,
            language: self.language.is_some(),
            volume: volume.ceil(),
            hdr,
            date: date.ceil(),
            clock: clock.ceil(),
            desktop: self.desktop_strip,
        }
    }

    /// The width of the time, the same for every time of as many digits.
    fn time_width(&self) -> f32 {
        if !self.seconds {
            return self.renderer.measure(&self.cal.time, &self.styles.time);
        }
        let digits = (u16::from(b'0')..=u16::from(b'9')).collect::<Vec<_>>();
        let widest: Vec<u16> = self
            .cal
            .time
            .iter()
            .map(|c| {
                if digits.contains(c) {
                    u16::from(b'0')
                } else {
                    *c
                }
            })
            .collect();
        self.renderer
            .measure(&widest, &self.styles.time)
            .max(self.renderer.measure(&self.cal.time, &self.styles.time))
    }

    /// The bar's layout in `room`. `hdr` is the HDR state of the monitor this dock is on;
    /// `None` (no HDR there, or unknown) leaves the switch out.
    pub fn layout(&self, room: Room, hdr: Option<bool>) -> Layout {
        Layout::new(&self.parts(room, hdr), room)
    }

    /// Everything about the apps that the bar shows. Window list changes that leave this
    /// unchanged (for example a title updating every second) do not redraw.
    pub fn signature(&self) -> Vec<Seen> {
        self.apps
            .items
            .iter()
            .map(|a| {
                let name = if self.labels { self.label(a) } else { &a.name };
                (
                    a.key.clone(),
                    name.to_vec(),
                    a.windows.len(),
                    self.is_active(a),
                    self.all_minimized(a),
                )
            })
            .collect()
    }

    /// Whether `app` owns the foreground window (and it is not minimized).
    pub fn is_active(&self, app: &App) -> bool {
        self.list.foreground.is_some_and(|fg| {
            app.windows.contains(&fg)
                && self
                    .list
                    .entries
                    .iter()
                    .any(|e| e.hwnd == fg && !e.minimized)
        })
    }

    fn all_minimized(&self, app: &App) -> bool {
        !app.windows.is_empty()
            && app.windows.iter().all(|h| {
                self.list
                    .entries
                    .iter()
                    .any(|e| e.hwnd == *h && e.minimized)
            })
    }

    /// Click on an app: activate its most recent window; if it is already in front, minimize
    /// it (one window) or switch to its least recent window (several).
    pub fn click_app(&self, i: usize) {
        let Some(app) = self.apps.items.get(i) else {
            return;
        };
        if app.windows.is_empty() {
            // A pinned app that is not running: start it.
            if let Some(p) = &app.path
                && let Err(e) = crow_win32::shell::open(p)
            {
                crate::failed(p, &e);
            }
            return;
        }
        let windows = self.apps.by_recency(app);
        let target: Hwnd = if self.is_active(app) {
            if windows.len() == 1 {
                windows[0].minimize();
                return;
            }
            *windows.last().expect("at least two windows")
        } else {
            windows[0]
        };
        if !crate::multitask::bring(target) {
            eprintln!("activation refused for {target:?} (foreground lock)");
        }
    }

    pub fn tooltip_text(&self, hit: Hit) -> Option<Vec<u16>> {
        match hit {
            Hit::App(i) => {
                let app = self.apps.items.get(i)?;
                let mut t = app.name.clone();
                if app.windows.len() > 1 {
                    t.extend(utf16(&format!("  ·  {} windows", app.windows.len())));
                }
                if app.pinned && app.windows.is_empty() {
                    t.extend(utf16("  ·  pinned"));
                }
                Some(t)
            }
            Hit::Start => Some(utf16("Start")),
            Hit::Tray => Some(utf16("Background apps")),
            Hit::TrayIcon(i) => Some(utf16(&self.tray.get(i)?.tip)),
            Hit::Language => Some(utf16(&self.language.as_ref()?.1)),
            Hit::Pc => Some(utf16(
                "CPU, memory, GPU and temperature  ·  click for the system monitor",
            )),
            Hit::Media => Some(match &self.media {
                Some(m) => {
                    let what = if m.artist.is_empty() {
                        m.title.clone()
                    } else {
                        format!("{} — {}", m.title, m.artist)
                    };
                    let action = if m.playing {
                        "click to pause"
                    } else {
                        "click to play"
                    };
                    utf16(&format!("{what}  ·  {action}"))
                }
                None => utf16("Nothing playing"),
            }),
            Hit::Network => Some(utf16(&match &self.network {
                Some(n) => {
                    let kind = match n.kind {
                        crow_win32::network::Kind::Wifi(_) => "Wi-Fi",
                        crow_win32::network::Kind::Cellular => "Cellular",
                        crow_win32::network::Kind::Ethernet => "Ethernet",
                    };
                    let access = if n.internet { "" } else { " (no internet)" };
                    format!("{kind}: {}{access}  ·  click for settings", n.name)
                }
                None => "Not connected  ·  click for settings".to_string(),
            })),
            Hit::Volume => Some(utf16(match self.volume {
                Some((_, true)) => "Muted  ·  click to unmute",
                Some(_) => "Volume  ·  scroll to change, click to mute",
                None => "No audio output device",
            })),
            Hit::Desktop => Some(utf16("Show desktop")),
            Hit::Hdr => None, // depends on the monitor: see `hdr_tooltip`
            Hit::Clock if !self.zones.is_empty() => Some(utf16(&self.clocks())),
            Hit::Date | Hit::Clock => None,
        }
    }

    /// The time here and in the places the user chose, a line each.
    fn clocks(&self) -> String {
        let now = clock::now();
        let date = String::from_utf16_lossy(&now.date_picture("dddd, MMMM d"));
        let here = clock::day_number(now.year(), now.month(), now.day());
        let mut s = date;
        for (name, zone) in &self.zones {
            let Some(z) = crow_win32::timezone::ZoneClock::new(zone) else {
                continue;
            };
            let t = z.now();
            let day = match clock::day_number(t.year(), t.month(), t.day()) - here {
                0 => "",
                d if d > 0 => "  tomorrow",
                _ => "  yesterday",
            };
            let time = String::from_utf16_lossy(&t.time_short());
            s.push_str(&format!("\n{name}  {time}{day}"));
        }
        s
    }

    /// Tooltip of the HDR switch in its state `on`.
    pub fn hdr_tooltip(on: bool) -> Vec<u16> {
        utf16(if on {
            "HDR on  ·  click to turn off"
        } else {
            "HDR off  ·  click to turn on"
        })
    }

    /// Draws the bar in a window of its shape. `glass` is the blurred backdrop for the whole
    /// surface, drawn at the canvas origin. With `only`, what is outside of it (in bar DIPs)
    /// may be left out.
    pub fn draw(
        &self,
        c: &mut Canvas<'_>,
        shape: Shape,
        l: &Layout,
        glass: Option<&Image>,
        only: Option<Rect>,
    ) {
        let shows = |r: &Rect| only.is_none_or(|o| o.overlaps(r));
        let origin = shape.origin();
        let (w, h) = l.size();
        let bar = Rect::new(origin.0, origin.1, w, h);
        let radius = if shape.bar { 0.0 } else { RADIUS };
        if !shape.bar {
            c.shadow(bar, radius, 4.0, 16.0, SHADOW);
        }
        match glass.filter(|_| c.glass().is_none()) {
            Some(img) => {
                c.fill_round_rect_image(img, bar, radius);
                c.fill_round_rect(bar, radius, SURFACE);
            }
            None => c.panel(bar, radius, SURFACE_SOLID),
        }
        c.fill_round_rect_vgradient(
            Rect::new(bar.x + 1.0, bar.y + 1.0, bar.w - 2.0, BAR_H / 2.0),
            (radius - 1.0).max(0.0),
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        if shape.bar {
            // A line along the side that faces the screen.
            let line = match shape.edge {
                Edge::Bottom => Rect::new(bar.x, bar.y, bar.w, 1.0),
                Edge::Top => Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0),
                Edge::Left => Rect::new(bar.right() - 1.0, bar.y, 1.0, bar.h),
                Edge::Right => Rect::new(bar.x, bar.y, 1.0, bar.h),
            };
            c.fill_rect(line, BORDER);
        } else {
            c.stroke_round_rect(bar.inset(0.5, 0.5), radius - 0.5, BORDER, 1.0);
        }

        let (ox, oy) = origin;
        let at = |r: Rect| r.offset(ox, oy);
        let tile_bg = |hit: Hit, active: bool| -> Option<Color> {
            if self.pressed == Some(hit) && self.hover == Some(hit) {
                Some(CARD_PRESSED)
            } else if self.hover == Some(hit) {
                Some(CARD_HOVER)
            } else if active {
                Some(CARD)
            } else {
                None
            }
        };

        // Start tile: the Windows logo, as on the stock taskbar button (hover state only).
        let s = at(l.start);
        if let Some(bg) = tile_bg(Hit::Start, false) {
            c.fill_round_rect(s, TILE_RADIUS, bg);
        }
        let (q, g) = (START_LOGO_SQUARE, START_LOGO_GAP);
        let size = 2.0 * q + g;
        let (lx, ly) = (s.x + (s.w - size) / 2.0, s.y + (s.h - size) / 2.0);
        let squares = [
            Rect::new(lx, ly, q, q),
            Rect::new(lx + q + g, ly, q, q),
            Rect::new(lx, ly + q + g, q, q),
            Rect::new(lx + q + g, ly + q + g, q, q),
        ];
        if shows(&l.start) {
            c.fill_round_rects_linear(
                &squares,
                1.0,
                (lx, ly),
                (lx + size, ly + size),
                START_LOGO_LIGHT,
                START_LOGO_DARK,
            );
        }

        // Apps.
        for (i, (app, r)) in self.apps.items.iter().zip(&l.apps).enumerate() {
            let lifted = self.lifted == Some(i);
            if !lifted && !shows(r) {
                continue;
            }
            let r = if lifted {
                at(*r).offset(0.0, -3.0)
            } else {
                at(*r)
            };
            let active = self.is_active(app);
            if lifted {
                c.shadow(r, TILE_RADIUS, 2.0, 8.0, Color::rgba(0, 0, 0, 0.35));
                c.fill_round_rect(r, TILE_RADIUS, CARD_HOVER);
            } else if let Some(bg) = tile_bg(Hit::App(i), active) {
                c.fill_round_rect(r, TILE_RADIUS, bg);
            }
            let wants = self.marks.attention(app);
            if let Some(amber) = wants {
                c.fill_round_rect(r, TILE_RADIUS, amber);
            }
            let labelled = self.labelled(app, l.upright);
            let ir = if labelled {
                Rect::new(r.x + 6.0, r.y + (r.h - ICON) / 2.0, ICON, ICON)
            } else {
                r.inset((r.w - ICON) / 2.0, (r.h - ICON) / 2.0)
            };
            if labelled {
                let at = Rect::new(
                    r.x + LABEL_X,
                    r.y,
                    (r.w - LABEL_X - LABEL_END + 4.0).max(0.0),
                    r.h,
                );
                let color = if active { TEXT } else { MUTED };
                c.text(self.label(app), &self.styles.label, at, color);
            }
            match self.icons.get(&app.key) {
                Some(Some(img)) => c.image(img, ir, 1.0),
                _ => {
                    c.fill_round_rect(ir, 8.0, CARD_HOVER);
                    let initial: Vec<u16> = String::from_utf16_lossy(&app.name)
                        .chars()
                        .next()
                        .map(|ch| ch.to_uppercase().collect::<String>())
                        .unwrap_or_default()
                        .encode_utf16()
                        .collect();
                    c.text(&initial, &self.styles.letter, ir, TEXT);
                }
            }
            // Running indicator under the icon.
            let y = r.bottom() - 4.0;
            let cx = ir.x + ir.w / 2.0;
            if self.marks.has_progress(app) {
                // The progress is there instead.
            } else if wants.is_some() {
                c.fill_round_rect(Rect::new(cx - 7.0, y, 14.0, 3.0), 1.5, AMBER);
            } else if active {
                c.fill_round_rect(Rect::new(cx - 7.0, y, 14.0, 3.0), 1.5, TEXT);
            } else {
                let color = if self.all_minimized(app) {
                    FAINT
                } else {
                    MUTED
                };
                let n = app.windows.len().min(3) as f32;
                let span = (n - 1.0) * 6.0;
                for k in 0..n as usize {
                    let x = cx - span / 2.0 + k as f32 * 6.0;
                    c.fill_round_rect(Rect::new(x - 1.5, y, 3.0, 3.0), 1.5, color);
                }
            }
            self.marks.draw(c, app, ir, r.bottom());
        }

        c.fill_rect(at(l.sep), BORDER);

        // Media card (only while something plays): play state glyph, title and artist.
        if l.media.w > 0.0 && shows(&l.media) {
            let md = at(l.media);
            c.fill_round_rect(md, CARD_RADIUS, tile_bg(Hit::Media, false).unwrap_or(CARD));
            let mt = if l.upright {
                Rect::new(md.x + (md.w - 30.0) / 2.0, md.y + 4.0, 30.0, 30.0)
            } else {
                Rect::new(md.x + 4.0, md.y + 4.0, 30.0, 30.0)
            };
            c.fill_round_rect(mt, 8.0, Color::rgba(255, 255, 255, 0.10));
            let (glyph, title, sub) = match &self.media {
                Some(m) => (
                    if m.playing { '\u{E769}' } else { '\u{E768}' },
                    m.title.clone(),
                    if m.artist.is_empty() {
                        if m.playing { "Playing" } else { "Paused" }.to_string()
                    } else {
                        m.artist.clone()
                    },
                ),
                None => (
                    '\u{E8D6}',
                    "No media".to_string(),
                    "Nothing playing".to_string(),
                ),
            };
            c.text(&utf16(&glyph.to_string()), &self.styles.glyph, mt, TEXT);
            let tx = mt.right() + 9.0;
            let tw = (md.right() - tx - 10.0).max(0.0);
            if !l.upright {
                c.text(
                    &utf16(&title),
                    &self.styles.card_title,
                    Rect::new(tx, md.y + 3.0, tw, 18.0),
                    TEXT,
                );
                c.text(
                    &utf16(&sub),
                    &self.styles.card_sub,
                    Rect::new(tx, md.y + 19.0, tw, 15.0),
                    MUTED,
                );
            }
        }

        // Background apps chevron.
        let tr = at(l.tray);
        if let Some(bg) = tile_bg(Hit::Tray, false) {
            c.fill_round_rect(tr, TILE_RADIUS, bg);
        }
        if shows(&l.tray) {
            let glyph = match shape.edge {
                Edge::Bottom => "\u{E70E}",
                Edge::Top => "\u{E70D}",
                Edge::Left => "\u{E76C}",
                Edge::Right => "\u{E76B}",
            };
            c.text(&utf16(glyph), &self.styles.glyph, tr, MUTED);
        }

        // The icons beside it.
        for (i, (icon, r)) in self.tray.iter().zip(&l.tray_icons).enumerate() {
            if !shows(r) {
                continue;
            }
            let t = at(*r);
            if let Some(bg) = tile_bg(Hit::TrayIcon(i), false) {
                c.fill_round_rect(t.inset(0.5, 3.0), 9.0, bg);
            }
            let ir = t.inset((t.w - 16.0) / 2.0, (t.h - 16.0) / 2.0);
            match &icon.image {
                Some(img) => c.image(img, ir, 1.0),
                None => c.text(&utf16("\u{E7C4}"), &self.styles.glyph, ir, MUTED),
            }
        }

        // The keyboard's language.
        if let Some((short, _)) = &self.language
            && shows(&l.language)
        {
            let k = at(l.language);
            let bg = tile_bg(Hit::Language, false).unwrap_or(CARD);
            c.fill_round_rect(k, CARD_RADIUS, bg);
            c.text(short, &self.styles.pc_value, k, TEXT);
        }

        // PC info card: gauges (value, label, thin bar).
        let gauges = self.gauges();
        if !gauges.is_empty() {
            let pc = at(l.pc);
            c.fill_round_rect(pc, CARD_RADIUS, tile_bg(Hit::Pc, false).unwrap_or(CARD));
            let cw = (pc.w - 16.0) / gauges.len() as f32;
            for (i, (label, v, color, is_temp)) in gauges.into_iter().enumerate() {
                if l.upright {
                    let row = Rect::new(
                        pc.x + 8.0,
                        pc.y + 4.0 + i as f32 * MINI_H,
                        pc.w - 16.0,
                        MINI_H,
                    );
                    let short = if is_temp { "Temp" } else { label };
                    c.text(&utf16(short), &self.styles.mini, row, MUTED);
                    let text = match (v, is_temp) {
                        (None, _) => "—".to_string(),
                        (Some(v), true) => format!("{v:.0}°"),
                        (Some(v), false) => format!("{v:.0}%"),
                    };
                    let hot = v.is_some_and(|v| v >= if is_temp { 85.0 } else { 90.0 });
                    let color = if hot { RED } else { TEXT };
                    c.text(&utf16(&text), &self.styles.mini_value, row, color);
                    continue;
                }
                let x = pc.x + 8.0 + i as f32 * cw;
                let text = match (v, is_temp) {
                    (None, _) => "—".to_string(),
                    (Some(v), true) => format!("{v:.0}°"),
                    (Some(v), false) => format!("{v:.0}%"),
                };
                // Temperatures: green below 70 °C, amber to 85, red above.
                let color = match (v, is_temp) {
                    (Some(t), true) if t >= 85.0 => RED,
                    (Some(t), true) if t >= 70.0 => AMBER,
                    (_, true) => GREEN,
                    _ => color,
                };
                c.text(
                    &utf16(&text),
                    &self.styles.pc_value,
                    Rect::new(x, pc.y + 4.0, cw, 18.0),
                    TEXT,
                );
                c.text(
                    &utf16(label),
                    &self.styles.date,
                    Rect::new(x, pc.y + 20.0, cw, 12.0),
                    MUTED,
                );
                let bar = Rect::new(x + 8.0, pc.y + 33.0, cw - 16.0, 2.5);
                c.fill_round_rect(bar, 1.25, BORDER);
                if let Some(v) = v {
                    c.fill_round_rect(
                        Rect::new(bar.x, bar.y, bar.w * (v / 100.0).clamp(0.0, 1.0), bar.h),
                        1.25,
                        if v > 90.0 && !is_temp { RED } else { color },
                    );
                }
            }
        }

        let right = [&l.volume, &l.network, &l.hdr, &l.date, &l.clock, &l.desktop];
        if !right.into_iter().any(&shows) {
            return;
        }

        // Volume card: Segoe Fluent Icons speaker glyph and level.
        let v = at(l.volume);
        let status_bg = tile_bg(Hit::Volume, false)
            .or(tile_bg(Hit::Network, false))
            .unwrap_or(CARD);
        c.fill_round_rect(v, CARD_RADIUS, status_bg);
        // Network glyph (Segoe Fluent Icons): Wi-Fi bars, cellular, Ethernet, or offline.
        use crow_win32::network::Kind;
        let (net_glyph, net_color) = match &self.network {
            None => ('\u{F384}', MUTED),
            Some(n) => {
                let g = match n.kind {
                    Kind::Wifi(Some(b)) if b <= 1 => '\u{E872}',
                    Kind::Wifi(Some(b)) if b <= 2 => '\u{E873}',
                    Kind::Wifi(Some(b)) if b <= 3 => '\u{E874}',
                    Kind::Wifi(_) => '\u{E701}',
                    Kind::Cellular => '\u{EC3B}',
                    Kind::Ethernet => '\u{E839}',
                };
                (g, if n.internet { TEXT } else { MUTED })
            }
        };
        let n = at(l.network);
        c.text(
            &utf16(&net_glyph.to_string()),
            &self.styles.glyph,
            if l.upright {
                Rect::new(n.x + 5.0, n.y, n.w - 5.0, n.h)
            } else {
                Rect::new(n.x + 8.0, n.y, 22.0, n.h)
            },
            net_color,
        );
        let v = Rect::new(n.right(), v.y, v.right() - n.right(), v.h);
        let (glyph, label) = match self.volume {
            None => ('\u{E74F}', "—".to_string()),
            Some((_, true)) => ('\u{E74F}', "Muted".to_string()),
            Some((level, false)) => {
                let g = match level {
                    l if l <= 0.0 => '\u{E992}',
                    l if l < 0.34 => '\u{E993}',
                    l if l < 0.67 => '\u{E994}',
                    _ => '\u{E995}',
                };
                (g, format!("{}%", (level * 100.0).round() as u32))
            }
        };
        let gc = if matches!(self.volume, Some((_, false))) {
            TEXT
        } else {
            MUTED
        };
        c.text(
            &utf16(&glyph.to_string()),
            &self.styles.glyph,
            if l.upright {
                Rect::new(v.x, v.y, v.w - 5.0, v.h)
            } else {
                Rect::new(v.x, v.y, 22.0, v.h)
            },
            gc,
        );
        if !l.upright {
            c.text(
                &utf16(&label),
                &self.styles.card_value,
                Rect::new(v.x + 26.0, v.y, v.w - 30.0, v.h),
                gc,
            );
        }

        // HDR switch: a vertical track whose knob sits up (on, accent) or down (off).
        if let Some(on) = l.hdr_on {
            let h = at(l.hdr);
            c.fill_round_rect(h, CARD_RADIUS, tile_bg(Hit::Hdr, false).unwrap_or(CARD));
            let (tw, th) = (14.0, 26.0);
            let track = Rect::new(h.x + (h.w - tw) / 2.0, h.y + (h.h - th) / 2.0, tw, th);
            if on {
                c.fill_round_rect_vgradient(track, tw / 2.0, ACCENT, ACCENT.with_alpha(0.75));
            } else {
                c.fill_round_rect(track, tw / 2.0, Color::rgba(255, 255, 255, 0.14));
                c.stroke_round_rect(
                    track.inset(0.5, 0.5),
                    tw / 2.0 - 0.5,
                    Color::rgba(255, 255, 255, 0.10),
                    1.0,
                );
            }
            let k = tw - 4.0;
            let ky = if on {
                track.y + 2.0
            } else {
                track.bottom() - 2.0 - k
            };
            let knob = Rect::new(track.x + 2.0, ky, k, k);
            c.shadow(knob, k / 2.0, 1.0, 3.0, Color::rgba(0, 0, 0, 0.35));
            let knob_color = if on {
                Color::rgba(255, 255, 255, 1.0)
            } else {
                Color::rgba(255, 255, 255, 0.70)
            };
            c.fill_round_rect(knob, k / 2.0, knob_color);
        }

        // Calendar card.
        let d = at(l.date);
        c.fill_round_rect(d, CARD_RADIUS, tile_bg(Hit::Date, false).unwrap_or(CARD));
        let t = if l.upright {
            Rect::new(d.x + (d.w - 30.0) / 2.0, d.y + 4.0, 30.0, 30.0)
        } else {
            Rect::new(d.x + 4.0, d.y + 4.0, 30.0, 30.0)
        };
        c.fill_round_rect(t, 8.0, Color::rgba(255, 255, 255, 0.10));
        c.text(
            &self.cal.weekday_abbr,
            &self.styles.cal_head,
            Rect::new(t.x, t.y + 2.0, t.w, 9.0),
            RED,
        );
        c.text(
            &self.cal.day,
            &self.styles.cal_day,
            Rect::new(t.x, t.y + 9.0, t.w, 20.0),
            TEXT,
        );
        if self.unread > 0 {
            let b = Rect::new(t.right() - 10.0, t.y - 2.0, 14.0, 14.0);
            c.fill_ellipse(b.x + 7.0, b.y + 7.0, 7.0, 7.0, ACCENT);
            let n = match self.unread {
                n @ 1..=9 => n.to_string(),
                _ => "9+".into(),
            };
            let n: Vec<u16> = n.encode_utf16().collect();
            c.text(&n, &self.styles.badge, b, TEXT);
        }
        let tx = t.right() + 9.0;
        let tw = (d.right() - tx - 8.0).max(0.0);
        if !l.upright {
            c.text(
                &self.cal.weekday,
                &self.styles.card_title,
                Rect::new(tx, d.y + 3.0, tw, 18.0),
                TEXT,
            );
            c.text(
                &self.cal.month_day,
                &self.styles.card_sub,
                Rect::new(tx, d.y + 19.0, tw, 15.0),
                MUTED,
            );
        }

        // Clock card.
        let k = at(l.clock);
        c.fill_round_rect(k, CARD_RADIUS, tile_bg(Hit::Clock, false).unwrap_or(CARD));
        c.text(
            &self.cal.time,
            &self.styles.time,
            Rect::new(k.x, k.y + 3.0, k.w, 18.0),
            TEXT,
        );
        c.text(
            &self.cal.date,
            &self.styles.date,
            Rect::new(k.x, k.y + 19.0, k.w, 15.0),
            MUTED,
        );

        // The end, which shows the desktop: a slim card, or nothing until it is pointed at.
        let e = at(l.desktop);
        let lit = self.hover == Some(Hit::Desktop);
        if l.desktop_shown {
            let card = if l.upright {
                Rect::new(e.x + PAD_Y, e.y, e.w - 2.0 * PAD_Y, e.h - PAD_X)
            } else {
                Rect::new(e.x, e.y + PAD_Y, e.w - PAD_X, e.h - 2.0 * PAD_Y)
            };
            c.fill_round_rect(card, 5.0, tile_bg(Hit::Desktop, false).unwrap_or(CARD));
        } else if lit {
            let mark = if l.upright {
                Rect::new(e.x + e.w / 2.0 - 8.0, e.y + 1.0, 16.0, 2.5)
            } else {
                Rect::new(e.x + 1.0, e.y + e.h / 2.0 - 8.0, 2.5, 16.0)
            };
            c.fill_round_rect(mark, 1.25, MUTED);
        }
    }

    /// Tooltip box size for `text` (lines parted by line feeds), in DIPs.
    pub fn tooltip_size(&self, text: &[u16]) -> (f32, f32) {
        let lines = text.split(|c| *c == u16::from(b'\n'));
        let w = lines
            .clone()
            .map(|l| self.renderer.measure(l, &self.styles.tooltip))
            .fold(0.0, f32::max);
        let more = lines.count().saturating_sub(1) as f32 * TIP_LINE;
        ((w + 24.0).clamp(48.0, 360.0).ceil(), 30.0 + more)
    }

    pub fn draw_tooltip(&self, c: &mut Canvas<'_>, text: &[u16], r: Rect) {
        c.shadow(r, 10.0, 3.0, 12.0, Color::rgba(0, 0, 0, 0.35));
        c.panel(r, 10.0, MENU);
        c.stroke_round_rect(r.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        let lines: Vec<&[u16]> = text.split(|c| *c == u16::from(b'\n')).collect();
        if let [one] = lines.as_slice() {
            return c.text(one, &self.styles.tooltip, r.inset(10.0, 0.0), TEXT);
        }
        for (i, l) in lines.into_iter().enumerate() {
            let y = r.y + 5.0 + i as f32 * TIP_LINE;
            let at = Rect::new(r.x + 12.0, y, r.w - 20.0, 20.0);
            c.text(l, &self.styles.label, at, if i == 0 { MUTED } else { TEXT });
        }
    }
}

/// Reads an app's icon at `px` pixels: the executable's own icon rendered at that size (crisp
/// at any DPI), else the window's icon. Shared hosts use the window's icon.
fn load_icon(r: &Renderer, app: &App, px: u32) -> Option<Image> {
    let window_icon = || app.windows.first().and_then(|h| icon::window_icon(*h, 50));
    // A pinned file or folder: what it is shown with everywhere.
    let path = app.path.as_deref().filter(|_| app.windows.is_empty());
    if let Some(p) = path.filter(|p| !p.to_ascii_lowercase().ends_with(".exe")) {
        let b = crow_win32::files::icon(p, px)?;
        let dpi = 96.0 * b.width as f32 / px.max(1) as f32;
        let pixels = crow_render::Pixels {
            width: b.width,
            height: b.height,
            data: b.data,
        };
        return r.image_from_pixels(&pixels, dpi).ok();
    }
    let icon = if app.key.starts_with("hwnd:") {
        window_icon()
    } else {
        app.path
            .as_deref()
            .and_then(|p| icon::file_icon_sized(p, px))
            .or_else(window_icon)
            .or_else(|| app.path.as_deref().and_then(icon::file_icon))
    }?;
    r.image_from_icon(&icon).ok()
}
