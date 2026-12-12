//! The dock's model and drawing, shared by the live window and `--snapshot`.

use std::collections::HashMap;

use crow_config::bar::{Bar, ClockLook};
use crow_config::{Combine, Edge};
use crow_render::{Align, Canvas, Color, Image, Pixels, Rect, Renderer, TextStyle, kept};
use crow_tasklist::WindowList;
use crow_win32::{Hwnd, clock, icon};

use crate::apps::{App, Apps};
use crate::bar::More;
use crate::layout::{Hit, Layout, Parts, Room};
use crate::numbers::Readings;
use crate::place::Shape;
use crate::theme::*;

pub struct Styles {
    pub letter: TextStyle,
    pub cal_head: TextStyle,
    pub cal_day: TextStyle,
    pub card_title: TextStyle,
    pub card_sub: TextStyle,
    pub time: TextStyle,
    /// Where the dock is upright and the time is long.
    pub time_small: TextStyle,
    pub date: TextStyle,
    pub badge: TextStyle,
    pub tooltip: TextStyle,
    pub glyph: TextStyle,
    pub card_value: TextStyle,
    pub pc_value: TextStyle,
    pub label: TextStyle,
    pub mini: TextStyle,
    pub mini_value: TextStyle,
    pub number: TextStyle,
    pub clock_date: TextStyle,
    pub glyph_small: TextStyle,
    pub glyph_tiny: TextStyle,
    pub arrow: TextStyle,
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
            time_small: r.text_style(FONT_DISPLAY, 10.0, S, Align::Center)?,
            date: r.text_style(FONT, 10.0, N, Align::Center)?,
            badge: r.text_style(FONT, 9.0, S, Align::Center)?,
            tooltip: r.text_style(FONT, 12.0, N, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 16.0, N, Align::Center)?,
            card_value: r.text_style(FONT, 12.0, S, Align::Leading)?,
            pc_value: r.text_style(FONT_DISPLAY, 12.5, S, Align::Center)?,
            label: r.text_style(FONT, 12.0, N, Align::Leading)?,
            mini: r.text_style(FONT, 9.5, N, Align::Leading)?,
            mini_value: r.text_style(FONT, 10.0, S, Align::Trailing)?,
            number: r.text_style(FONT, 11.0, S, Align::Trailing)?,
            clock_date: r.text_style(FONT, 11.0, N, Align::Leading)?,
            glyph_small: r.text_style(FONT_ICONS, 13.0, N, Align::Center)?,
            glyph_tiny: r.text_style(FONT_ICONS, 10.5, N, Align::Center)?,
            arrow: r.text_style(FONT_ICONS, 9.0, N, Align::Center)?,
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
    /// The time now, with seconds or without, in the user's pictures of it, and how long until
    /// it changes.
    pub fn now(seconds: bool, bar: &Bar) -> (Self, u32) {
        let t = clock::now();
        // Where there is no picture, or a bad one, it is as Windows has it.
        let or = |picture: Vec<u16>, usual: &dyn Fn() -> Vec<u16>| match picture.is_empty() {
            true => usual(),
            false => picture,
        };
        let time = match bar.clock_time.as_str() {
            "" => Vec::new(),
            p if seconds && !p.contains('s') => {
                let minutes = if p.contains("mm") { "mm" } else { "m" };
                t.time_picture(&p.replacen(minutes, &format!("{minutes}:ss"), 1))
            }
            p => t.time_picture(p),
        };
        let date = match bar.clock_date.as_str() {
            "" => Vec::new(),
            p => t.date_picture(p),
        };
        let upper = |v: Vec<u16>| -> Vec<u16> {
            String::from_utf16_lossy(&v)
                .trim_end_matches('.')
                .to_uppercase()
                .encode_utf16()
                .collect()
        };
        (
            Self {
                time: or(time, &|| match seconds {
                    true => t.time_long(),
                    false => t.time_short(),
                }),
                date: or(date, &|| t.date_short()),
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

/// A labelled tile: how short its window's title may be cut ([`Dock::label_max`] is how long
/// it may get).
const LABEL_MIN: f32 = 72.0;
/// Where the title starts in it, and how far from its end it stops.
const LABEL_X: f32 = 38.0;
const LABEL_END: f32 = 10.0;
/// A line of a tooltip with several.
const TIP_LINE: f32 = 20.0;

/// How long after it came the icon of a window is asked for once more.
const ICON_AGAIN: std::time::Duration = std::time::Duration::from_secs(3);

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
    pub icons: HashMap<String, Option<Image>>,
    /// When those of windows were taken that are told by their windows: once more after a
    /// while, as some get their icon only then.
    taken: HashMap<String, Option<std::time::Instant>>,
    /// Those of the last time, until they are wanted.
    kept: HashMap<String, kept::Item>,
    icon_px: u32,
    /// Apps whose files are far away (a network share, a stick), whose icons are to be read
    /// on a thread: (key, file). And those being read, which have one for now.
    pub far_wanted: Vec<(String, String)>,
    far_waiting: std::collections::HashSet<String>,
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
    /// What else the user wants on the dock (`bar.rs`), and what it shows.
    pub bar: Bar,
    pub more: More,
    pub readings: Readings,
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
            taken: HashMap::new(),
            kept: HashMap::new(),
            far_wanted: Vec::new(),
            far_waiting: Default::default(),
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
            bar: Bar::default(),
            more: More::default(),
            readings: Readings::default(),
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
            let before = kept::items(KEPT_ICONS, &px.to_string());
            self.kept = before.into_iter().map(|i| (i.name.clone(), i)).collect();
        }
        let keys: std::collections::HashSet<&str> =
            self.apps.items.iter().map(|a| a.key.as_str()).collect();
        self.icons.retain(|k, _| keys.contains(k.as_str()));
        self.taken.retain(|k, _| keys.contains(k.as_str()));
        let mut old = HashMap::new();
        for (k, at) in &mut self.taken {
            if at.is_some_and(|t| t.elapsed() >= ICON_AGAIN) {
                *at = None;
                old.extend(self.icons.remove_entry(k));
            }
        }
        for app in &self.apps.items {
            if !self.icons.contains_key(&app.key) {
                let img = self
                    .kept
                    .remove(&app.key)
                    .filter(|i| kept_stamp(app).as_ref() == Some(&i.note))
                    .and_then(|i| {
                        let pixels = Pixels {
                            width: i.width,
                            height: i.height,
                            data: i.data,
                        };
                        self.renderer.image_from_pixels(&pixels, 96.0).ok()
                    })
                    .or_else(|| match far(app) {
                        // Of a share that is gone Windows says nothing for 20 s: read on a
                        // thread, with that of its window or of its kind meanwhile.
                        Some(p) => {
                            if self.far_waiting.insert(app.key.clone()) {
                                self.far_wanted.push((app.key.clone(), p.to_string()));
                            }
                            icon_for_now(&self.renderer, app, p)
                        }
                        None => load_icon(&self.renderer, app, px),
                    })
                    .or_else(|| old.remove(&app.key).flatten());
                if app.key.starts_with("hwnd:") {
                    let now = std::time::Instant::now();
                    self.taken.entry(app.key.clone()).or_insert(Some(now));
                }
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

    /// The icon of an app far away was read (`px` pixels square), or could not be.
    pub fn far_icon(&mut self, key: &str, b: Option<crow_win32::shell::Bgra>, px: u32) {
        self.far_waiting.remove(key);
        let Some(b) = b else { return };
        if !self.icons.contains_key(key) {
            return; // gone from the dock meanwhile
        }
        let dpi = 96.0 * b.width as f32 / px.max(1) as f32;
        let pixels = Pixels {
            width: b.width,
            height: b.height,
            data: b.data,
        };
        if let Ok(img) = self.renderer.image_from_pixels(&pixels, dpi) {
            self.icons.insert(key.to_string(), Some(img));
        }
    }

    /// The size icons are read at.
    pub fn icon_px(&self) -> u32 {
        self.icon_px
    }

    /// Looks again for the icons that weren't found.
    pub fn look_for_icons(&mut self) {
        self.icons.retain(|_, i| i.is_some());
    }

    /// Keeps the icons on the dock, to be there at once the next time.
    pub fn keep_icons(&mut self) {
        self.kept = HashMap::new();
        let icons = self.apps.items.iter().filter_map(|app| {
            // Not the one shown until its own was read.
            if self.far_waiting.contains(&app.key) {
                return None;
            }
            let p = self.icons.get(&app.key)?.as_ref()?.pixels()?;
            Some(kept::Item {
                name: app.key.clone(),
                note: kept_stamp(app)?,
                width: p.width,
                height: p.height,
                data: p.data,
            })
        });
        let (icons, key) = (icons.collect::<Vec<_>>(), self.icon_px.to_string());
        let _ = std::thread::Builder::new().spawn(move || {
            if kept::items(KEPT_ICONS, &key) != icons {
                kept::keep_items(KEPT_ICONS, &key, &icons);
            }
        });
    }

    /// How long everything on the dock is.
    pub fn parts(&self, room: Room, hdr: Option<bool>) -> Parts {
        let r = &self.renderer;
        let st = &self.styles;
        let up = room.upright;
        let apps = self.apps.items.iter().map(|a| {
            if self.labelled(a, up) {
                let w = LABEL_X + r.measure(&self.label(a), &st.label) + LABEL_END;
                (LABEL_MIN, w.ceil().clamp(LABEL_MIN, self.label_max()))
            } else {
                (TILE, TILE)
            }
        });
        let pc = self.pc_len(up);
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
        let mut parts = Parts {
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
            ..Default::default()
        };
        self.more_parts(&mut parts, room);
        parts
    }

    /// The width of the time, the same for every time of as many digits.
    pub fn time_width(&self) -> f32 {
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
                let name = match self.labels {
                    true => self.label(a),
                    false => a.name.as_slice().into(),
                };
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
            // One that belongs to another (a dialog, a sticky note) stands for that one.
            let fg = match app.windows.contains(&fg) {
                true => fg,
                false => crow_win32::otherwin::root_owner(fg),
            };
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
                && let Err(e) = crate::opening::open(p)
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
            Hit::More => Some(utf16("More apps")),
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
            Hit::Volume => Some(utf16(&match self.volume {
                Some((_, true)) => "Muted  ·  middle button to unmute".into(),
                Some((level, _)) => format!(
                    "Volume {:.0} %  ·  scroll to change, middle button to mute",
                    level * 100.0
                ),
                None => "No audio output device".to_string(),
            })),
            Hit::Desktop => Some(utf16("Show desktop")),
            Hit::Hdr => None, // depends on the monitor: see `hdr_tooltip`
            Hit::Date | Hit::Clock => Some(utf16(&self.clocks())),
            Hit::Search => Some(utf16("Search apps and files")),
            Hit::MediaBack => Some(utf16("Previous")),
            Hit::MediaNext => Some(utf16("Next")),
            Hit::Extra(card) => self.extra_tooltip(card).map(|t| utf16(&t)),
        }
    }

    /// The time here and in the places the user chose, a line each.
    fn clocks(&self) -> String {
        let now = clock::now();
        let date = String::from_utf16_lossy(&now.date_words("dddd, MMMM d"));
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
        // A part in the middle of the bar, whose glass hides the shadow under it.
        let inside = only.is_some_and(|o| {
            let (x, y) = (radius.max(2.0), 2.0);
            glass.is_some()
                && c.glass().is_none()
                && (o.x >= x && o.right() <= w - x)
                && (o.y >= y && o.bottom() <= h - y)
        });
        let glass = glass.filter(|_| c.glass().is_none());
        match glass {
            _ if shape.bar || inside => {}
            Some(_) => c.shadow_around(bar, radius, 4.0, 16.0, SHADOW),
            None => c.shadow(bar, radius, 4.0, 16.0, SHADOW),
        }
        match glass {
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
        } else if !inside {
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
        if l.start.w > 0.0
            && let Some(bg) = tile_bg(Hit::Start, false)
        {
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
        if l.start.w > 0.0 && shows(&l.start) {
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
            // Where there is no room for a label, there is the icon.
            let labelled = self.labelled(app, l.upright) && r.w >= LABEL_MIN;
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
                c.text(&self.label(app), &self.styles.label, at, color);
            }
            let seen = match self.bar.dim && app.windows.is_empty() {
                true => 0.45,
                false => 1.0,
            };
            match self.icons.get(&app.key) {
                Some(Some(img)) => c.image(img, ir, seen),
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

        // The ones there is no room for.
        if l.more.w > 0.0 && shows(&l.more) {
            let r = at(l.more);
            let hidden = self.apps.items.get(l.apps.len()..).unwrap_or_default();
            let active = hidden.iter().any(|a| self.is_active(a));
            if let Some(bg) = tile_bg(Hit::More, active) {
                c.fill_round_rect(r, TILE_RADIUS, bg);
            }
            if let Some(amber) = hidden.iter().find_map(|a| self.marks.attention(a)) {
                c.fill_round_rect(r, TILE_RADIUS, amber);
            }
            c.text(&utf16("\u{E712}"), &self.styles.glyph, r, TEXT);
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
            let end = l.media_buttons.map_or(md.right() - 10.0, |b| at(b[0]).x);
            let tw = (end - tx).max(0.0);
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
        if l.tray.w > 0.0 && shows(&l.tray) {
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

        // PC info card: `numbers.rs`.
        if l.pc.w > 0.0 {
            let pc = at(l.pc);
            c.fill_round_rect(pc, CARD_RADIUS, tile_bg(Hit::Pc, false).unwrap_or(CARD));
            self.draw_pc(c, pc, l.upright);
        }

        self.draw_more(c, l, origin, shows);
        let right = [&l.volume, &l.network, &l.hdr, &l.date, &l.clock, &l.desktop];
        if !right.into_iter().any(&shows) {
            return;
        }
        if l.volume.w > 0.0 {
            self.draw_status(c, l, at(l.volume), at(l.network), &tile_bg);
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

        if l.date.w > 0.0 {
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
            self.draw_unread(c, (t.right() - 3.0, t.y + 5.0));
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
        }
        if l.clock.w > 0.0 {
            // Clock card.
            let k = at(l.clock);
            c.fill_round_rect(k, CARD_RADIUS, tile_bg(Hit::Clock, false).unwrap_or(CARD));
            let st = &self.styles;
            let look = match l.upright {
                true => ClockLook::Both,
                false => self.bar.clock_look,
            };
            match look {
                ClockLook::Both => {
                    let time = Rect::new(k.x, k.y + 3.0, k.w, 18.0);
                    let style = match l.upright && self.time_width() > k.w - 4.0 {
                        true => &st.time_small,
                        false => &st.time,
                    };
                    c.text(&self.cal.time, style, time, TEXT);
                    let date = Rect::new(k.x, k.y + 19.0, k.w, 15.0);
                    c.text(&self.cal.date, &st.date, date, MUTED);
                }
                ClockLook::Time => c.text(&self.cal.time, &st.time, k, TEXT),
                ClockLook::Line => {
                    // With some room to spare: one that fits to the pixel may be cut off.
                    let w = self.time_width();
                    let time = Rect::new(k.x + 10.0, k.y, w + 4.0, k.h);
                    c.text(&self.cal.time, &st.time, time, TEXT);
                    let x = k.x + 12.0 + w + 10.0;
                    let date = Rect::new(x, k.y, (k.right() - x).max(0.0), k.h);
                    c.text(&self.cal.date, &st.clock_date, date, MUTED);
                }
            }
            if l.date.w <= 0.0 {
                self.draw_unread(c, (k.right() - 5.0, k.y + 5.0));
            }
        }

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

    /// How many notifications there are that the user hasn't seen, around a point.
    fn draw_unread(&self, c: &mut Canvas<'_>, (x, y): (f32, f32)) {
        if self.unread == 0 {
            return;
        }
        c.fill_ellipse(x, y, 7.0, 7.0, ACCENT);
        let n = match self.unread {
            n @ 1..=9 => n.to_string(),
            _ => "9+".into(),
        };
        let at = Rect::new(x - 7.0, y - 7.0, 14.0, 14.0);
        c.text(&utf16(&n), &self.styles.badge, at, TEXT);
    }

    /// The network and volume card, in `v`; the network's part is `n`.
    fn draw_status(
        &self,
        c: &mut Canvas<'_>,
        l: &Layout,
        v: Rect,
        n: Rect,
        tile_bg: &dyn Fn(Hit, bool) -> Option<Color>,
    ) {
        let status_bg = tile_bg(Hit::Volume, false)
            .or(tile_bg(Hit::Network, false))
            .unwrap_or(CARD);
        c.fill_round_rect(v, CARD_RADIUS, status_bg);
        // Network glyph (Segoe Fluent Icons): Wi-Fi bars, cellular, Ethernet, or offline.
        use crow_win32::network::Kind;
        let (with_network, with_volume) = (n.w > 0.0, n.w < v.w);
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
        if with_network {
            c.text(
                &utf16(&net_glyph.to_string()),
                &self.styles.glyph,
                match (l.upright, with_volume) {
                    (_, false) => n,
                    (true, _) => Rect::new(n.x + 5.0, n.y, n.w - 5.0, n.h),
                    (false, _) => Rect::new(n.x + 8.0, n.y, 22.0, n.h),
                },
                net_color,
            );
        }
        if !with_volume {
            return;
        }
        let v = match (with_network, l.upright) {
            (true, _) => Rect::new(n.right(), v.y, v.right() - n.right(), v.h),
            (false, true) => Rect::new(v.x, v.y, v.w + 5.0, v.h),
            (false, false) => Rect::new(v.x + 8.0, v.y, v.w - 8.0, v.h),
        };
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
/// The dock's icons, kept for the next start.
const KEPT_ICONS: &str = "dock";

/// What an app's icon was made from, as it is now; `None` for one that is not kept. Far
/// away, the file is not looked at: the icon kept is taken as it is.
fn kept_stamp(app: &App) -> Option<String> {
    let path = app
        .path
        .as_deref()
        .filter(|_| !app.key.starts_with("hwnd:"))?;
    let exe = path.to_ascii_lowercase().ends_with(".exe");
    exe.then(|| match far(app) {
        Some(_) => "far".to_string(),
        None => kept::stamp(path),
    })
}

/// The file of an app that is not on a drive of the PC's own (a network share, a drive letter
/// of one, a stick): what Windows says of it may take 20 s.
fn far(app: &App) -> Option<&str> {
    let p = app
        .path
        .as_deref()
        .filter(|_| !app.key.starts_with("hwnd:"))?;
    let b = p.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let file = drive || p.starts_with(r"\\");
    (file && !crow_win32::files::is_on_fixed_drive(p)).then_some(p)
}

/// The icon of a far app until its own was read: its window's, or that of its kind.
fn icon_for_now(r: &Renderer, app: &App, path: &str) -> Option<Image> {
    let window = app.windows.first().and_then(|h| icon::window_icon(*h, 50));
    let folder = std::path::Path::new(path).extension().is_none();
    let icon = window.or_else(|| icon::of_kind(path, folder))?;
    r.image_from_icon(&icon).ok()
}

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

#[cfg(test)]
mod tests {
    use super::*;

    /// What is on a share or a stick is not looked at on the dock's thread: of a share that is
    /// gone Windows says nothing for 20 s. What is on the PC's own drives is, and what is no
    /// file (a Store app, a window) is no such thing.
    #[test]
    fn far_apps_are_known_by_their_paths() {
        let app = |key: &str, path: &str| App {
            key: key.into(),
            path: Some(path.into()),
            name: Vec::new(),
            windows: Vec::new(),
            pinned: true,
            alone: None,
        };
        let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let notepad = format!(r"{windows}\notepad.exe");
        assert_eq!(far(&app("n", &notepad)), None);
        let unc = r"\\192.0.2.1\tools\x.exe";
        let began = std::time::Instant::now();
        assert_eq!(far(&app("x", unc)), Some(unc));
        assert_eq!(kept_stamp(&app("x", unc)).as_deref(), Some("far"));
        assert!(began.elapsed().as_millis() < 500);
        let store = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        assert_eq!(far(&app(store, store)), None);
        assert_eq!(far(&app("hwnd:1", unc)), None);
    }
}
