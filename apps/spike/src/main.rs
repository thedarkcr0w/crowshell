//! CrowShell M0 spike.
//!
//! A native window drawn with Direct2D/DirectWrite over a DWM system backdrop, listing open
//! top-level windows. The list is kept current by out-of-context WinEvent hooks; the
//! process sleeps in `GetMessageW` and presents a frame only when something changed.
//!
//! ```text
//! crowshell-spike [--backend hardware|software] [--backdrop acrylic|mica|none]
//! crowshell-spike --measure none|hardware|software     # print memory JSON after 3 s, exit
//! ```
//!
//! This binary stays a console program so `--measure` output can be captured; the shell
//! proper will use the Windows subsystem.

#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

use std::process::ExitCode;

use crow_render::{Align, Backend, Canvas, Color, Frame, Rect, Renderer, Surface, TextStyle};
use crow_win32::dwm::{self, Backdrop};
use crow_win32::msg::{self, *};
use crow_win32::process;
use crow_win32::winevent::{self, WinEventHook};
use crow_win32::{Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, dpi};

use crow_tasklist::WindowList;

const NOTIFY_WINEVENTS: u32 = WM_APP + 1;
const TIMER_MEASURE: usize = 1;
const MEASURE_SETTLE_MS: u32 = 3000;

// Layout in DIPs.
const PAD: f32 = 12.0;
const HEADER: f32 = 48.0;
const FOOTER: f32 = 32.0;
const ROW: f32 = 40.0;

struct Palette {
    base: Color,
    panel: Color,
    text: Color,
    text_dim: Color,
    hover: Color,
    selected: Color,
    accent: Color,
}

const DARK_GLASS: Palette = Palette {
    base: Color::TRANSPARENT,
    panel: Color::rgba(18, 18, 22, 0.35),
    text: Color::rgba(255, 255, 255, 0.92),
    text_dim: Color::rgba(255, 255, 255, 0.58),
    hover: Color::rgba(255, 255, 255, 0.07),
    selected: Color::rgba(255, 255, 255, 0.13),
    accent: Color::rgba(96, 165, 250, 1.0),
};

const DARK_OPAQUE: Palette = Palette {
    base: Color::rgba(32, 32, 36, 1.0),
    panel: Color::TRANSPARENT,
    ..DARK_GLASS
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Measure {
    None,
    Render(Backend),
}

struct Args {
    backend: Backend,
    backdrop: Backdrop,
    measure: Option<Measure>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        backend: Backend::Hardware,
        backdrop: Backdrop::Acrylic,
        measure: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--backend" => {
                args.backend = match value()?.as_str() {
                    "hardware" => Backend::Hardware,
                    "software" => Backend::Software,
                    v => return Err(format!("unknown backend {v}")),
                }
            }
            "--backdrop" => {
                args.backdrop = match value()?.as_str() {
                    "acrylic" => Backdrop::Acrylic,
                    "mica" => Backdrop::Mica,
                    "none" => Backdrop::None,
                    v => return Err(format!("unknown backdrop {v}")),
                }
            }
            "--measure" => {
                args.measure = Some(match value()?.as_str() {
                    "none" => Measure::None,
                    "hardware" => Measure::Render(Backend::Hardware),
                    "software" => Measure::Render(Backend::Software),
                    v => return Err(format!("unknown measure mode {v}")),
                })
            }
            "-h" | "--help" => return Err(String::new()),
            v => return Err(format!("unknown argument {v}")),
        }
    }
    if let Some(Measure::Render(b)) = args.measure {
        args.backend = b;
    }
    Ok(args)
}

struct Styles {
    title: TextStyle,
    count: TextStyle,
    row: TextStyle,
    row_dim: TextStyle,
    footer: TextStyle,
}

struct App {
    args: Args,
    renderer: Renderer,
    styles: Styles,
    surface: Option<Surface>,
    hooks: Vec<WinEventHook>,
    list: WindowList,
    events: u64,
    hover: Option<usize>,
    selected: Option<usize>,
    scroll: f32,
    tracking_leave: bool,
}

impl App {
    fn new(args: Args) -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        let font = "Segoe UI";
        let styles = Styles {
            title: renderer.text_style(font, 18.0, crow_render::WEIGHT_SEMIBOLD, Align::Leading)?,
            count: renderer.text_style(font, 13.0, crow_render::WEIGHT_NORMAL, Align::Trailing)?,
            row: renderer.text_style(font, 14.0, crow_render::WEIGHT_NORMAL, Align::Leading)?,
            row_dim: renderer.text_style(
                font,
                12.0,
                crow_render::WEIGHT_NORMAL,
                Align::Trailing,
            )?,
            footer: renderer.text_style(font, 12.0, crow_render::WEIGHT_NORMAL, Align::Leading)?,
        };
        Ok(Self {
            args,
            renderer,
            styles,
            surface: None,
            hooks: Vec::new(),
            list: WindowList::default(),
            events: 0,
            hover: None,
            selected: None,
            scroll: 0.0,
            tracking_leave: false,
        })
    }

    fn palette(&self) -> &'static Palette {
        if self.args.backdrop == Backdrop::None {
            &DARK_OPAQUE
        } else {
            &DARK_GLASS
        }
    }

    fn on_create(&mut self, win: Win) {
        if let Err(e) =
            dwm::set_dark_mode(win.hwnd(), true).and_then(|_| dwm::set_round_corners(win.hwnd()))
        {
            eprintln!("dwm attributes: {e}");
        }
        if let Err(e) = dwm::set_backdrop(win.hwnd(), self.args.backdrop) {
            eprintln!("backdrop unavailable, drawing opaque: {e}");
            self.args.backdrop = Backdrop::None;
        }
        if self.args.measure != Some(Measure::None) {
            self.surface = Some(Surface::new(win, self.args.backend));
        }
        if self.args.measure.is_some() {
            win.set_timer(TIMER_MEASURE, MEASURE_SETTLE_MS);
            return; // measurement isolates rendering cost: no hooks, no list
        }

        winevent::set_notify(win, NOTIFY_WINEVENTS);
        // Narrow ranges on purpose: LOCATIONCHANGE (0x800B) sits between CREATE and
        // NAMECHANGE and fires constantly, so it must not be inside any range.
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
    }

    fn list_rect(&self, win: Win) -> Rect {
        let (w, h) = win.client_size_px();
        let d = win.dpi();
        let (w, h) = (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d));
        Rect::new(
            PAD,
            HEADER,
            (w - 2.0 * PAD).max(0.0),
            (h - HEADER - FOOTER).max(0.0),
        )
    }

    fn max_scroll(&self, win: Win) -> f32 {
        (self.list.entries.len() as f32 * ROW - self.list_rect(win).h).max(0.0)
    }

    fn row_at(&self, win: Win, msg: &Msg) -> Option<usize> {
        let (x, y) = msg.point();
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(x, d), dpi::to_dips(y, d));
        let r = self.list_rect(win);
        if !r.contains(x, y) {
            return None;
        }
        let i = ((y - r.y + self.scroll) / ROW) as usize;
        (i < self.list.entries.len()).then_some(i)
    }

    fn scroll_into_view(&mut self, win: Win, i: usize) {
        let h = self.list_rect(win).h;
        let top = i as f32 * ROW;
        if top < self.scroll {
            self.scroll = top;
        } else if top + ROW > self.scroll + h {
            self.scroll = top + ROW - h;
        }
    }

    fn activate(&self, i: usize) {
        if let Some(e) = self.list.entries.get(i)
            && !e.hwnd.activate()
        {
            eprintln!("activation refused for {:?} (foreground lock)", e.hwnd);
        }
    }

    fn paint(&mut self, win: Win) {
        let pal = self.palette();
        let max_scroll = self.max_scroll(win);
        self.scroll = self.scroll.clamp(0.0, max_scroll);
        let list_rect = self.list_rect(win);
        let App {
            surface,
            renderer,
            styles,
            list,
            hover,
            selected,
            scroll,
            events,
            ..
        } = self;
        let Some(surface) = surface.as_mut() else {
            win.paint(|| ());
            return;
        };
        let frames = surface.frames();
        let backend = surface.backend();
        let result = win.paint(|| {
            surface.draw(renderer, |c| {
                draw(
                    c, pal, styles, list, list_rect, *scroll, *hover, *selected, frames, *events,
                    backend,
                )
            })
        });
        match result {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("draw failed: {e}"),
        }
    }

    fn measure_and_exit(&mut self, win: Win) {
        win.kill_timer(TIMER_MEASURE);
        let m = process::current_memory();
        let mode = match self.args.measure {
            Some(Measure::None) => "none",
            Some(Measure::Render(Backend::Hardware)) => "hardware",
            Some(Measure::Render(Backend::Software)) => "software",
            None => "interactive",
        };
        let frames = self.surface.as_ref().map_or(0, Surface::frames);
        println!(
            "{{\"mode\":\"{mode}\",\"private_bytes\":{},\"working_set\":{},\"peak_working_set\":{},\"page_faults\":{},\"frames\":{frames}}}",
            m.private_bytes, m.working_set, m.peak_working_set, m.page_faults
        );
        win.close();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw(
    c: &mut Canvas<'_>,
    pal: &Palette,
    st: &Styles,
    list: &WindowList,
    list_rect: Rect,
    scroll: f32,
    hover: Option<usize>,
    selected: Option<usize>,
    frames: u64,
    events: u64,
    backend: Backend,
) {
    let (w, h) = c.size();
    c.clear(pal.base);
    c.fill_rect(Rect::new(0.0, 0.0, w, h), pal.panel);

    let header = Rect::new(PAD + 4.0, 0.0, w - 2.0 * PAD - 8.0, HEADER);
    c.text(
        &"Open windows".encode_utf16().collect::<Vec<_>>(),
        &st.title,
        header,
        pal.text,
    );
    let count = format!("{} listed", list.entries.len());
    c.text(
        &count.encode_utf16().collect::<Vec<_>>(),
        &st.count,
        header,
        pal.text_dim,
    );

    // Only rows that intersect the viewport are drawn (virtualized).
    let first = (scroll / ROW) as usize;
    let visible = (list_rect.h / ROW).ceil() as usize + 1;
    for (i, e) in list.entries.iter().enumerate().skip(first).take(visible) {
        let y = list_rect.y + i as f32 * ROW - scroll;
        let row = Rect::new(list_rect.x, y, list_rect.w, ROW);
        if y + ROW <= list_rect.y || y >= list_rect.y + list_rect.h {
            continue;
        }
        if selected == Some(i) {
            c.fill_round_rect(row.inset(0.0, 2.0), 6.0, pal.selected);
        } else if hover == Some(i) {
            c.fill_round_rect(row.inset(0.0, 2.0), 6.0, pal.hover);
        }
        if list.foreground == Some(e.hwnd) {
            c.fill_round_rect(
                Rect::new(row.x + 2.0, row.y + 12.0, 3.0, ROW - 24.0),
                1.5,
                pal.accent,
            );
        }
        let proc_w = (row.w * 0.38).min(180.0);
        let title_rect = Rect::new(row.x + 14.0, row.y, row.w - proc_w - 24.0, ROW);
        let proc_rect = Rect::new(row.x + row.w - proc_w - 10.0, row.y, proc_w, ROW);
        c.text(&e.title, &st.row, title_rect, pal.text);
        c.text(&e.process, &st.row_dim, proc_rect, pal.text_dim);
    }

    let m = process::current_memory();
    let footer = format!(
        "{} · private {:.1} MiB · working set {:.1} MiB · frames {} · events {} · resyncs {}",
        match backend {
            Backend::Hardware => "D2D hardware",
            Backend::Software => "D2D software",
        },
        m.private_bytes as f64 / 1048576.0,
        m.working_set as f64 / 1048576.0,
        frames + 1,
        events,
        list.resyncs,
    );
    let footer_rect = Rect::new(PAD + 4.0, h - FOOTER, w - 2.0 * PAD - 8.0, FOOTER - 4.0);
    c.text(
        &footer.encode_utf16().collect::<Vec<_>>(),
        &st.footer,
        footer_rect,
        pal.text_dim,
    );
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            WM_CREATE => {
                self.on_create(win);
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_PAINT => {
                self.paint(win);
                Some(0)
            }
            WM_SIZE => {
                win.invalidate();
                Some(0)
            }
            WM_DPICHANGED => {
                if let Some((l, t, r, b)) = m.dpi_changed_rect() {
                    win.set_rect_px(l, t, r, b);
                }
                win.invalidate();
                Some(0)
            }
            NOTIFY_WINEVENTS => {
                let (events, overflowed) = winevent::drain();
                self.events += events.len() as u64;
                if self.list.apply(&events, overflowed) {
                    let n = self.list.entries.len();
                    self.selected = self.selected.filter(|&i| i < n);
                    self.hover = self.hover.filter(|&i| i < n);
                    win.invalidate();
                }
                Some(0)
            }
            WM_MOUSEMOVE => {
                if !self.tracking_leave {
                    win.track_mouse_leave();
                    self.tracking_leave = true;
                }
                let hover = self.row_at(win, &m);
                if hover != self.hover {
                    self.hover = hover;
                    win.invalidate();
                }
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking_leave = false;
                if self.hover.take().is_some() {
                    win.invalidate();
                }
                Some(0)
            }
            WM_MOUSEWHEEL => {
                let notches = m.wheel_delta() as f32 / 120.0;
                let max = self.max_scroll(win);
                let next = (self.scroll - notches * ROW * 3.0).clamp(0.0, max);
                if next != self.scroll {
                    self.scroll = next;
                    self.hover = None;
                    win.invalidate();
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                if let Some(i) = self.row_at(win, &m) {
                    self.selected = Some(i);
                    win.invalidate();
                    self.activate(i);
                }
                Some(0)
            }
            WM_KEYDOWN => {
                let n = self.list.entries.len();
                if n == 0 {
                    return None;
                }
                let page = (self.list_rect(win).h / ROW).max(1.0) as usize;
                let cur = self.selected;
                let next = match m.vkey() {
                    k if k == VK_DOWN.0 => Some(cur.map_or(0, |i| (i + 1).min(n - 1))),
                    k if k == VK_UP.0 => Some(cur.map_or(0, |i| i.saturating_sub(1))),
                    k if k == VK_NEXT.0 => Some(cur.map_or(0, |i| (i + page).min(n - 1))),
                    k if k == VK_PRIOR.0 => Some(cur.map_or(0, |i| i.saturating_sub(page))),
                    k if k == VK_HOME.0 => Some(0),
                    k if k == VK_END.0 => Some(n - 1),
                    k if k == VK_RETURN.0 => {
                        if let Some(i) = cur {
                            self.activate(i);
                        }
                        return Some(0);
                    }
                    k if k == VK_ESCAPE.0 => None,
                    _ => return None,
                };
                self.selected = next;
                if let Some(i) = next {
                    self.scroll_into_view(win, i);
                }
                win.invalidate();
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_MEASURE => {
                self.measure_and_exit(win);
                Some(0)
            }
            WM_DESTROY => {
                self.hooks.clear();
                msg::post_quit(0);
                Some(0)
            }
            _ => None,
        }
    }
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("error: {e}");
            }
            eprintln!(
                "usage: crowshell-spike [--backend hardware|software] [--backdrop acrylic|mica|none]\n       crowshell-spike --measure none|hardware|software"
            );
            return ExitCode::from(2);
        }
    };
    match run(args) {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> crow_win32::Result<i32> {
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let class = WindowClass::register("CrowShell.Spike")?;
    let opts = WindowOptions {
        title: "CrowShell spike".into(),
        kind: Default::default(),
        width_dips: 520.0,
        height_dips: 600.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(App::new(args)?))?;
    window.show();
    let code = msg::run_message_loop();
    drop(window);
    Ok(code)
}
