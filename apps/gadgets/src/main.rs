//! CrowShell Gadgets: the desktop gadgets of Windows 7, done again. A clock, the CPU meter's
//! dials, a calendar, sticky notes, what is playing, a slide show, the drives, the picture
//! puzzle and the Recycle Bin, each a small window on the desktop above its icons.
//!
//! - `crowshell-gadgets.exe`: shows the gadgets there are (`gadgets.ini`); ends when there
//!   are none.
//! - `--gallery`: the window to add gadgets from.
//! - `--add <gadget> [x y]`: adds one (`clock`, `meter`, `calendar`, `note`, `playing`,
//!   `slides`, `drives`, `puzzle`, `bin`).
//! - `--quit`: closes them until the next start.
//! - `--snapshot out.png [gadget|gallery]`: draws to a file, without a display.
//!
//! Nothing here goes to the network: no weather, no feeds.

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bin;
mod calendar;
mod clock;
mod drives;
mod edit;
mod frame;
mod gadget;
mod gallery;
mod host;
mod meter;
mod note;
mod pictures;
mod place;
mod playing;
mod puzzle;
mod slides;
mod store;

use std::process::ExitCode;

use crow_render::{Canvas, Rect};
use crow_win32::{console, dpi};

use crate::gadget::{Gadget, Kind, Kit, Look};
use crate::pictures::Scene;
use crate::store::Opts;

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    // OLE: files are dropped on the Recycle Bin.
    let _com = crow_win32::com::init_ole().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    let result = match arg(0) {
        None => host::run(None),
        Some("--gallery") => gallery::run(),
        Some("--quit") => {
            host::quit();
            Ok(())
        }
        Some("--add") => match arg(1).and_then(Kind::from_key) {
            Some(kind) => {
                let n = |i| arg(i).and_then(|s| s.parse().ok());
                host::run(Some((kind, n(2).zip(n(3)))))
            }
            None => return usage(),
        },
        Some("--snapshot") => match arg(1) {
            Some(out) => snapshot(out, arg(2)),
            None => return usage(),
        },
        Some(_) => return usage(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    let kinds: Vec<&str> = Kind::ALL.iter().map(|k| k.key()).collect();
    eprintln!(
        "usage: crowshell-gadgets [--gallery | --add <gadget> [x y] | --quit | \
         --snapshot out.png [gadget|gallery]]\ngadgets: {}",
        kinds.join(", ")
    );
    ExitCode::from(2)
}

/// A gadget's settings for a snapshot: `CROWSHELL_SNAPSHOT_OPTS="face=roman;seconds=yes"`.
fn snapshot_opts() -> Opts {
    let mut o = Opts::default();
    for pair in std::env::var("CROWSHELL_SNAPSHOT_OPTS")
        .unwrap_or_default()
        .split(';')
    {
        if let Some((k, v)) = pair.split_once('=') {
            o.set(k.trim(), v.trim().replace("\\n", "\n"));
        }
    }
    o
}

/// Draws a gadget, the gallery, or all gadgets on a desktop. `CROWSHELL_SNAPSHOT_OVER=1`: as
/// with the mouse over it, and `CROWSHELL_SNAPSHOT_HOT` on that part of it.
fn snapshot(out: &str, what: Option<&str>) -> crow_win32::Result<()> {
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let px = |v: f32| dpi::to_px(v, d) as u32;
    if what == Some("gallery") {
        let g = gallery::Gallery::new()?;
        let (w, h) = gallery::SIZE;
        return g_snapshot(&g, out, (px(w), px(h)), d);
    }
    let kit = Kit::new()?;
    let hot: Option<u32> = std::env::var("CROWSHELL_SNAPSHOT_HOT")
        .ok()
        .and_then(|v| v.parse().ok());
    let over = std::env::var_os("CROWSHELL_SNAPSHOT_OVER").is_some();
    let look = Look {
        over,
        hot,
        focus: over,
    };
    if let Some(kind) = what.and_then(Kind::from_key) {
        let g = kind.sample(&kit, &snapshot_opts());
        let (w, h) = g.size();
        let edge = 28.0;
        let (w, h) = (w + 2.0 * edge, h + 2.0 * edge);
        kit.r.snapshot(px(w), px(h), d, out, |c| {
            Scene::Hills.draw(c, Rect::new(0.0, 0.0, w, h));
            draw_at(c, &kit, &*g, (edge, edge), look);
        })?;
    } else if what.is_none() {
        let (w, h) = (1120.0, 640.0);
        let all: Vec<Box<dyn Gadget>> = Kind::ALL
            .into_iter()
            .map(|k| k.sample(&kit, &Opts::default()))
            .collect();
        kit.r.snapshot(px(w), px(h), d, out, |c| {
            Scene::Hills.draw(c, Rect::new(0.0, 0.0, w, h));
            let (mut x, mut y, mut widest) = (32.0, 32.0, 0.0f32);
            for g in &all {
                let (gw, gh) = g.size();
                if y + gh > h - 32.0 {
                    (x, y, widest) = (x + widest + 36.0, 32.0, 0.0);
                }
                draw_at(c, &kit, &**g, (x, y), look);
                y += gh + 32.0;
                widest = widest.max(gw);
            }
        })?;
    } else {
        eprintln!("no gadget called {}", what.unwrap_or_default());
        return Ok(());
    }
    println!("gadgets snapshot {out}");
    Ok(())
}

fn g_snapshot(
    g: &gallery::Gallery,
    out: &str,
    (w, h): (u32, u32),
    d: u32,
) -> crow_win32::Result<()> {
    let r = crow_render::Renderer::new()?;
    r.snapshot(w, h, d, out, |c| g.draw(c))?;
    println!("gadgets snapshot {out}");
    Ok(())
}

fn draw_at(c: &mut Canvas<'_>, kit: &Kit, g: &dyn Gadget, (x, y): (f32, f32), look: Look) {
    c.set_origin(x, y);
    g.draw(c, kit, look);
    c.set_origin(0.0, 0.0);
}
