//! A row of icons: programs, folders and files that a click opens. What is dropped on it is
//! added (nothing is moved); its menu takes one out again.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use crow_render::{Canvas, Color, Image, Pixels, Rect};
use crow_ui::menu::Entry;
use crow_win32::dragdrop::{self, DropState, Registration, Zone};
use crow_win32::{PxRect, files, shell};

use crate::gadget::{
    Cx, FIRST_ID, Gadget, Kit, Look, TOLD, Type, black, card, open_folder, submenu, white, work,
};
use crate::options::Control;
use crate::store::Opts;

const ICONS: u32 = TOLD;
const DROP: u32 = TOLD + 1;
/// Not the name of any folder: what is dropped is only looked at.
const ZONE: &str = "crowshell:launcher";

const M_REMOVE: usize = FIRST_ID;
/// The most there can be.
const MOST: usize = 40;
const GAP: f32 = 10.0;
const PAD: f32 = 14.0;

pub struct Launcher {
    items: Vec<String>,
    icons: Vec<Option<Image>>,
    icon: f32,
    tall: bool,
    back: bool,
    names: bool,
    reading: Option<Receiver<Vec<Option<Pixels>>>>,
    drops: Rc<RefCell<DropState>>,
    registered: Option<Registration>,
    target: bool,
    sample: bool,
}

/// Paths in a setting are apart by a character that none has.
fn split(s: &str) -> Vec<String> {
    s.split('|')
        .filter(|p| !p.is_empty())
        .take(MOST)
        .map(String::from)
        .collect()
}

fn name(p: &str) -> String {
    let n = std::path::Path::new(p);
    let shown = match n.extension().and_then(|e| e.to_str()) {
        Some("lnk" | "exe" | "url") => n.file_stem(),
        _ => n.file_name(),
    };
    shown.map_or_else(|| p.to_string(), |n| n.to_string_lossy().into_owned())
}

impl Launcher {
    pub fn new(opts: &Opts) -> Self {
        let mut l = Self {
            items: Vec::new(),
            icons: Vec::new(),
            icon: 44.0,
            tall: false,
            back: true,
            names: false,
            reading: None,
            drops: Default::default(),
            registered: None,
            target: false,
            sample: false,
        };
        l.read(opts);
        l
    }

    fn read(&mut self, opts: &Opts) {
        self.items = split(opts.get("items").unwrap_or(""));
        self.icon = opts.number("icon").unwrap_or(44.0).clamp(20.0, 128.0);
        self.tall = opts.get("way") == Some("down");
        self.back = opts.get("back") != Some("none");
        self.names = opts.is_on("names", false);
    }

    fn cell(&self) -> (f32, f32) {
        match self.names {
            true => (self.icon + 34.0, self.icon + 22.0),
            false => (self.icon, self.icon),
        }
    }

    /// How many places there are.
    fn places(&self) -> usize {
        self.items.len().max(if self.sample { 5 } else { 1 })
    }

    fn at(&self, i: usize) -> Rect {
        let (w, h) = self.cell();
        let k = i as f32;
        match self.tall {
            true => Rect::new(PAD, PAD + k * (h + GAP), w, h),
            false => Rect::new(PAD + k * (w + GAP), PAD, w, h),
        }
    }

    fn fetch(&mut self, cx: &Cx<'_>) {
        let (items, px) = (self.items.clone(), (self.icon * cx.scale).round() as u32);
        self.reading = Some(work(cx.win, ICONS, move || {
            items
                .iter()
                .map(|p| {
                    let b = files::thumbnail(p, px)?;
                    Some(Pixels {
                        width: b.width,
                        height: b.height,
                        data: b.data,
                    })
                })
                .collect()
        }));
    }

    fn keep(&mut self, cx: &mut Cx<'_>) {
        cx.opts.set("items", self.items.join("|"));
        cx.save = true;
        cx.redraw = true;
        self.fetch(cx);
    }
}

impl Gadget for Launcher {
    fn size(&self) -> (f32, f32) {
        let last = self.at(self.places() - 1);
        let w = if self.items.is_empty() && !self.sample {
            last.right().max(210.0)
        } else {
            last.right()
        };
        (w + PAD, last.bottom() + PAD)
    }

    fn solid(&self) -> bool {
        true
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let (w, h) = self.size();
        let all = Rect::new(0.0, 0.0, w, h);
        if self.back || self.items.is_empty() && !self.sample {
            card(c, all, 18.0);
        }
        if self.target {
            c.fill_round_rect(all, 18.0, crow_theme::ACCENT.with_alpha(0.3));
        }
        if self.sample {
            let colors = [
                Color::rgba(255, 120, 92, 1.0),
                Color::rgba(88, 166, 255, 1.0),
                Color::rgba(92, 208, 140, 1.0),
                Color::rgba(250, 198, 84, 1.0),
                Color::rgba(176, 136, 250, 1.0),
            ];
            let glyphs = ["\u{E8B7}", "\u{E774}", "\u{E8D6}", "\u{E722}", "\u{E943}"];
            for (i, (k, g)) in colors.into_iter().zip(glyphs).enumerate() {
                let r = self.at(i);
                c.fill_round_rect_vgradient(r, 11.0, k, k.with_alpha(0.7));
                kit.text(c, g, Type::glyph(r.h * 0.5), r, white(0.96));
            }
            return;
        }
        if self.items.is_empty() {
            let t = Type::text(13.0).center();
            kit.text(c, "Drop programs and files here", t, all, white(0.75));
            return;
        }
        for (i, p) in self.items.iter().enumerate() {
            let r = self.at(i);
            let hot = look.hot == Some(i as u32);
            if hot {
                c.fill_round_rect(r.inset(-5.0, -5.0), 10.0, white(0.14));
            }
            let grow = if hot { 2.0 } else { 0.0 };
            let icon = Rect::new(r.x + (r.w - self.icon) / 2.0, r.y, self.icon, self.icon);
            let icon = icon.inset(-grow, -grow);
            match self.icons.get(i).and_then(Option::as_ref) {
                Some(img) => crow_ui::kit::fit(c, img, icon),
                None => kit.text(c, "\u{E7C3}", Type::glyph(icon.h * 0.6), icon, white(0.6)),
            }
            if self.names {
                let at = Rect::new(r.x - 4.0, r.bottom() - 20.0, r.w + 8.0, 20.0);
                let t = Type::text(11.0).center();
                if !self.back {
                    kit.text(c, &name(p), t, at.offset(0.0, 1.0), black(0.7));
                }
                kit.text(c, &name(p), t, at, white(0.94));
            }
        }
        if let Some(i) = look.hot.filter(|_| !self.names)
            && let Some(p) = self.items.get(i as usize)
        {
            // Its name, below or beside.
            let r = self.at(i as usize);
            let n = name(p);
            let tw = kit.measure(&n, Type::text(12.0)).min(w + 30.0) + 20.0;
            let tip = match self.tall {
                true => return,
                false => {
                    // Within what its window has room for.
                    let x = r.x + r.w / 2.0 - tw / 2.0;
                    let x = x.min(w + 30.0 - tw).max(-30.0);
                    Rect::new(x, h + 4.0, tw, 24.0)
                }
            };
            c.fill_round_rect(tip, 8.0, Color::rgba(24, 26, 32, 0.94));
            let t = Type::text(12.0).center();
            kit.text(c, &n, t, tip.inset(6.0, 0.0), white(0.95));
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<u32> {
        (0..self.items.len())
            .find(|i| self.at(*i).inset(-5.0, -5.0).contains(x, y))
            .map(|i| i as u32)
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.drops.borrow_mut().zones = vec![Zone {
            rect: PxRect {
                left: 0,
                top: 0,
                right: i32::MAX,
                bottom: i32::MAX,
            },
            folder: ZONE.into(),
        }];
        self.registered = dragdrop::register(cx.win, DROP, self.drops.clone())
            .inspect_err(|e| eprintln!("the launcher takes no drops: {e}"))
            .ok();
        self.fetch(cx);
    }

    fn told(&mut self, cx: &mut Cx<'_>, msg: u32) {
        if msg == ICONS {
            let Some(v) = self.reading.as_ref().and_then(|r| r.try_recv().ok()) else {
                return;
            };
            self.reading = None;
            self.icons = v
                .into_iter()
                .map(|p| cx.kit.r.image_from_pixels(&p?, 96.0).ok())
                .collect();
            cx.redraw = true;
            return;
        }
        let (over, dropped) = {
            let mut s = self.drops.borrow_mut();
            (s.hover.is_some(), std::mem::take(&mut s.dropped))
        };
        if over != self.target {
            self.target = over;
            cx.redraw = true;
        }
        let paths: Vec<PathBuf> = dropped.into_iter().flat_map(|d| d.paths).collect();
        if paths.is_empty() {
            return;
        }
        for p in paths {
            let p = p.to_string_lossy().into_owned();
            if !self.items.contains(&p) && self.items.len() < MOST {
                self.items.push(p);
            }
        }
        self.keep(cx);
    }

    fn click(&mut self, _cx: &mut Cx<'_>, hit: Option<u32>) {
        let Some(p) = hit.and_then(|i| self.items.get(i as usize)).cloned() else {
            return;
        };
        // On a thread: an item on a share that is gone takes Windows 20 s to say so, and
        // opening may wait for an administrator's question.
        let opened = std::thread::Builder::new()
            .name("launcher-open".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                if std::path::Path::new(&p).is_dir() {
                    return open_folder(&p);
                }
                if let Err(e) = shell::open(&p) {
                    eprintln!("{p} not opened: {e}");
                }
            });
        if let Err(e) = opened {
            eprintln!("not opened: {e}");
        }
    }

    /// A second click is not another one.
    fn double_click(&mut self, _cx: &mut Cx<'_>, _hit: Option<u32>) {}

    fn settings(&self, _opts: &Opts) -> Vec<Entry> {
        if self.items.is_empty() {
            return Vec::new();
        }
        let list = self
            .items
            .iter()
            .enumerate()
            .map(|(i, p)| Entry::Item {
                id: M_REMOVE + i,
                glyph: ' ',
                label: name(p),
                danger: false,
            })
            .collect();
        vec![submenu('\u{E74D}', "Take out", list)]
    }

    fn pick(&mut self, cx: &mut Cx<'_>, id: usize) {
        let i = id - M_REMOVE;
        if i < self.items.len() {
            self.items.remove(i);
            self.keep(cx);
        }
    }

    fn controls(&self, _opts: &Opts) -> Vec<Control> {
        vec![
            Control::choice("way", "Goes", &[("", "Across"), ("down", "Down")]),
            Control::Slider {
                key: "icon",
                label: "Icons",
                range: (24.0, 96.0, 4.0),
                usual: 44.0,
                unit: "",
            },
            Control::switch("names", "Names", false),
            Control::choice("back", "Behind it", &[("", "Glass"), ("none", "Nothing")]),
        ]
    }

    fn reload(&mut self, cx: &mut Cx<'_>) {
        self.read(cx.opts);
        self.fetch(cx);
        cx.redraw = true;
    }

    fn show_sample(&mut self, _kit: &Kit) {
        self.sample = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_kept_apart() {
        assert_eq!(split("C:\\a b.lnk||D:\\c"), ["C:\\a b.lnk", "D:\\c"]);
        assert!(split("").is_empty());
        assert_eq!(name("C:\\x\\Notes.txt"), "Notes.txt");
        assert_eq!(name("C:\\x\\Game.lnk"), "Game");
        assert_eq!(name("D:\\"), "D:\\");
    }
}
