//! Pictures of made-up notes, to see how they look without a display. `CROWSHELL_SNAPSHOT_DPI`
//! sets the scale.

use crow_render::{Canvas, Color, Rect, Renderer};
use crow_win32::dpi;

use crate::edit::{self, Edit, List, Side};
use crate::host;
use crate::list;
use crate::paper::{self, Pixels, black};
use crate::sheet::{Bar, Look, Part, Sheet};
use crate::store::{Note, Store, now};
use crate::text::Kit;
use crate::when;
use crate::window;

const SIZE: (f32, f32) = (1080.0, 720.0);

fn note(color: &str, (w, h): (f32, f32), e: &Edit) -> Note {
    Note {
        color: paper::find(color).unwrap_or(0),
        size: (w, h),
        text: e.text(),
        looks: e.looks_text(),
        lines: e.lines_text(),
        ..Note::new()
    }
}

fn select(e: &mut Edit, what: &str) {
    let text = e.text();
    let Some(i) = text.find(what) else { return };
    let from = text[..i].encode_utf16().count();
    e.go(from, false);
    e.go(from + what.encode_utf16().count(), true);
}

/// The notes, each with its look and where it goes.
fn made_up(kit: &Kit) -> Vec<(Sheet, Look, (f32, f32))> {
    let active = Look {
        over: true,
        focus: true,
        caret: true,
        ..Default::default()
    };
    let plain = Look::default();

    let mut e = Edit::new(
        "Shopping\nmilk\neggs, a dozen\nbread\ncoffee beans\n\nCall Anna about Saturday!",
    );
    select(&mut e, "Shopping");
    e.toggle(edit::BOLD);
    e.grow(2);
    select(&mut e, "milk\neggs, a dozen\nbread\ncoffee beans");
    e.set_list(List::Check(false));
    e.go(10, false);
    e.tick(1);
    e.tick(3);
    select(&mut e, "Saturday");
    e.toggle(edit::UNDERLINE);
    e.go(usize::MAX, false);
    let mut s = note("yellow", (250.0, 276.0), &e);
    s.remind = Some(when::at(0, 23, 45));
    let mut yellow = Sheet::new(kit, s);
    yellow.edit.go(usize::MAX, false);

    let mut e = Edit::new(
        "Trip to Vienna\npassports\ntickets: https://oebb.at\npower adapter\n\nTrain leaves 9:42, platform 7",
    );
    select(&mut e, "Trip to Vienna");
    e.set_side(Side::Center);
    e.toggle(edit::BOLD);
    select(&mut e, "passports\ntickets: https://oebb.at\npower adapter");
    e.set_list(List::Number);
    select(&mut e, "9:42");
    e.toggle(edit::BOLD);
    let mut blue = Sheet::new(kit, note("blue", (264.0, 238.0), &e));
    select(&mut blue.edit, "Train leaves");

    let mut e =
        Edit::new("Ideas\na reading nook by the window\npaint the shelf\nold lamp: sell it");
    select(&mut e, "Ideas");
    e.toggle(edit::ITALIC);
    e.grow(3);
    select(
        &mut e,
        "a reading nook by the window\npaint the shelf\nold lamp: sell it",
    );
    e.set_list(List::Bullet);
    select(&mut e, "old lamp: sell it");
    e.toggle(edit::STRIKE);
    let green = Sheet::new(kit, note("green", (232.0, 216.0), &e));

    let e = Edit::new("Happy birthday, Mia! \u{1F382}\u{1F389}\n\nCake at four.\nDon't tell her.");
    let mut pink = Sheet::new(kit, note("pink", (216.0, 190.0), &e));
    pink.set_bar(kit, Bar::Delete);

    let e = Edit::new(
        "\"The best way to predict the future is to invent it.\"\n\nKay\n\nand a good many more lines than fit on it, \
         so that there is something to scroll to, here and there and everywhere",
    );
    let mut e2 = e;
    select(&mut e2, "Kay");
    e2.set_side(Side::Right);
    e2.toggle(edit::ITALIC);
    let mut n = note("purple", (222.0, 180.0), &e2);
    n.font = Some("Ink Free".into());
    n.text_size = 16.0;
    let purple = Sheet::new(kit, n);

    let mut e = Edit::new("Wi-Fi\nnetwork: crow-guest\npassword: ask me");
    select(&mut e, "Wi-Fi");
    e.toggle(edit::CAPS);
    e.toggle(edit::BOLD);
    let mut n = note("white", (212.0, 130.0), &e);
    n.font = Some("Segoe UI".into());
    let white = Sheet::new(kit, n);

    let mut e = Edit::new("Tonight\nbackup the NAS\nwater the plants");
    select(&mut e, "Tonight");
    e.toggle(edit::BOLD);
    select(&mut e, "backup the NAS\nwater the plants");
    e.set_list(List::Check(false));
    e.tick(2);
    let charcoal = Sheet::new(kit, note("charcoal", (212.0, 160.0), &e));

    let mut gone = Sheet::new(kit, note("yellow", (200.0, 120.0), &Edit::new("x")));
    gone.set_bar(kit, Bar::Gone);

    let mut e = Edit::new("Dentist\nbring the form");
    select(&mut e, "Dentist");
    e.toggle(edit::BOLD);
    let mut time = Sheet::new(kit, note("blue", (212.0, 176.0), &e));
    time.set_bar(kit, Bar::Time("18:00".into(), false));

    let over = |hot| Look {
        over: true,
        hot,
        ..Default::default()
    };
    vec![
        (yellow, active, (48.0, 44.0)),
        (
            blue,
            Look {
                focus: true,
                ..plain
            },
            (336.0, 56.0),
        ),
        (green, over(Some(Part::Another)), (640.0, 44.0)),
        (pink, over(Some(Part::Yes)), (60.0, 366.0)),
        (purple, over(None), (314.0, 338.0)),
        (white, plain, (576.0, 300.0)),
        (charcoal, over(Some(Part::Away)), (828.0, 300.0)),
        (time, active, (576.0, 478.0)),
        (gone, plain, (830.0, 500.0)),
    ]
}

/// A wallpaper, as it was.
fn wallpaper(c: &mut Canvas<'_>, r: Rect) {
    let rgb = |r, g, b| Color::rgba(r, g, b, 1.0);
    c.fill_round_rects_linear(
        &[r],
        0.0,
        (r.x, r.y),
        (r.x, r.bottom()),
        rgb(18, 88, 168),
        rgb(84, 178, 226),
    );
    for (x, y, d, a) in [
        (0.72, 0.18, 0.46, 0.05),
        (0.72, 0.18, 0.34, 0.06),
        (0.72, 0.18, 0.22, 0.07),
        (0.18, 0.95, 0.40, 0.04),
        (0.18, 0.95, 0.26, 0.05),
    ] {
        let (x, y) = (r.x + x * r.w, r.y + y * r.h);
        c.fill_ellipse(x, y, d * r.w, d * r.w, Color::rgba(255, 255, 255, a));
    }
    c.fill_rect(Rect::new(r.x, r.bottom() - 2.0, r.w, 2.0), black(0.05));
}

fn scale() -> u32 {
    std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi)
}

pub fn run(out: &str, what: Option<&str>) -> crow_win32::Result<()> {
    let kit = Kit::new()?;
    match what {
        Some("list") => {
            let mut s = Store::empty();
            for (sheet, ..) in made_up(&kit) {
                let mut n = sheet.note;
                n.changed = now() - 60 * 60 * 5 * s.all().count() as u64;
                s.add(n);
            }
            let ids: Vec<u32> = s.all().map(|n| n.id).collect();
            for id in &ids[6..] {
                s.bury(*id);
            }
            list::snapshot(out, &s)
        }
        Some("menu") => {
            let (sheet, ..) = made_up(&kit).swap_remove(1);
            let gone = sheet.note.clone();
            let v = window::menu(&sheet, kit.fonts(), kit.font(), &[&gone]);
            crow_ui::menu::snapshot_of(out, v, Some(16))
        }
        Some("preview") => {
            let d = scale();
            let px = |v: f32| dpi::to_px(v, d) as u32;
            let mut sheets: Vec<Sheet> = made_up(&kit).into_iter().map(|n| n.0).collect();
            sheets.truncate(3);
            let (w, h) = host::PICTURE;
            kit.r.snapshot(px(w), px(h), d, out, |c| {
                wallpaper(c, Rect::new(0.0, 0.0, w, h));
                host::picture(c, &kit, &sheets, Pixels(d as f32 / 96.0));
            })
        }
        _ => {
            let d = scale();
            let px = |v: f32| dpi::to_px(v, d) as u32;
            let r: &Renderer = &kit.r;
            let notes = made_up(&kit);
            let pixels = Pixels(d as f32 / 96.0);
            r.snapshot(px(SIZE.0), px(SIZE.1), d, out, |c| {
                wallpaper(c, Rect::new(0.0, 0.0, SIZE.0, SIZE.1));
                for (s, look, at) in &notes {
                    c.set_origin(pixels.at(at.0), pixels.at(at.1));
                    s.draw(c, &kit, *look, pixels);
                }
                c.set_origin(0.0, 0.0);
            })?;
            println!("notes snapshot {out}");
            Ok(())
        }
    }
}
