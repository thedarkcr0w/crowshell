//! Shows a piece of live glass for a few seconds: `cargo run --example pane -- x y`.
use crow_render::{Color, LayeredSurface, Rect, Renderer};
use crow_win32::glass::{Pane, Shape};
use crow_win32::{Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions};

struct H;
impl WindowHandler for H {
    fn on_message(&mut self, w: Win, m: Msg) -> Option<isize> {
        if m.id == crow_win32::msg::WM_TIMER {
            w.kill_timer(1);
            w.close();
            return Some(0);
        }
        if m.id == crow_win32::msg::WM_DESTROY {
            crow_win32::msg::post_quit(0);
        }
        None
    }
}

fn main() -> crow_render::Result<()> {
    let a: Vec<i32> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    let (x, y) = (a[0], a[1]);
    let _com = crow_win32::com::init_sta();
    let _ = crow_win32::dpi::enable_per_monitor_v2();
    let r = Renderer::new()?;
    let class = WindowClass::register("PaneTest")?;
    let w = Window::create(
        &class,
        &WindowOptions {
            title: "pane".into(),
            kind: WindowKind::LayeredDock,
            width_dips: 10.0,
            height_dips: 10.0,
            no_redirection_bitmap: false,
        },
        Box::new(H),
    )?;
    let mut s = LayeredSurface::new(w.win());
    let rect = PxRect {
        left: x,
        top: y,
        right: x + 500,
        bottom: y + 120,
    };
    s.draw(&r, rect, 96, |c| {
        let p = Rect::new(20.0, 20.0, 460.0, 80.0);
        c.fill_round_rect(p, 22.0, Color::rgba(20, 20, 24, 0.35));
        c.stroke_round_rect(
            p.inset(0.5, 0.5),
            21.5,
            Color::rgba(255, 255, 255, 0.3),
            1.0,
        );
    })?;
    w.show();
    let mut pane = Pane::behind(w.win())?;
    pane.set(
        &[Shape {
            rect: PxRect {
                left: 20,
                top: 20,
                right: 480,
                bottom: 100,
            },
            radius: 22.0,
        }],
        255,
    )?;
    w.win().set_timer(1, 6000);
    std::process::exit(crow_win32::msg::run_message_loop());
}
