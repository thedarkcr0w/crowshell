//! CrowShell Gadgets: the desktop gadgets of Windows 7, done again. A clock, the CPU meter's
//! dials, a calendar, sticky notes, what is playing, a slide show, the drives, the picture
//! puzzle and the Recycle Bin, each a small window on the desktop above its icons.
//!
//! - `crowshell-gadgets.exe`: shows the gadgets there are (`gadgets.ini`); ends when there
//!   are none.
//! - `--gallery`: the window to add gadgets from.
//! - `--add <gadget> [x y]`: adds one (`clock`, `meter`, `calendar`, `note`, `playing`,
//!   `slides`, `drives`, `puzzle`, `bin`, `cpu`, `gpu`, `memory`, `disk`, `network`,
//!   `system`, `sensors`, `programs`, `batteries`, `pc`, `mixer`), or with `sidebar`, the meters of
//!   the PC one below the other.
//! - `--notes`: opens Sticky Notes, which has the notes.
//! - `--front`: brings them in front of the windows, until another one comes to the front;
//!   once more puts them back (Windows 7's Win+G).
//! - `--quit`: closes them until the next start.
//! - `--snapshot out.png [gadget|gallery|sidebar|meters]`: draws to a file, without a
//!   display (`meters`: all of those, in every style); `--snapshot out.png <gadget> menu`
//!   draws its menu.
//!
//! Nothing here goes to the network: no weather, no feeds.

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bin;
mod calendar;
mod clock;
mod drives;
mod frame;
mod gadget;
mod gallery;
mod host;
mod ink;
mod live;
mod meter;
mod mixer;
mod note;
mod pictures;
mod place;
mod playing;
mod puzzle;
mod sidebar;
mod slides;
mod sources;
mod store;
mod watch;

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
        Some("--front") => {
            host::front();
            Ok(())
        }
        Some("--notes") => {
            note::open();
            Ok(())
        }
        Some("--quit") => {
            host::quit();
            Ok(())
        }
        Some(sources::BATTERIES) => {
            sources::print_batteries();
            Ok(())
        }
        Some(sources::CARD_POWER) => {
            sources::print_card_power();
            Ok(())
        }
        Some("--add") if arg(1) == Some(sidebar::KEY) => sidebar::add(),
        Some("--add") => match arg(1).and_then(Kind::from_key) {
            Some(kind) => {
                let n = |i| arg(i).and_then(|s| s.parse().ok());
                host::run(Some((kind, n(2).zip(n(3)))))
            }
            None => return usage(),
        },
        Some("--snapshot") => match arg(1) {
            Some(out) if arg(3) == Some("menu") => snapshot_menu(out, arg(2)),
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
        "usage: crowshell-gadgets [--gallery | --add <gadget> [x y] | --front | --quit | \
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
        let mut g = gallery::Gallery::new()?;
        // `CROWSHELL_SNAPSHOT_GROUP="This PC"`, `CROWSHELL_SNAPSHOT_SCROLL=200`.
        let env = |name| std::env::var(name).unwrap_or_default();
        let scroll = env("CROWSHELL_SNAPSHOT_SCROLL").parse().unwrap_or(0.0);
        g.show(&env("CROWSHELL_SNAPSHOT_GROUP"), scroll);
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
        part: false,
    };
    if what == Some(sidebar::KEY) {
        let all = sidebar::Sample::new(&kit);
        let (w, h) = all.size();
        let edge = 28.0;
        let (w, h) = (w + 2.0 * edge, h + 2.0 * edge);
        kit.r.snapshot(px(w), px(h), d, out, |c| {
            scene(c, Rect::new(0.0, 0.0, w, h));
            all.draw_at(c, &kit, (edge, edge));
        })?;
    } else if what == Some("meters") {
        snapshot_meters(&kit, out, d)?;
    } else if let Some(kind) = what.and_then(Kind::from_key) {
        let g = kind.sample(&kit, &snapshot_opts());
        let (w, h) = g.size();
        let edge = 28.0;
        let (w, h) = (w + 2.0 * edge, h + 2.0 * edge);
        kit.r.snapshot(px(w), px(h), d, out, |c| {
            scene(c, Rect::new(0.0, 0.0, w, h));
            draw_at(c, &kit, &*g, (edge, edge), look);
            if over && !g.own_buttons() {
                c.set_origin(edge, edge);
                frame::Strip::new(&*g, false, 1.0).draw(c, &kit, Some(frame::Button::Settings));
                c.set_origin(0.0, 0.0);
            }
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

/// What is behind the gadgets: `CROWSHELL_SNAPSHOT_SCENE=dusk`, `night` or `paper`.
fn scene(c: &mut Canvas<'_>, r: Rect) {
    match std::env::var("CROWSHELL_SNAPSHOT_SCENE").as_deref() {
        Ok("dusk") => Scene::Dusk.draw(c, r),
        Ok("night") => Scene::Night.draw(c, r),
        Ok("paper") => {
            let grey = |v| crow_render::Color::rgba(v, v, v, 1.0);
            c.fill_round_rect_vgradient(r, 0.0, grey(250), grey(226));
        }
        _ => Scene::Hills.draw(c, r),
    }
}

/// Draws every meter in every style.
fn snapshot_meters(kit: &Kit, out: &str, d: u32) -> crow_win32::Result<()> {
    let px = |v: f32| dpi::to_px(v, d) as u32;
    let kinds = [
        Kind::Cpu,
        Kind::Gpu,
        Kind::Memory,
        Kind::Disk,
        Kind::Network,
        Kind::System,
        Kind::Sensors,
        Kind::Programs,
        Kind::Batteries,
        Kind::Pc,
    ];
    let styles = [
        "graph", "rings", "dials", "bars", "blocks", "numbers", "minimal",
    ];
    let mut rows: Vec<Vec<Box<dyn Gadget>>> = Vec::new();
    for k in kinds {
        let mut opts = snapshot_opts();
        let own = styles.map(|s| {
            opts.set("style", s);
            k.sample(kit, &opts)
        });
        rows.push(own.into());
    }
    let (gap, edge) = (20.0, 28.0);
    let tall = |r: &[Box<dyn Gadget>]| r.iter().map(|g| g.size().1).fold(0.0, f32::max);
    let h = rows.iter().map(|r| tall(r) + gap).sum::<f32>() + 2.0 * edge - gap;
    let w = 2.0 * edge + 7.0 * (watch::W + gap) - gap;
    kit.r.snapshot(px(w), px(h), d, out, |c| {
        scene(c, Rect::new(0.0, 0.0, w, h));
        let mut y = edge;
        for r in &rows {
            for (i, g) in r.iter().enumerate() {
                let x = edge + i as f32 * (watch::W + gap);
                draw_at(c, kit, &**g, (x, y), Look::default());
            }
            y += tall(r) + gap;
        }
    })?;
    Ok(())
}

/// Draws a gadget's own menu, with its first submenu open.
fn snapshot_menu(out: &str, what: Option<&str>) -> crow_win32::Result<()> {
    let kit = Kit::new()?;
    let opts = snapshot_opts();
    let Some(kind) = what.and_then(Kind::from_key) else {
        eprintln!("no such gadget");
        return Ok(());
    };
    let entries = kind.make(&kit, &opts).settings(&opts);
    let open = std::env::var("CROWSHELL_SNAPSHOT_HOT")
        .ok()
        .and_then(|v| v.parse().ok())
        .or(Some(0))
        .filter(|i| matches!(entries.get(*i), Some(crow_ui::menu::Entry::Sub { .. })));
    crow_ui::menu::snapshot_of(out, entries, open)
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
