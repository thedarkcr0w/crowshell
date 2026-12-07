//! CrowShell shell process. For now: the floating dock (spec §5, M1).
//!
//! On the development machine the dock runs *beside* Explorer: it registers as an appbar so
//! Explorer reserves a band above its own taskbar, and maximized windows stop above the dock.
//! Nothing about the session's shell configuration is changed.
//!
//! - One button per taskbar-eligible window (icon, and title when there is room). Click to
//!   activate; click the active window to minimize it; middle-click to ask it to close.
//! - Clock and date in the user's locale. Right-click the clock to arm "Quit", then click it.
//! - Event-driven like the spike: WinEvents for windows, appbar notifications for layout,
//!   one one-shot timer per minute for the clock. Idle CPU should be zero between minutes.
//!
//! ```text
//! crowshell [--backend software|hardware]
//! ```
//!
//! Software Direct2D is the default: the dock redraws only on change, and the hardware path
//! costs about 55 MiB per process on the reference machine (docs/measurements).

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod layout;

use std::collections::{HashMap, HashSet};
use std::process::ExitCode;

use crow_render::{
    Align, Backend, Canvas, Color, Frame, Image, Rect, Renderer, Surface, TextStyle,
};
use crow_tasklist::WindowList;
use crow_win32::appbar::{self, AppBar, Notification};
use crow_win32::dwm::{self, Backdrop};
use crow_win32::msg::{self, *};
use crow_win32::winevent::{self, WinEventHook};
use crow_win32::{
    Hwnd, Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, clock,
    console, dpi, icon, monitor, process,
};

use layout::{BAND_H, DOCK_H, EDGE_GAP, Layout};

const CLASS: &str = "CrowShell.Dock";

const NOTIFY_WINEVENTS: u32 = WM_APP + 1;
const NOTIFY_APPBAR: u32 = WM_APP + 2;
const RELAYOUT: u32 = WM_APP + 3;

const TIMER_CLOCK: usize = 1;
const TIMER_QUIT_DISARM: usize = 2;
const QUIT_ARMED_MS: u32 = 3000;
/// Upper bound on waiting for a busy window to answer `WM_GETICON`.
const ICON_TIMEOUT_MS: u32 = 50;

struct Palette {
    base: Color,
    panel: Color,
    text: Color,
    text_dim: Color,
    hover: Color,
    active: Color,
    accent: Color,
    running: Color,
    separator: Color,
    placeholder: Color,
    danger: Color,
}

const GLASS: Palette = Palette {
    base: Color::TRANSPARENT,
    panel: Color::rgba(20, 20, 24, 0.30),
    text: Color::rgba(255, 255, 255, 0.92),
    text_dim: Color::rgba(255, 255, 255, 0.55),
    hover: Color::rgba(255, 255, 255, 0.08),
    active: Color::rgba(255, 255, 255, 0.15),
    accent: Color::rgba(96, 165, 250, 1.0),
    running: Color::rgba(255, 255, 255, 0.40),
    separator: Color::rgba(255, 255, 255, 0.14),
    placeholder: Color::rgba(255, 255, 255, 0.16),
    danger: Color::rgba(220, 38, 38, 0.90),
};

const OPAQUE: Palette = Palette {
    base: Color::rgba(32, 32, 36, 1.0),
    panel: Color::TRANSPARENT,
    ..GLASS
};

struct Styles {
    label: TextStyle,
    time: TextStyle,
    date: TextStyle,
    letter: TextStyle,
    quit: TextStyle,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Item(usize),
    Clock,
}

struct App {
    backend: Backend,
    opaque: bool,
    renderer: Renderer,
    styles: Styles,
    surface: Option<Surface>,
    hooks: Vec<WinEventHook>,
    list: WindowList,
    /// Icon per window; `None` means none could be read (a letter is drawn instead).
    icons: HashMap<Hwnd, Option<Image>>,
    appbar: Option<AppBar>,
    band: Option<PxRect>,
    /// Lowered while a fullscreen application runs on the monitor.
    topmost: bool,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    tracking_leave: bool,
    time: Vec<u16>,
    date: Vec<u16>,
    quit_armed: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl App {
    fn new(backend: Backend) -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        let font = "Segoe UI";
        let styles = Styles {
            label: renderer.text_style(font, 12.5, crow_render::WEIGHT_NORMAL, Align::Leading)?,
            time: renderer.text_style(font, 13.0, crow_render::WEIGHT_SEMIBOLD, Align::Center)?,
            date: renderer.text_style(font, 11.5, crow_render::WEIGHT_NORMAL, Align::Center)?,
            letter: renderer.text_style(font, 12.0, crow_render::WEIGHT_SEMIBOLD, Align::Center)?,
            quit: renderer.text_style(font, 13.0, crow_render::WEIGHT_SEMIBOLD, Align::Center)?,
        };
        Ok(Self {
            backend,
            opaque: false,
            renderer,
            styles,
            surface: None,
            hooks: Vec::new(),
            list: WindowList::default(),
            icons: HashMap::new(),
            appbar: None,
            band: None,
            topmost: true,
            hover: None,
            pressed: None,
            tracking_leave: false,
            time: Vec::new(),
            date: Vec::new(),
            quit_armed: false,
        })
    }

    fn palette(&self) -> &'static Palette {
        if self.opaque { &OPAQUE } else { &GLASS }
    }

    fn on_create(&mut self, win: Win) {
        if let Err(e) =
            dwm::set_dark_mode(win.hwnd(), true).and_then(|_| dwm::set_round_corners(win.hwnd()))
        {
            eprintln!("dwm attributes: {e}");
        }
        if let Err(e) = dwm::set_backdrop(win.hwnd(), Backdrop::Acrylic) {
            eprintln!("backdrop unavailable, drawing opaque: {e}");
            self.opaque = true;
        }
        self.surface = Some(Surface::new(win, self.backend));

        match AppBar::register(win, NOTIFY_APPBAR) {
            Ok(ab) => self.appbar = Some(ab),
            Err(e) => eprintln!("appbar registration failed, not reserving screen space: {e}"),
        }

        winevent::set_notify(win, NOTIFY_WINEVENTS);
        // Same narrow ranges as the spike; LOCATIONCHANGE (0x800B) stays outside all of them.
        let ranges = [
            (
                winevent::EVENT_SYSTEM_FOREGROUND,
                winevent::EVENT_SYSTEM_FOREGROUND,
            ),
            (
                winevent::EVENT_SYSTEM_MINIMIZESTART,
                winevent::EVENT_SYSTEM_MINIMIZEEND,
            ),
            (winevent::EVENT_OBJECT_CREATE, winevent::EVENT_OBJECT_HIDE),
            (
                winevent::EVENT_OBJECT_NAMECHANGE,
                winevent::EVENT_OBJECT_NAMECHANGE,
            ),
            (
                winevent::EVENT_OBJECT_CLOAKED,
                winevent::EVENT_OBJECT_UNCLOAKED,
            ),
        ];
        for (min, max) in ranges {
            match WinEventHook::install(min, max) {
                Ok(h) => self.hooks.push(h),
                Err(e) => eprintln!("WinEvent hook {min:#x}-{max:#x} failed: {e}"),
            }
        }
        self.list.resync();
        self.list.foreground = crow_win32::hwnd::foreground();
        self.sync_icons();
        self.update_clock(win);
        // Position after creation returns, outside WM_CREATE.
        win.post(RELAYOUT, 0, 0);
    }

    /// Loads icons for new windows and forgets icons of windows that left the list.
    fn sync_icons(&mut self) {
        let live: HashSet<Hwnd> = self.list.entries.iter().map(|e| e.hwnd).collect();
        self.icons.retain(|h, _| live.contains(h));
        for e in &self.list.entries {
            if !self.icons.contains_key(&e.hwnd) {
                let img = load_icon(&self.renderer, e.hwnd);
                if std::env::var_os("CROWSHELL_DEBUG").is_some() {
                    eprintln!(
                        "icon {:?} {}: {}",
                        e.hwnd,
                        String::from_utf16_lossy(&e.process),
                        if img.is_some() {
                            "loaded"
                        } else {
                            "unavailable"
                        }
                    );
                }
                self.icons.insert(e.hwnd, img);
            }
        }
    }

    /// Reserves the band at the bottom of the primary monitor, then places the dock in it.
    fn reserve(&mut self, win: Win) {
        let Some(mon) = monitor::primary() else {
            eprintln!("primary monitor unavailable");
            return;
        };
        let thickness = dpi::to_px(BAND_H, win.dpi());
        let band = match &self.appbar {
            Some(ab) => {
                // An appbar notification can follow our own SETPOS; only set again when the
                // answer changed, so two appbars cannot ping-pong.
                let wanted = ab.query_bottom(mon.monitor, thickness);
                if Some(wanted) == self.band {
                    wanted
                } else {
                    ab.reserve_bottom(mon.monitor, thickness)
                }
            }
            None => PxRect {
                top: mon.work.bottom - thickness,
                ..mon.work
            },
        };
        self.band = Some(band);
        self.place(win);
    }

    fn layout(&self, win: Win) -> Layout {
        let band_w = self.band.map_or(0, |b| b.width());
        let max_w = dpi::to_dips(band_w, win.dpi()) - 2.0 * EDGE_GAP;
        Layout::new(self.list.entries.len(), max_w)
    }

    /// Sizes the dock to its content and centers it in the band.
    fn place(&self, win: Win) {
        let Some(band) = self.band else { return };
        let d = win.dpi();
        let w = dpi::to_px(self.layout(win).width, d);
        let h = dpi::to_px(DOCK_H, d);
        let left = band.left + (band.width() - w) / 2;
        let top = band.top + (band.height() - h) / 2;
        win.place(
            PxRect {
                left,
                top,
                right: left + w,
                bottom: top + h,
            },
            self.topmost,
        );
        win.invalidate();
    }

    fn update_clock(&mut self, win: Win) {
        let now = clock::now();
        let (time, date) = (now.time_short(), now.date_short());
        if time != self.time || date != self.date {
            self.time = time;
            self.date = date;
            win.invalidate();
        }
        // One-shot, re-armed each minute: the only periodic wake-up in the dock.
        win.kill_timer(TIMER_CLOCK);
        win.set_timer(TIMER_CLOCK, now.ms_until_next_minute() + 20);
    }

    fn hit(&self, win: Win, m: &Msg) -> Option<Hit> {
        let (x, y) = m.point();
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(x, d), dpi::to_dips(y, d));
        let l = self.layout(win);
        if l.clock().contains(x, y) {
            return Some(Hit::Clock);
        }
        (0..l.visible)
            .find(|&i| l.item(i).contains(x, y))
            .map(Hit::Item)
    }

    fn click_item(&self, i: usize) {
        let Some(e) = self.list.entries.get(i) else {
            return;
        };
        if self.list.foreground == Some(e.hwnd) && !e.minimized {
            e.hwnd.minimize();
        } else if !e.hwnd.activate() {
            eprintln!("activation refused for {:?} (foreground lock)", e.hwnd);
        }
    }

    fn paint(&mut self, win: Win) {
        let pal = self.palette();
        let l = self.layout(win);
        let App {
            surface,
            renderer,
            styles,
            list,
            icons,
            hover,
            time,
            date,
            quit_armed,
            ..
        } = self;
        let Some(surface) = surface.as_mut() else {
            win.paint(|| ());
            return;
        };
        let result = win.paint(|| {
            surface.draw(renderer, |c| {
                let view = View {
                    pal,
                    st: styles,
                    l: &l,
                    list,
                    icons,
                    hover: *hover,
                    time,
                    date,
                    quit_armed: *quit_armed,
                };
                view.draw(c);
            })
        });
        if std::env::var_os("CROWSHELL_DEBUG").is_some() {
            eprintln!(
                "paint: {result:?} client {:?} dpi {}",
                win.client_size_px(),
                win.dpi()
            );
        }
        match result {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("draw failed: {e}"),
        }
    }

    fn set_hover(&mut self, win: Win, hover: Option<Hit>) {
        if hover != self.hover {
            self.hover = hover;
            win.invalidate();
        }
    }
}

/// Reads a window's icon, falling back to its executable's icon.
fn load_icon(r: &Renderer, h: Hwnd) -> Option<Image> {
    let icon = icon::window_icon(h, ICON_TIMEOUT_MS).or_else(|| {
        let path = process::image_path(h.process_id()?).ok()?;
        icon::file_icon(&path)
    })?;
    r.image_from_icon(&icon).ok()
}

/// Everything one frame needs, borrowed.
struct View<'a> {
    pal: &'a Palette,
    st: &'a Styles,
    l: &'a Layout,
    list: &'a WindowList,
    icons: &'a HashMap<Hwnd, Option<Image>>,
    hover: Option<Hit>,
    time: &'a [u16],
    date: &'a [u16],
    quit_armed: bool,
}

impl View<'_> {
    fn draw(&self, c: &mut Canvas<'_>) {
        let (w, h) = c.size();
        let pal = self.pal;
        c.clear(pal.base);
        c.fill_rect(Rect::new(0.0, 0.0, w, h), pal.panel);

        for (i, e) in self.list.entries.iter().enumerate().take(self.l.visible) {
            let r = self.l.item(i);
            let active = self.list.foreground == Some(e.hwnd) && !e.minimized;
            if active {
                c.fill_round_rect(r, 6.0, pal.active);
            } else if self.hover == Some(Hit::Item(i)) {
                c.fill_round_rect(r, 6.0, pal.hover);
            }

            let icon_r = self.l.icon(r);
            let opacity = if e.minimized { 0.5 } else { 1.0 };
            match self.icons.get(&e.hwnd) {
                Some(Some(img)) => c.image(img, icon_r, opacity),
                _ => {
                    c.fill_round_rect(icon_r, 5.0, pal.placeholder);
                    let letter: Vec<u16> = e
                        .process
                        .iter()
                        .copied()
                        .take(1)
                        .map(|u| {
                            char::from_u32(u as u32).map_or(u, |ch| ch.to_ascii_uppercase() as u16)
                        })
                        .collect();
                    c.text(&letter, &self.st.letter, icon_r, pal.text);
                }
            }
            if let Some(label) = self.l.label(r) {
                let color = if e.minimized { pal.text_dim } else { pal.text };
                c.text(&e.title, &self.st.label, label, color);
            }

            // Indicator: a wide accent pill for the active window, a short one for the rest.
            let (iw, color) = if active {
                (16.0, pal.accent)
            } else if e.minimized {
                (0.0, pal.running)
            } else {
                (6.0, pal.running)
            };
            if iw > 0.0 {
                c.fill_round_rect(
                    Rect::new(r.x + (r.w - iw) / 2.0, r.y + r.h - 3.5, iw, 3.0),
                    1.5,
                    color,
                );
            }
        }

        if let Some(sep) = self.l.separator() {
            c.fill_rect(sep, pal.separator);
        }

        let clock = self.l.clock();
        if self.quit_armed {
            c.fill_round_rect(clock, 6.0, pal.danger);
            c.text(&utf16("Quit dock"), &self.st.quit, clock, pal.text);
            return;
        }
        if self.hover == Some(Hit::Clock) {
            c.fill_round_rect(clock, 6.0, pal.hover);
        }
        let half = clock.h / 2.0;
        c.text(
            self.time,
            &self.st.time,
            Rect::new(clock.x, clock.y + 2.0, clock.w, half),
            pal.text,
        );
        c.text(
            self.date,
            &self.st.date,
            Rect::new(clock.x, clock.y + half - 2.0, clock.w, half),
            pal.text_dim,
        );
    }
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            WM_CREATE => {
                self.on_create(win);
                Some(0)
            }
            RELAYOUT | WM_DISPLAYCHANGE | WM_DPICHANGED => {
                // The suggested WM_DPICHANGED rect is ignored: the dock sizes itself.
                self.reserve(win);
                Some(0)
            }
            NOTIFY_APPBAR => {
                match appbar::decode(&m) {
                    Notification::PosChanged => self.reserve(win),
                    Notification::FullScreen(open) => {
                        self.topmost = !open;
                        self.place(win);
                    }
                    Notification::StateChange | Notification::Other => {}
                }
                Some(0)
            }
            WM_ACTIVATE => {
                if let Some(ab) = &self.appbar {
                    ab.activate();
                }
                None
            }
            WM_WINDOWPOSCHANGED => {
                if let Some(ab) = &self.appbar {
                    ab.window_pos_changed();
                }
                None
            }
            NOTIFY_WINEVENTS => {
                let (events, overflowed) = winevent::drain();
                let before = self.list.entries.len();
                if self.list.apply(&events, overflowed) {
                    self.sync_icons();
                    let n = self.list.entries.len();
                    if let Some(Hit::Item(i)) = self.hover
                        && i >= n
                    {
                        self.hover = None;
                    }
                    if n != before {
                        self.place(win);
                    } else {
                        win.invalidate();
                    }
                }
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_PAINT => {
                self.paint(win);
                Some(0)
            }
            WM_MOUSEMOVE => {
                if !self.tracking_leave {
                    win.track_mouse_leave();
                    self.tracking_leave = true;
                }
                let hit = self.hit(win, &m);
                self.set_hover(win, hit);
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking_leave = false;
                self.pressed = None;
                self.set_hover(win, None);
                Some(0)
            }
            WM_LBUTTONDOWN => {
                self.pressed = self.hit(win, &m);
                Some(0)
            }
            WM_LBUTTONUP => {
                let hit = self.hit(win, &m);
                if hit.is_some() && hit == self.pressed.take() {
                    match hit {
                        Some(Hit::Item(i)) => self.click_item(i),
                        Some(Hit::Clock) if self.quit_armed => win.close(),
                        _ => {}
                    }
                }
                Some(0)
            }
            WM_RBUTTONUP => {
                if self.hit(win, &m) == Some(Hit::Clock) {
                    self.quit_armed = true;
                    win.set_timer(TIMER_QUIT_DISARM, QUIT_ARMED_MS);
                    win.invalidate();
                }
                Some(0)
            }
            WM_MBUTTONUP => {
                if let Some(Hit::Item(i)) = self.hit(win, &m)
                    && let Some(e) = self.list.entries.get(i)
                {
                    e.hwnd.request_close();
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_CLOCK => {
                self.update_clock(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_QUIT_DISARM => {
                win.kill_timer(TIMER_QUIT_DISARM);
                self.quit_armed = false;
                win.invalidate();
                Some(0)
            }
            WM_TIMECHANGE | WM_SETTINGCHANGE => {
                self.update_clock(win);
                None
            }
            WM_POWERBROADCAST => {
                if m.wparam == PBT_APMRESUMEAUTOMATIC as usize {
                    self.update_clock(win);
                }
                None
            }
            WM_DESTROY => {
                win.kill_timer(TIMER_CLOCK);
                win.kill_timer(TIMER_QUIT_DISARM);
                self.appbar = None; // ABM_REMOVE: give the band back
                self.hooks.clear();
                msg::post_quit(0);
                Some(0)
            }
            _ => None,
        }
    }
}

fn parse_args() -> Result<Backend, String> {
    let mut backend = Backend::Software;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--backend" => {
                backend = match it.next().as_deref() {
                    Some("software") => Backend::Software,
                    Some("hardware") => Backend::Hardware,
                    v => return Err(format!("unknown backend {v:?}")),
                }
            }
            "-h" | "--help" => return Err(String::new()),
            v => return Err(format!("unknown argument {v}")),
        }
    }
    Ok(backend)
}

fn main() -> ExitCode {
    console::attach_parent();
    let backend = match parse_args() {
        Ok(b) => b,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("error: {e}");
            }
            eprintln!("usage: crowshell [--backend software|hardware]");
            return ExitCode::from(2);
        }
    };
    if Hwnd::find_by_class(CLASS).is_some() {
        eprintln!("CrowShell dock is already running");
        return ExitCode::from(1);
    }
    match run(backend) {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(backend: Backend) -> crow_win32::Result<i32> {
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    // Keep the apartment alive until after the window and its images are gone.
    let _com = crow_win32::com::init_sta()
        .inspect_err(|e| eprintln!("COM unavailable, icons disabled: {e}"))
        .ok();
    let class = WindowClass::register(CLASS)?;
    let opts = WindowOptions {
        title: "CrowShell dock".into(),
        kind: WindowKind::Dock,
        width_dips: layout::PAD * 2.0 + layout::CLOCK_W,
        height_dips: DOCK_H,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(App::new(backend)?))?;
    if let Err(e) = console::close_on_ctrl(window.win()) {
        eprintln!("Ctrl+C handler not installed: {e}");
    }
    window.show();
    let code = msg::run_message_loop();
    drop(window);
    Ok(code)
}
