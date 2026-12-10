//! Themes: whole desktops of gadgets. Each of ours is placed for the display it goes on,
//! whatever its resolution and scale; the user's own are arrangements they kept. What was on
//! the desktop before is kept, too, and can be put back. Notes are never touched: they are
//! Sticky Notes' ([`crate::note`]), and those that still wait here to go there stay.

use std::path::PathBuf;

use crow_render::{Canvas, Pixels, Rect};
use crow_win32::{PxRect, monitor};

use crate::gadget::{Gadget, Kind, Kit, Look};
use crate::place::{Edge, Place, Screen};
use crate::scenes::Scene;
use crate::store::{Item, Opts, Store};

/// A gadget of a theme. Distances are for a display of 1920 x 1080 at 100 %.
struct Put {
    kind: Kind,
    opts: &'static [(&'static str, &'static str)],
    /// Percent.
    size: f32,
    h: (Edge, f32),
    v: (Edge, f32),
}

pub struct Theme {
    pub name: &'static str,
    pub about: &'static str,
    pub scene: Scene,
    put: &'static [Put],
}

const fn put(
    kind: Kind,
    opts: &'static [(&'static str, &'static str)],
    size: f32,
    h: (Edge, f32),
    v: (Edge, f32),
) -> Put {
    Put {
        kind,
        opts,
        size,
        h,
        v,
    }
}

use Edge::{Far, Middle, Near};

pub static ALL: &[Theme] = &[
    Theme {
        name: "Minimal",
        about: "The time, the day, and little else.",
        scene: Scene::Mist,
        put: &[
            put(
                Kind::Time,
                &[("design", "thin")],
                150.0,
                (Middle, 0.0),
                (Middle, -170.0),
            ),
            put(
                Kind::Song,
                &[("design", "wide")],
                100.0,
                (Near, 48.0),
                (Far, 44.0),
            ),
            put(
                Kind::Strip,
                &[("mark", "white")],
                100.0,
                (Far, 48.0),
                (Far, 60.0),
            ),
        ],
    },
    Theme {
        name: "Neon",
        about: "Glowing tubes over a city that never was.",
        scene: Scene::Night,
        put: &[
            put(
                Kind::Time,
                &[("design", "neon")],
                150.0,
                (Near, 110.0),
                (Near, 100.0),
            ),
            put(
                Kind::Month,
                &[
                    ("design", "dots"),
                    ("color", "#9be8ff"),
                    ("mark", "#ff4fa3"),
                    ("shade", "glow"),
                ],
                135.0,
                (Far, 120.0),
                (Near, 110.0),
            ),
            put(
                Kind::Song,
                &[("design", "vinyl"), ("color", "#ffffff"), ("shade", "soft")],
                115.0,
                (Near, 110.0),
                (Far, 90.0),
            ),
            put(
                Kind::Visual,
                &[
                    ("design", "bars"),
                    ("color", "#3fd8ff"),
                    ("fade", "#ff4fa3"),
                    ("w", "620"),
                    ("h", "190"),
                    ("count", "56"),
                ],
                115.0,
                (Far, 120.0),
                (Far, 100.0),
            ),
        ],
    },
    Theme {
        name: "Paper",
        about: "Ink, in a typeface with serifs.",
        scene: Scene::Paper,
        put: &[
            put(
                Kind::Time,
                &[
                    ("design", "words"),
                    ("font", "Georgia"),
                    ("color", "#33312e"),
                    ("shade", "none"),
                ],
                140.0,
                (Near, 120.0),
                (Near, 120.0),
            ),
            put(
                Kind::Words,
                &[
                    ("design", "quote"),
                    ("color", "#33312e"),
                    ("mark", "#b4573d"),
                    ("shade", "none"),
                    ("w", "470"),
                ],
                100.0,
                (Near, 124.0),
                (Middle, 130.0),
            ),
            put(
                Kind::Month,
                &[
                    ("design", "grid"),
                    ("font", "Georgia"),
                    ("color", "#33312e"),
                    ("mark", "#c2593d"),
                    ("shade", "none"),
                    ("back", "light"),
                ],
                105.0,
                (Far, 110.0),
                (Near, 100.0),
            ),
            put(
                Kind::Song,
                &[
                    ("design", "card"),
                    ("font", "Georgia"),
                    ("color", "#33312e"),
                    ("back", "light"),
                    ("shade", "none"),
                ],
                100.0,
                (Far, 110.0),
                (Far, 80.0),
            ),
        ],
    },
    Theme {
        name: "Aurora",
        about: "The week above, the day behind, and waves of sound.",
        scene: Scene::Aurora,
        put: &[
            put(
                Kind::Month,
                &[("design", "week"), ("mark", "#1fa58a")],
                100.0,
                (Middle, 0.0),
                (Near, 56.0),
            ),
            put(
                Kind::Time,
                &[
                    ("design", "ghost"),
                    ("color", "#ffffff"),
                    ("fade", "#9ff5d6"),
                ],
                150.0,
                (Middle, 0.0),
                (Middle, -80.0),
            ),
            put(
                Kind::Visual,
                &[
                    ("design", "wave"),
                    ("color", "#7dffc8"),
                    ("fade", "#8a7bff"),
                    ("w", "980"),
                    ("h", "170"),
                ],
                120.0,
                (Middle, 0.0),
                (Middle, 190.0),
            ),
            put(
                Kind::Song,
                &[("design", "wide")],
                100.0,
                (Middle, 0.0),
                (Far, 60.0),
            ),
        ],
    },
    Theme {
        name: "Retro 7",
        about: "A column of gadgets on the right, as in 2009.",
        scene: Scene::Hills,
        put: &[
            put(
                Kind::Clock,
                &[("seconds", "yes")],
                130.0,
                (Far, 32.0),
                (Near, 32.0),
            ),
            put(Kind::Calendar, &[], 120.0, (Far, 32.0), (Near, 228.0)),
            put(Kind::Meter, &[], 120.0, (Far, 32.0), (Near, 434.0)),
            put(Kind::Slides, &[], 100.0, (Far, 32.0), (Near, 660.0)),
        ],
    },
    Theme {
        name: "Terminal",
        about: "Green on black, one width for every letter.",
        scene: Scene::Terminal,
        put: &[
            put(
                Kind::Time,
                &[
                    ("design", "thin"),
                    ("font", "Cascadia Mono"),
                    ("weight", "light"),
                    ("color", "#5be49b"),
                    ("align", "left"),
                    ("seconds", "yes"),
                    ("hours", "24"),
                    ("shade", "glow"),
                ],
                100.0,
                (Near, 96.0),
                (Near, 90.0),
            ),
            put(
                Kind::Time,
                &[
                    ("design", "progress"),
                    ("font", "Cascadia Mono"),
                    ("color", "#5be49b"),
                    ("mark", "#e6fff1"),
                    ("shade", "none"),
                ],
                130.0,
                (Near, 96.0),
                (Middle, 90.0),
            ),
            put(
                Kind::Month,
                &[
                    ("design", "grid"),
                    ("font", "Cascadia Mono"),
                    ("color", "#5be49b"),
                    ("mark", "#1f8f5a"),
                    ("shade", "none"),
                    ("weeks", "yes"),
                ],
                110.0,
                (Far, 96.0),
                (Near, 90.0),
            ),
            put(
                Kind::Visual,
                &[
                    ("design", "dots"),
                    ("color", "#e6fff1"),
                    ("fade", "#2fae6f"),
                    ("w", "560"),
                    ("h", "180"),
                    ("count", "40"),
                ],
                110.0,
                (Far, 96.0),
                (Far, 130.0),
            ),
            put(
                Kind::Strip,
                &[
                    ("font", "Cascadia Mono"),
                    ("color", "#5be49b"),
                    ("mark", "#2fae6f"),
                    ("shade", "none"),
                ],
                100.0,
                (Near, 96.0),
                (Far, 60.0),
            ),
        ],
    },
    Theme {
        name: "Mono",
        about: "Black, white, and wide letters.",
        scene: Scene::Mono,
        put: &[
            put(
                Kind::Time,
                &[("design", "horizon"), ("mark", "white")],
                135.0,
                (Middle, 0.0),
                (Middle, -60.0),
            ),
            put(
                Kind::Time,
                &[("design", "ruler"), ("mark", "white")],
                125.0,
                (Middle, 0.0),
                (Near, 60.0),
            ),
            put(
                Kind::Visual,
                &[
                    ("design", "mirror"),
                    ("w", "760"),
                    ("h", "120"),
                    ("count", "84"),
                ],
                110.0,
                (Middle, 0.0),
                (Far, 110.0),
            ),
        ],
    },
    Theme {
        name: "Studio",
        about: "Everything at hand, on glass.",
        scene: Scene::Studio,
        put: &[
            put(
                Kind::Month,
                &[("design", "panel"), ("back", "glass"), ("mark", "#ff9f43")],
                110.0,
                (Far, 72.0),
                (Near, 64.0),
            ),
            put(
                Kind::Words,
                &[("design", "greeting")],
                110.0,
                (Near, 84.0),
                (Near, 84.0),
            ),
            put(
                Kind::Time,
                &[
                    ("design", "progress"),
                    ("look", "rings"),
                    ("mark", "#ff9f43"),
                    ("back", "glass"),
                ],
                110.0,
                (Near, 80.0),
                (Middle, 10.0),
            ),
            put(
                Kind::Visual,
                &[
                    ("design", "stage"),
                    ("color", "white"),
                    ("fade", "#ff9f43"),
                    ("colors", "cover"),
                ],
                120.0,
                (Near, 84.0),
                (Far, 72.0),
            ),
            put(Kind::Launcher, &[], 110.0, (Far, 72.0), (Far, 64.0)),
            put(
                Kind::Strip,
                &[("mark", "#ff9f43"), ("back", "glass")],
                100.0,
                (Far, 72.0),
                (Near, 392.0),
            ),
        ],
    },
];

impl Theme {
    /// Its gadgets, each with its place, for a display at `dpi`.
    pub fn items(&self, s: &Screen, dpi: u32) -> Vec<Item> {
        let k = dpi as f32 / 96.0;
        let (w, h) = (s.work.width() as f32 / k, s.work.height() as f32 / k);
        // Large displays get large gadgets, in between.
        let fit = (w / 1920.0).min(h / 1040.0).clamp(0.45, 3.0);
        self.put
            .iter()
            .map(|p| {
                let mut i = Item::new(p.kind);
                i.size = ((p.size * fit).round() as u32).clamp(50, 400);
                for (key, v) in p.opts {
                    i.opts.set(key, *v);
                }
                let px = |d: f32| (d * fit * k).round() as i32;
                i.place = Some(Place::at(s, (p.h.0, px(p.h.1)), (p.v.0, px(p.v.1))));
                i
            })
            .collect()
    }
}

/// The dots per inch of a display.
pub fn dpi_of(s: &Screen) -> u32 {
    let r = s.whole;
    monitor::dpi_at((r.left + r.right) / 2, (r.top + r.bottom) / 2)
}

/// Draws gadgets as they are on a display, into `r`.
pub fn draw(c: &mut Canvas<'_>, kit: &Kit, items: &[Item], s: &Screen, dpi: u32, r: Rect) {
    let t = r.w / s.whole.width().max(1) as f32;
    for i in items {
        let opts = demo_opts(i);
        let g: Box<dyn Gadget> = i.kind.sample(kit, &opts);
        let k = i.size as f32 / 100.0 * dpi as f32 / 96.0;
        let (w, h) = g.size();
        let size = ((w * k) as i32, (h * k) as i32);
        let at = i.place.as_ref().filter(|p| p.is_on(s));
        let Some(at) = at.and_then(|p| p.resolve(size, std::slice::from_ref(s))) else {
            continue;
        };
        c.set_origin(
            r.x + (at.0 - s.whole.left) as f32 * t,
            r.y + (at.1 - s.whole.top) as f32 * t,
        );
        c.scaled((0.0, 0.0), (k * t, k * t), |c| {
            g.draw(c, kit, Look::default());
        });
    }
    c.set_origin(0.0, 0.0);
}

/// What a gadget of an arrangement is pictured with: nothing of the user's files.
fn demo_opts(i: &Item) -> Opts {
    let mut o = i.opts.clone();
    if i.kind == Kind::Note {
        o.set("text", "");
    }
    o
}

/// A display to picture themes on, when the real one does not matter.
pub fn usual_screen() -> Screen {
    Screen {
        name: "any".into(),
        whole: PxRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        },
        work: PxRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        },
    }
}

/// The picture of a theme, `w` pixels wide. Takes a moment.
pub fn picture(kit: &Kit, t: &Theme, w: u32) -> Option<Pixels> {
    let s = usual_screen();
    let items = t.items(&s, 96);
    picture_of(kit, Some(t.scene), &items, &s, 96, w)
}

/// The picture of an arrangement.
pub fn picture_of(
    kit: &Kit,
    scene: Option<Scene>,
    items: &[Item],
    s: &Screen,
    dpi: u32,
    w: u32,
) -> Option<Pixels> {
    let h = (w as f32 * s.whole.height() as f32 / s.whole.width().max(1) as f32) as u32;
    kit.r
        .pixels(w, h.max(1), 96, |c| {
            let r = Rect::new(0.0, 0.0, w as f32, h as f32);
            scene.unwrap_or(Scene::Studio).draw(c, r);
            draw(c, kit, items, s, dpi, r);
        })
        .ok()
}

/// Where arrangements are kept.
pub fn dir() -> Option<PathBuf> {
    let p = Store::path()?;
    match std::env::var_os("CROWSHELL_GADGETS_FILE") {
        Some(_) => Some(p.with_extension("kept")),
        None => Some(p.with_file_name("gadgets")),
    }
}

/// The arrangement that comes next, for the process that hosts the gadgets.
pub fn next_path() -> Option<PathBuf> {
    Some(dir()?.join("next.ini"))
}

fn before(n: u32) -> Option<PathBuf> {
    Some(dir()?.join(format!("before-{n}.ini")))
}

/// What was there before, how many times over.
pub fn kept() -> u32 {
    (1..=MOST)
        .rev()
        .find(|n| before(*n).is_some_and(|p| p.is_file()))
        .unwrap_or(0)
}

/// So many arrangements are kept to go back to.
const MOST: u32 = 12;

/// The gadgets of an arrangement without the notes, as a file.
pub fn text_of(items: impl Iterator<Item = Item>) -> String {
    let mut s = Store::default();
    for i in items.filter(|i| i.kind != Kind::Note) {
        s.add(i);
    }
    s.to_text()
}

/// Has the desktop's gadgets be those of `text`. Says what went wrong.
pub fn apply(text: &str, keep_before: bool) -> Result<(), String> {
    let path = next_path().ok_or("no folder for settings")?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    crow_win32::saving::whole_with(&path, text.as_bytes()).map_err(|e| e.to_string())?;
    crate::host::load(keep_before);
    Ok(())
}

/// Puts back what was there before the last theme.
pub fn put_back() -> Result<(), String> {
    let n = kept();
    let path = before(n).filter(|_| n > 0).ok_or("nothing was kept")?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    apply(&text, false)?;
    // One copy stays, in case.
    let _ = std::fs::rename(&path, path.with_file_name("put-back.ini"));
    Ok(())
}

/// Takes the arrangement that comes next into a store: its notes stay, what else there was
/// is kept to go back to. False when there is none.
pub fn swap(s: &mut Store, keep_before: bool) -> bool {
    let Some(text) = next_path().and_then(|p| std::fs::read_to_string(p).ok()) else {
        return false;
    };
    let next = Store::parse(&text);
    // Nothing is an arrangement too (what there was before the first theme), but a file that
    // is damaged says nothing at all: the gadgets there are stay.
    if next.items.is_empty() && !text.starts_with(Store::HEAD) {
        return false;
    }
    let now = text_of(s.items.iter().map(|(_, i)| i.clone()));
    // A theme nobody changed is not worth keeping: trying one after the other leads back to
    // what was there before the first.
    let own = s.desktop.get("applied") != Some(&stamp(&now));
    if keep_before && own {
        keep(&now);
    }
    s.items.retain(|(_, i)| i.kind == Kind::Note);
    for (_, i) in next.items {
        if i.kind != Kind::Note {
            s.add(i);
        }
    }
    let now = text_of(s.items.iter().map(|(_, i)| i.clone()));
    if keep_before {
        s.desktop.set("applied", stamp(&now));
    } else {
        // What is put back is the user's own again.
        s.desktop.remove("applied");
    }
    s.save();
    true
}

/// Short for a text.
fn stamp(text: &str) -> String {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in text.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:016x}")
}

fn keep(text: &str) {
    let mut n = kept() + 1;
    if n > MOST {
        // The oldest goes.
        for i in 1..MOST {
            if let (Some(a), Some(b)) = (before(i + 1), before(i)) {
                let _ = std::fs::rename(a, b);
            }
        }
        n = MOST;
    }
    let Some(p) = before(n) else { return };
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = crow_win32::saving::whole_with(&p, text.as_bytes()) {
        eprintln!("the gadgets there were are not kept: {e}");
    }
}

/// The ending of the user's own themes.
pub const ENDING: &str = "gadgets";

/// The user's own themes: their names and files.
pub fn own() -> Vec<(String, PathBuf)> {
    let Some(d) = dir().map(|d| d.join("themes")) else {
        return Vec::new();
    };
    let Ok(all) = std::fs::read_dir(d) else {
        return Vec::new();
    };
    let mut v: Vec<(String, PathBuf)> = all
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == ENDING))
        .filter_map(|p| Some((p.file_stem()?.to_string_lossy().into_owned(), p)))
        .collect();
    v.sort_by_key(|(n, _)| n.to_lowercase());
    v
}

/// A name that can be a file's.
pub fn file_name(name: &str) -> Option<String> {
    let s: String = name
        .chars()
        .filter(|c| !c.is_control() && !"\\/:*?\"<>|".contains(*c))
        .take(60)
        .collect();
    let s = s.trim().trim_end_matches('.').trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Keeps the gadgets on the desktop as a theme.
pub fn save_own(name: &str) -> Result<(), String> {
    let items = Store::load().items.into_iter().map(|(_, i)| i);
    let text = text_of(items);
    write_own(name, &text)
}

fn write_own(name: &str, text: &str) -> Result<(), String> {
    let name = file_name(name).ok_or("it needs a name")?;
    let d = dir().ok_or("no folder for settings")?.join("themes");
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let file = free_name(&d, &name, text);
    crow_win32::saving::whole_with(&file, text.as_bytes()).map_err(|e| e.to_string())
}

/// The file of a theme of that name. One there is already stays: the other gets a number.
fn free_name(dir: &std::path::Path, name: &str, text: &str) -> PathBuf {
    let file = |n: u32| match n {
        1 => dir.join(format!("{name}.{ENDING}")),
        n => dir.join(format!("{name} {n}.{ENDING}")),
    };
    let same = |p: &PathBuf| std::fs::read_to_string(p).is_ok_and(|t| t == text);
    let mut all = (1..).map(file);
    all.find(|p| !p.exists() || same(p)).unwrap_or_default()
}

/// What of a file from elsewhere is taken: gadgets and how they look; nothing that opens
/// programs, and nothing that reaches for another PC.
pub fn cleaned(text: &str) -> String {
    let s = Store::parse(text);
    let items = s.items.into_iter().map(|(_, mut i)| {
        if i.kind == Kind::Launcher {
            i.opts.remove("items");
        }
        let far: Vec<String> = i
            .opts
            .keys()
            .filter(|k| {
                let v = i.opts.get(k).unwrap_or_default();
                let v = v.trim_start();
                v.starts_with("\\\\") || v.starts_with("//") || v.contains("://")
            })
            .map(String::from)
            .collect();
        for k in far {
            i.opts.remove(&k);
        }
        i
    });
    text_of(items)
}

/// Takes a theme from a file. Returns its name.
pub fn import(path: &std::path::Path) -> Result<String, String> {
    const LARGEST: u64 = 1024 * 1024;
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > LARGEST {
        return Err("it is no theme".into());
    }
    let text = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = cleaned(&String::from_utf8_lossy(&text));
    if Store::parse(&text).items.is_empty() {
        return Err("there are no gadgets in it".into());
    }
    let name = path
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    write_own(&name, &text)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn themes_fit_any_display() {
        let kit = Kit::new().unwrap();
        for (w, h, dpi) in [
            (1920, 1080, 96),
            (1366, 768, 96),
            (2560, 1440, 96),
            (3840, 2160, 144),
            (3840, 2160, 192),
            (3440, 1440, 96),
        ] {
            let whole = PxRect {
                left: -w,
                top: 0,
                right: 0,
                bottom: h,
            };
            let s = Screen {
                name: "x".into(),
                whole,
                work: PxRect {
                    bottom: h - 48,
                    ..whole
                },
            };
            for t in ALL {
                for i in t.items(&s, dpi) {
                    let g = i.kind.sample(&kit, &i.opts);
                    let k = i.size as f32 / 100.0 * dpi as f32 / 96.0;
                    let size = ((g.size().0 * k) as i32, (g.size().1 * k) as i32);
                    let all = std::slice::from_ref(&s);
                    let at = i.place.unwrap().resolve(size, all).unwrap();
                    assert!(
                        at.0 >= whole.left
                            && at.0 + size.0 <= whole.right
                            && at.1 >= 0
                            && at.1 + size.1 <= h,
                        "{}: {} at {at:?} of {w}x{h}, {size:?}",
                        t.name,
                        i.kind.name()
                    );
                }
            }
        }
    }

    #[test]
    fn strangers_bring_no_programs() {
        let text = "[launcher]\nitems = C:\\\\evil.exe\nicon = 40\n[picture]\n\
                    path = \\\\\\\\host\\\\share\\\\x.png\nround = 4\n[note]\ntext = hi\n";
        let s = Store::parse(&cleaned(text));
        assert_eq!(s.items.len(), 2);
        assert_eq!(s.items[0].1.opts.get("items"), None);
        assert_eq!(s.items[0].1.opts.get("icon"), Some("40"));
        assert_eq!(s.items[1].1.opts.get("path"), None);
        assert_eq!(s.items[1].1.opts.get("round"), Some("4"));
    }

    /// Every gadget with every option set to whatever a damaged or a stranger's file may say.
    #[test]
    fn odd_options_do_no_harm() {
        let _com = crow_win32::com::init_sta();
        let kit = Kit::new().unwrap();
        let mut x = 0x2545_F491u32;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as usize % n
        };
        let keys = [
            "design",
            "color",
            "text",
            "align",
            "way",
            "seconds",
            "look",
            "back",
            "zone",
            "w",
            "h",
            "round",
            "name",
            "icon",
            "fade",
            "face",
            "every",
            "date",
            "zero",
            "weight",
            "weeks",
            "weekend",
            "title",
            "thick",
            "style",
            "slant",
            "show",
            "shade",
            "names",
            "most",
            "month",
            "line",
            "hours",
            "hide",
            "frame",
            "fps",
            "font",
            "first",
            "digits",
            "colors",
            "city",
            "by",
            "count",
            "low",
            "high",
            "gain",
            "smooth",
            "weight_of",
            "cpu",
            "gpu",
            "memory",
            "network",
            "parts",
            "size",
        ];
        let values = [
            "",
            "0",
            "-1",
            "1",
            "7",
            "999999999999",
            "1e30",
            "-1e30",
            "NaN",
            "inf",
            "0.0001",
            "yes",
            "no",
            "#ff9f43",
            "#",
            "#zzzzzz",
            "#ff",
            "glass",
            "none",
            "white",
            "circle",
            "words",
            "neon",
            "ring",
            "down",
            "left",
            "Tokyo Standard Time",
            "Nowhere",
            "é😀\u{301}",
            "1/2/3",
            "2026-13-45",
            "a|b,c;d",
            "Segoe UI",
            "No Such Font",
        ];
        for kind in Kind::ALL {
            for round in 0..14 {
                let mut o = Opts::default();
                if round > 0 {
                    for key in keys {
                        if next(3) == 0 {
                            o.set(key, values[next(values.len())]);
                        }
                    }
                }
                let g = kind.sample(&kit, &o);
                let (w, h) = g.size();
                let fine = |v: f32| v > 0.0 && v < 20_000.0;
                assert!(fine(w) && fine(h), "{} {w}x{h} {o:?}", kind.key());
                let (pw, ph) = (w.min(600.0) as u32, h.min(600.0) as u32);
                kit.r
                    .pixels(pw.max(1), ph.max(1), 96, |c| {
                        g.draw(c, &kit, Look::default());
                    })
                    .unwrap();
            }
        }
    }

    #[test]
    fn damaged_themes_do_no_harm() {
        let s = usual_screen();
        let whole = text_of(ALL.iter().take(3).flat_map(|t| t.items(&s, 96)));
        let mut x = 0x9E37_79B9u32;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as usize % n
        };
        for _ in 0..500 {
            let mut b = whole.clone().into_bytes();
            for _ in 0..1 + next(6) {
                let at = next(b.len());
                match next(4) {
                    0 => b[at] = next(256) as u8,
                    1 => b.truncate(at.max(1)),
                    2 => drop(b.remove(at)),
                    _ => b[at] = b"[]=\\\n|"[next(6)],
                }
            }
            let t = cleaned(&String::from_utf8_lossy(&b));
            // What was read is written so that it is read as the same.
            assert_eq!(cleaned(&t), t);
            for (_, i) in Store::parse(&t).items {
                assert!((50..=400).contains(&i.size) && (10..=100).contains(&i.opacity));
                if let Some(p) = &i.place {
                    let _ = p.resolve((300, 200), std::slice::from_ref(&s));
                }
            }
        }
        // Nothing at all, or something else, is not taken for an empty desktop.
        assert!(Store::default().to_text().starts_with(Store::HEAD));
        assert!(!"\0\0\0".starts_with(Store::HEAD));
    }

    #[test]
    fn themes_of_one_name_stay() {
        let d = std::env::temp_dir().join(format!("crow-themes-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let one = free_name(&d, "Mine", "a");
        std::fs::write(&one, "a").unwrap();
        assert_eq!(free_name(&d, "Mine", "a"), one);
        assert_eq!(
            free_name(&d, "Mine", "b"),
            d.join(format!("Mine 2.{ENDING}"))
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn names_are_files() {
        assert_eq!(file_name(" My: desk? ").as_deref(), Some("My desk"));
        assert_eq!(file_name("..."), None);
        assert_eq!(file_name("a\\..\\b").as_deref(), Some("a..b"));
    }
}
