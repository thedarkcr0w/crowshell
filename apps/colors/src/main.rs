//! CrowShell Colors: picks a color from the screen and copies it (Win+Shift+C, which the dock
//! hears), and a window with the colors that were picked, to fine-tune and to copy in any
//! format.
//!
//! ```text
//! crowshell-colors               # the window
//! crowshell-colors --pick        # pick; a second one ends the first
//! crowshell-colors --measure     # how long picking takes to be ready; nothing is shown
//! crowshell-colors --snapshot out.png [pill | lens | own | gray]
//! ```
//!
//! Known gaps: on an HDR display the colors are the ones Windows gives other programs, of
//! SDR; what an app protects from capture is black.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod convert;
mod editor;
mod names;
mod picker;

use std::process::ExitCode;
use std::time::{Duration, Instant};

use crow_config::colors::Colors;
use crow_render::{Backend, Color, Rect, Renderer};
use crow_ui::app::{self, Ev};
use crow_win32::shell::Bgra;
use crow_win32::{Hwnd, PxRect, console, dpi, msg};

use editor::Editor;

/// The window, on the color that was picked last.
fn edit(r: Renderer) -> crow_win32::Result<()> {
    crow_ui::glass::load();
    let a = Editor::new(&r, Colors::load(), true)?;
    let o = app::Options {
        class: editor::CLASS,
        title: "Colors".into(),
        size: editor::SIZE,
        min: editor::MIN,
        caption: editor::TITLE_H,
        backend: Backend::Software,
    };
    app::run(o, r, a)
}

fn pick(began: Instant, from_editor: bool) -> crow_win32::Result<()> {
    if let Some(h) = Hwnd::find_by_class(picker::CLASS) {
        h.post(picker::STOP, 0, 0);
        return Ok(());
    }
    if from_editor {
        std::thread::sleep(Duration::from_millis(260)); // until it is out of the picture
    }
    crow_ui::glass::load();
    let r = Renderer::new()?;
    let out = picker::run(&r, &Colors::load(), false, began)?;
    let new = !out.picked.is_empty();
    if new {
        let mut kept = Colors::load();
        out.picked.iter().for_each(|c| kept.add(*c));
        if let Err(e) = kept.save() {
            eprintln!("colors not saved: {e}");
        }
    }
    let open = Hwnd::find_by_class(editor::CLASS);
    match open {
        Some(h) if new || from_editor => {
            let forward = out.editor || from_editor;
            if forward {
                h.allow_foreground();
            }
            let what = usize::from(new) | usize::from(forward) << 1;
            h.post(msg::register(editor::CHANGED), what, 0);
            Ok(())
        }
        None if out.editor => edit(r),
        _ => Ok(()),
    }
}

/// A made-up picture to pick from: bands of color.
fn made_up() -> (PxRect, Bgra) {
    let (w, h) = (640u32, 400u32);
    let data = (0..w * h).flat_map(|i| {
        let (x, y) = (i % w, i / w);
        let hue = f64::from(x / 8) / f64::from(w / 8) * 360.0;
        let val = 1.0 - f64::from(y / 8) / f64::from(h / 8) * 0.8;
        let (r, g, b) = convert::from_hsv([hue, 0.75, val]);
        [b, g, r, 255]
    });
    let px = Bgra {
        width: w,
        height: h,
        data: data.collect(),
    };
    let rect = PxRect {
        left: 0,
        top: 0,
        right: w as i32,
        bottom: h as i32,
    };
    (rect, px)
}

/// The pill over a made-up screen.
fn pill(out: &str, r: &Renderer, lens: bool) -> crow_win32::Result<()> {
    let (rect, px) = made_up();
    let image = r.image_from_pixels(
        &crow_render::Pixels {
            width: px.width,
            height: px.height,
            data: px.data.clone(),
        },
        96.0,
    )?;
    let shots = [picker::Shot::new(rect, px)];
    let at = (373, 117);
    let color = picker::color_at(&shots, at.0, at.1).unwrap_or_default();
    let across = if lens { 17 } else { 0 };
    let around = picker::around(&shots, at, across);
    let look = picker::Pill::new(r)?;
    let value = convert::write("#%ReX%GrX%BlX", color);
    let says = picker::Says {
        color,
        value: &value,
        copied: false,
        hdr: false,
        around: &around,
        across,
    };
    let (w, h) = look.size(r, &says);
    let (sw, sh) = (640.0, 400.0);
    r.snapshot(640, 400, 96, out, |c| {
        c.image(&image, Rect::new(0.0, 0.0, sw, sh), 1.0);
        let white = Color::rgba(255, 255, 255, 1.0);
        let (x, y) = (at.0 as f32, at.1 as f32);
        c.line((x - 10.0, y), (x + 10.0, y), white, 1.5);
        c.line((x, y - 10.0), (x, y + 10.0), white, 1.5);
    })?;
    // The pill is as large as its window: a picture of its own.
    let own = out.replace(".png", "-alone.png");
    r.snapshot(w as u32, h as u32, 96, &own, |c| look.draw(c, &says))
}

fn snapshot(out: &str, what: &str, r: &Renderer) -> crow_win32::Result<()> {
    if matches!(what, "pill" | "lens") {
        return pill(out, r, what == "lens");
    }
    let mut kept = Colors {
        own: vec![("Mine".into(), "Color.FromRgb(%Re, %Gr, %Bl)".into())],
        ..Default::default()
    };
    for c in [
        (30, 30, 34),
        (255, 179, 64),
        (191, 90, 242),
        (255, 69, 58),
        (46, 139, 87),
        (245, 222, 179),
        (118, 118, 118),
        (30, 144, 255),
    ] {
        kept.add(c);
    }
    if what == "gray" {
        kept.add((118, 118, 118));
    }
    let mut a = Editor::new(r, kept, false)?;
    app::snapshot(out, editor::SIZE, r, &mut a, |d| {
        if what == "own" {
            d.click((3, 0));
            d.type_text("Mine too");
            d.tell(Ev::Char('!'));
        }
    })
}

fn main() -> ExitCode {
    let began = Instant::now();
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = app::snapshot_arg(&mut args);
    let go = || -> crow_win32::Result<()> {
        if let Some(out) = shot {
            let what = args.first().map_or("", String::as_str);
            return snapshot(&out, what, &Renderer::new()?);
        }
        match args.first().map(String::as_str) {
            Some("--pick") => pick(began, false),
            Some(editor::PICK_SOON) => pick(began, true),
            Some("--measure") => {
                crow_win32::window::keep_hidden();
                let r = Renderer::new()?;
                picker::run(&r, &Colors::load(), true, began).map(|_| ())
            }
            _ => {
                if let Some(h) = Hwnd::find_by_class(editor::CLASS) {
                    h.restore();
                    h.activate();
                    return Ok(());
                }
                edit(Renderer::new()?)
            }
        }
    };
    match go() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}
