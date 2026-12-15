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
//! - `--add time:neon`: a design of one ([`designs`]).
//! - `--edit`: edits the layout ([`layout`]); `--load`: shows the theme made ready
//!   ([`themes`]).
//! - `--notes`: opens Sticky Notes, which has the notes.
//! - `--front`: brings them in front of the windows, until another one comes to the front;
//!   once more puts them back (Windows 7's Win+G).
//! - `--quit`: closes them until the next start.
//! - `--usb-screen`: draws gadgets on the USB screens that are on in Settings ([`usb`]; the
//!   dock starts it); `--usb-screen --test <serial>`: the test picture on that one, ten
//!   seconds.
//! - `--usb-screen --boot`: what Windows' task runs as the system before anyone signs in
//!   (Settings' "Show before signing in"), from `%ProgramData%\CrowShell\usbscreen.ini`.
//! - `--snapshot-usb-screen out.png [serial] [--test]`: what a USB screen shows, with
//!   made-up numbers (`CROWSHELL_SNAPSHOT_USBSCREEN=demo`: with the usual settings).
//! - `--snapshot-usb-screen-parts <dir> <settings.ini> <serial> [--palette]`: what Settings'
//!   editor draws with (the background, each gadget, every gadget to choose).
//! - `--snapshot out.png [gadget|gallery|sidebar|meters]`: draws to a file, without a
//!   display (`meters`: all of those, in every style); `--snapshot out.png <gadget> menu`
//!   draws its menu.
//!
//! Nothing here goes to the network: no weather, no feeds.

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
extern crate crow_win32;

mod behind;
mod bin;
mod calendar;
mod clock;
mod designs;
mod drives;
mod frame;
mod gadget;
mod gallery;
mod host;
mod ink;
mod launcher;
mod layout;
mod live;
mod meter;
mod mixer;
mod month;
mod moving;
mod note;
mod options;
mod picture;
mod pictures;
mod place;
mod playing;
mod puzzle;
mod scenes;
mod shelf;
mod sidebar;
mod slides;
mod song;
mod sources;
mod spectrum;
mod store;
mod strip;
mod style;
mod themes;
mod time;
mod usb;
mod visual;
mod watch;
mod words;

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
        None => host::run(None, None),
        // The themes' page begins these, when no gadgets are shown yet.
        Some("--load") => host::run(None, Some(true)),
        Some("--load-back") => host::run(None, Some(false)),
        Some("--gallery") => gallery::run(),
        Some("--usb-screen") => match arg(1) {
            Some("--test") => match arg(2) {
                Some(serial) => usb::run(usb::Mode::Test(serial.to_string())),
                None => return usage(),
            },
            Some("--boot") => usb::run(usb::Mode::Boot),
            _ => usb::run(usb::Mode::Mine),
        },
        Some("--snapshot-usb-screen-parts") => match (arg(1), arg(2), arg(3)) {
            (Some(dir), Some(ini), Some(serial)) => {
                usb::parts(dir, ini, serial, arg(4) == Some("--palette"))
            }
            _ => return usage(),
        },
        Some("--snapshot-usb-screen") => match arg(1) {
            Some(out) => {
                let test = args.iter().any(|a| a == "--test");
                let serial = arg(2).filter(|a| *a != "--test");
                usb::snapshot(out, serial, test)
            }
            None => return usage(),
        },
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
        Some("--add") => match arg(1).and_then(designs::by_key) {
            Some(i) => {
                let n = |i| arg(i).and_then(|s| s.parse().ok());
                host::run(Some((i, n(2).zip(n(3)))), None)
            }
            None => return usage(),
        },
        Some("--edit") => {
            host::edit();
            Ok(())
        }
        Some("--snapshot") => match arg(1) {
            Some(out) if arg(3) == Some("menu") => snapshot_menu(out, arg(2)),
            Some(out) if arg(3) == Some("options") => {
                let d = arg(2).and_then(designs::by_key).map(|i| &designs::all()[i]);
                match d {
                    Some(d) => options::snapshot(out, d.kind, snapshot_opts(d.opts())),
                    None => return usage(),
                }
            }
            Some(out) if arg(2) == Some("designs") => snapshot_designs(out, arg(3)),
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
    let kinds: Vec<String> = designs::all().iter().map(designs::Design::key).collect();
    eprintln!(
        "usage: crowshell-gadgets [--gallery | --add <gadget> [x y] | --front | --edit | --quit | \
         --snapshot out.png [gadget|gallery|designs]]\ngadgets: {}",
        kinds.join(", ")
    );
    ExitCode::from(2)
}

/// A gadget's settings for a snapshot: `CROWSHELL_SNAPSHOT_OPTS="face=roman;seconds=yes"`.
fn snapshot_opts(mut o: Opts) -> Opts {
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
    if let Some("gallery" | "themes") = what {
        let mut g = gallery::Gallery::new()?;
        let tab = std::env::var("CROWSHELL_SNAPSHOT_TAB").ok();
        g.show_tab(if what == Some("themes") {
            "Themes"
        } else {
            tab.as_deref().unwrap_or("All")
        });
        let (w, h) = gallery::SIZE;
        return g_snapshot(&g, out, (px(w), px(h)), d);
    }
    let kit = Kit::new()?;
    if let Some(name) = what.and_then(|w| w.strip_prefix("theme:")) {
        return snapshot_theme(&kit, out, name, d);
    }
    if what == Some("bar") {
        let (w, h) = (layout::BAR.0 + 60.0, layout::BAR.1 + 60.0);
        kit.r.snapshot(px(w), px(h), d, out, |c| {
            backdrop(c, Rect::new(0.0, 0.0, w, h));
            c.set_origin(30.0, 30.0);
            layout::draw_bar(c, &kit, Some(layout::Id::Add), true, false);
            c.set_origin(0.0, 0.0);
        })?;
        return Ok(());
    }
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
            backdrop(c, Rect::new(0.0, 0.0, w, h));
            all.draw_at(c, &kit, (edge, edge));
        })?;
    } else if what == Some("meters") {
        snapshot_meters(&kit, out, d)?;
    } else if let Some(d1) = what.and_then(designs::by_key).map(|i| &designs::all()[i]) {
        let g = on_backdrop(d1.kind.sample(&kit, &snapshot_opts(d1.opts())));
        let (w, h) = g.size();
        let edge = 28.0;
        let (w, h) = (w + 2.0 * edge, h + 2.0 * edge);
        kit.r.snapshot(px(w), px(h), d, out, |c| {
            backdrop(c, Rect::new(0.0, 0.0, w, h));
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

/// Draws a theme as it is on a display: `CROWSHELL_SNAPSHOT_SIZE=2560x1440`, its scale being
/// the snapshot's.
fn snapshot_theme(kit: &Kit, out: &str, name: &str, d: u32) -> crow_win32::Result<()> {
    let Some(t) = themes::ALL
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(name))
    else {
        eprintln!("no theme called {name}");
        return Ok(());
    };
    let size = std::env::var("CROWSHELL_SNAPSHOT_SIZE").unwrap_or_default();
    let size = size
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .unwrap_or((1920, 1080));
    let mut s = themes::usual_screen();
    s.whole.right = size.0;
    s.whole.bottom = size.1;
    s.work = s.whole;
    s.work.bottom -= 48 * d as i32 / 96;
    let items = t.items(&s, d);
    // CROWSHELL_SNAPSHOT_WALLPAPER=file: over that picture instead of the theme's own.
    let wall = std::env::var("CROWSHELL_SNAPSHOT_WALLPAPER")
        .ok()
        .and_then(|f| std::fs::read(f).ok())
        .and_then(|b| kit.r.decode_bytes(&b, size.0.max(size.1) as u32).ok())
        .and_then(|p| kit.r.image_from_pixels(&p, 96.0).ok());
    kit.r.snapshot(size.0 as u32, size.1 as u32, 96, out, |c| {
        let r = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
        match &wall {
            Some(w) => c.image(w, r, 1.0),
            None => t.scene.draw(c, r),
        }
        themes::draw(c, kit, &items, &s, d, r);
    })?;
    println!("gadgets snapshot {out}");
    Ok(())
}

/// The gadget as it is over a white wallpaper, if that is what it is drawn over.
fn on_backdrop(mut g: Box<dyn Gadget>) -> Box<dyn Gadget> {
    let white = std::env::var("CROWSHELL_SNAPSHOT_BACK").is_ok_and(|b| b == "white");
    if let Some(i) = g.ink() {
        i.dark = i.plain && white;
    }
    g
}

/// What gadgets are drawn over: a drawn picture, or `CROWSHELL_SNAPSHOT_BACK`.
fn backdrop(c: &mut Canvas<'_>, r: Rect) {
    match std::env::var("CROWSHELL_SNAPSHOT_BACK").as_deref() {
        Ok("white") => c.fill_rect(r, crow_render::Color::rgba(246, 247, 249, 1.0)),
        Ok("black") => c.fill_rect(r, crow_render::Color::rgba(14, 15, 18, 1.0)),
        Ok("dusk") => Scene::Dusk.draw(c, r),
        Ok("night") => Scene::Night.draw(c, r),
        _ => Scene::Hills.draw(c, r),
    }
}

/// Draws many designs on one picture: those of a gadget, or of all of them.
fn snapshot_designs(out: &str, what: Option<&str>) -> crow_win32::Result<()> {
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(96);
    let kit = Kit::new()?;
    let list = designs::all().iter();
    let all: Vec<Box<dyn Gadget>> = list
        .filter(|x| what.is_none_or(|w| x.kind.key() == w))
        .map(|x| x.kind.sample(&kit, &snapshot_opts(x.opts())))
        .map(on_backdrop)
        .collect();
    // Side by side, in rows.
    const W: f32 = 1500.0;
    let (mut x, mut y, mut high) = (40.0, 40.0, 0.0f32);
    let mut places = Vec::new();
    for g in &all {
        let (w, h) = g.size();
        if x + w > W - 40.0 && x > 40.0 {
            (x, y, high) = (40.0, y + high + 60.0, 0.0);
        }
        places.push((x, y));
        x += w + 60.0;
        high = high.max(h);
    }
    let h = y + high + 50.0;
    let px = |v: f32| dpi::to_px(v, d) as u32;
    kit.r.snapshot(px(W), px(h), d, out, |c| {
        backdrop(c, Rect::new(0.0, 0.0, W, h));
        for (g, at) in all.iter().zip(&places) {
            draw_at(c, &kit, &**g, *at, Look::default());
        }
    })?;
    println!("gadgets snapshot {out}");
    Ok(())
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
        let mut opts = snapshot_opts(Opts::default());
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
        backdrop(c, Rect::new(0.0, 0.0, w, h));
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
    let opts = snapshot_opts(Opts::default());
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
