//! "Identify": each display's number, large, on it for a few seconds. The numbers take neither
//! the focus nor clicks.

use crow_render::{Align, Canvas, Color, LayeredSurface, Rect, Renderer, TextStyle};
use crow_theme::{BORDER, FONT_DISPLAY, MENU, TEXT};
use crow_win32::msg::{WM_PAINT, WM_TIMER};
use crow_win32::{
    Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, dpi, monitor,
};

const SHOW: u32 = crow_win32::msg::WM_APP + 1;
const HIDE_MS: u32 = 3000;
const SIZE: f32 = 220.0;

/// The numbers on the displays, gone when dropped.
pub struct Numbers {
    _windows: Vec<Window>,
    _class: WindowClass,
}

struct Number {
    text: String,
    rect: PxRect,
    renderer: Renderer,
    style: TextStyle,
    surface: Option<LayeredSurface>,
}

impl Numbers {
    pub fn show(dpi: u32) -> crow_win32::Result<Self> {
        let class = WindowClass::register("CrowShell.Identify")?;
        let mut windows = Vec::new();
        let names = monitor::devices();
        for m in monitor::named() {
            let device = names.iter().find(|n| n.0 == m.name);
            let text: String = device.map_or(String::new(), |d| {
                d.1.chars().filter(char::is_ascii_digit).collect()
            });
            let area = m.rects.monitor;
            let side = dpi::to_px(SIZE, dpi);
            let (x, y) = (
                area.left + (area.width() - side) / 2,
                area.top + (area.height() - side) / 2,
            );
            let renderer = Renderer::new()?;
            let number = Number {
                style: renderer.text_style(
                    FONT_DISPLAY,
                    120.0,
                    crow_render::WEIGHT_SEMIBOLD,
                    Align::Center,
                )?,
                renderer,
                text,
                rect: PxRect {
                    left: x,
                    top: y,
                    right: x + side,
                    bottom: y + side,
                },
                surface: None,
            };
            let opts = WindowOptions {
                title: "Display number".into(),
                kind: WindowKind::Overlay,
                width_dips: SIZE,
                height_dips: SIZE,
                no_redirection_bitmap: false,
            };
            let w = Window::create(&class, &opts, Box::new(number))?;
            w.win().post(SHOW, dpi as usize, 0);
            windows.push(w);
        }
        Ok(Self {
            _windows: windows,
            _class: class,
        })
    }
}

fn draw(c: &mut Canvas<'_>, text: &str, style: &TextStyle) {
    let r = Rect::new(8.0, 8.0, SIZE - 16.0, SIZE - 16.0);
    c.shadow(r, 24.0, 2.0, 8.0, Color::rgba(0, 0, 0, 0.45));
    c.fill_round_rect(r, 24.0, MENU);
    c.stroke_round_rect(r.inset(0.5, 0.5), 23.5, BORDER, 1.0);
    let t: Vec<u16> = text.encode_utf16().collect();
    c.text(&t, style, r, TEXT);
}

impl WindowHandler for Number {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            SHOW => {
                let mut s = LayeredSurface::new(win);
                let r = s.draw(&self.renderer, self.rect, m.wparam as u32, |c| {
                    draw(c, &self.text, &self.style)
                });
                if let Err(e) = r {
                    eprintln!("display number: {e}");
                }
                self.surface = Some(s);
                win.set_visible(true);
                win.set_timer(1, HIDE_MS);
            }
            WM_TIMER => {
                win.kill_timer(1);
                win.set_visible(false);
                if let Some(s) = self.surface.take() {
                    s.put_away();
                }
            }
            WM_PAINT => win.paint(|| ()),
            _ => return None,
        }
        Some(0)
    }
}
