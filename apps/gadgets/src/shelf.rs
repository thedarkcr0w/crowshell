//! The gallery's page of themes: a picture of each, and what can be done with one.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use crow_render::{Canvas, Color, Image, Pixels, Rect};
use crow_theme::window::{BORDER, CARD, CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, FAINT, MUTED, RED, TEXT};
use crow_win32::{Win, wallpaper};

use crate::gadget::{Kit, TOLD, Type, white, work};
use crate::place::{self, Screen};
use crate::store::Store;
use crate::themes::{self, ENDING};

/// The pictures are there.
pub const PICTURES: u32 = TOLD;
/// Something that took a moment is done.
pub const DONE: u32 = TOLD + 1;

pub const FOOT: f32 = 108.0;
const PAD: f32 = 24.0;
const GAP: f32 = 14.0;
/// How many pixels wide pictures are.
const WIDE: u32 = 560;

#[derive(Clone)]
enum Kept {
    Ours(usize),
    Own(String, PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Tile(usize),
    Use,
    Back,
    Save,
    Import,
    Export,
    Delete,
    Wallpaper,
    /// The n-th display, or all of them.
    Display(usize),
}

/// What a worker says in the end.
type Said = Result<String, String>;

pub struct Shelf {
    list: Vec<Kept>,
    pictures: Vec<Option<Image>>,
    loading: Option<Receiver<Vec<Option<Pixels>>>>,
    working: Option<Receiver<Said>>,
    screens: Vec<Screen>,
    /// The display themes go on; as many as there are: all.
    display: usize,
    selected: usize,
    hover: Option<Hit>,
    scroll: f32,
    wallpaper: bool,
    /// The name of the theme that is being kept.
    naming: Option<String>,
    /// Delete was clicked once.
    armed: bool,
    said: Option<String>,
    back: bool,
}

impl Shelf {
    pub fn new() -> Self {
        let mut s = Self {
            list: Vec::new(),
            pictures: Vec::new(),
            loading: None,
            working: None,
            screens: place::screens(),
            display: 0,
            selected: 0,
            hover: None,
            scroll: 0.0,
            wallpaper: false,
            naming: None,
            armed: false,
            said: None,
            back: themes::kept() > 0,
        };
        s.look();
        s
    }

    fn look(&mut self) {
        self.list = (0..themes::ALL.len()).map(Kept::Ours).collect();
        let own = themes::own().into_iter();
        self.list.extend(own.map(|(n, p)| Kept::Own(n, p)));
        self.selected = self.selected.min(self.list.len() - 1);
        self.back = themes::kept() > 0;
    }

    /// Has the pictures drawn, once.
    pub fn start(&mut self, win: Win) {
        if self.loading.is_some() || !self.pictures.is_empty() {
            return;
        }
        let list = self.list.clone();
        let real = self.screens.first().cloned();
        self.loading = Some(work(win, PICTURES, move || draw_pictures(&list, real)));
    }

    /// The same at once, for a snapshot.
    pub fn start_now(&mut self, kit: &Kit) {
        let v = draw_pictures(&self.list, self.screens.first().cloned());
        self.take(kit, v);
    }

    fn take(&mut self, kit: &Kit, v: Vec<Option<Pixels>>) {
        self.pictures = v
            .into_iter()
            .map(|p| kit.r.image_from_pixels(&p?, 96.0).ok())
            .collect();
    }

    pub fn told(&mut self, kit: &Kit, win: Win, msg: u32) {
        match msg {
            PICTURES => {
                if let Some(v) = self.loading.as_ref().and_then(|r| r.try_recv().ok()) {
                    self.loading = None;
                    self.take(kit, v);
                }
            }
            DONE => {
                if let Some(r) = self.working.as_ref().and_then(|r| r.try_recv().ok()) {
                    self.working = None;
                    self.say(r);
                    self.refresh(win);
                }
            }
            _ => {}
        }
        win.invalidate();
    }

    fn say(&mut self, r: Said) {
        self.said = match r {
            Ok(s) if s.is_empty() => None,
            Ok(s) => Some(s),
            Err(e) => Some(format!("That did not work: {e}.")),
        };
    }

    /// The list again, after themes came or went.
    fn refresh(&mut self, win: Win) {
        self.look();
        self.pictures.clear();
        self.loading = None;
        self.start(win);
    }

    fn grid(size: (f32, f32), top: f32) -> Rect {
        Rect::new(0.0, top - 4.0, size.0, (size.1 - top - FOOT).max(0.0) + 4.0)
    }

    fn tiles(&self, size: (f32, f32), top: f32) -> Vec<Rect> {
        const N: usize = 3;
        let w = (size.0 - 2.0 * PAD - GAP * (N as f32 - 1.0)) / N as f32;
        let h = (w - 16.0) * 9.0 / 16.0 + 16.0 + 46.0;
        (0..self.list.len())
            .map(|i| {
                let x = PAD + (i % N) as f32 * (w + GAP);
                let y = top + (i / N) as f32 * (h + GAP) - self.scroll;
                Rect::new(x, y, w, h)
            })
            .collect()
    }

    /// The buttons below, with what they say.
    fn buttons(&self, size: (f32, f32)) -> Vec<(Hit, String, Rect)> {
        let (w, h) = size;
        let y = h - 46.0;
        let mut v = vec![(
            Hit::Use,
            "Use theme".to_string(),
            Rect::new(w - PAD - 116.0, y, 116.0, 34.0),
        )];
        let mut x = PAD;
        let mut add = |hit, name: &str, wide: f32| {
            v.push((hit, name.to_string(), Rect::new(x, y, wide, 34.0)));
            x += wide + 8.0;
        };
        if self.naming.is_some() {
            add(Hit::Save, "Save", 72.0);
            return v;
        }
        if self.back {
            add(Hit::Back, "Put back what was there", 178.0);
        }
        add(Hit::Save, "Save mine", 92.0);
        add(Hit::Import, "Import", 76.0);
        if matches!(self.list.get(self.selected), Some(Kept::Own(..))) {
            add(Hit::Export, "Export", 76.0);
            let says = if self.armed { "Click again" } else { "Delete" };
            add(Hit::Delete, says, 92.0);
        }
        v
    }

    fn wallpaper_box(size: (f32, f32)) -> Rect {
        Rect::new(size.0 - PAD - 190.0, size.1 - FOOT + 18.0, 190.0, 26.0)
    }

    /// The displays to choose from: each, and all.
    fn displays(&self, size: (f32, f32)) -> Vec<(usize, String, Rect)> {
        let n = self.screens.len();
        if n < 2 {
            return Vec::new();
        }
        let y = size.1 - FOOT + 17.0;
        let mut x = size.0 - PAD - 190.0 - 16.0;
        let mut v = Vec::new();
        for i in (0..=n).rev() {
            let name = match i {
                0 => "Main".to_string(),
                i if i == n => "All".to_string(),
                i => (i + 1).to_string(),
            };
            let w = if i == 0 || i == n { 50.0 } else { 30.0 };
            x -= w + 4.0;
            v.push((i, name, Rect::new(x, y, w, 28.0)));
        }
        v
    }

    pub fn hit(&self, size: (f32, f32), top: f32, x: f32, y: f32) -> Option<Hit> {
        if let Some((h, ..)) = self
            .buttons(size)
            .into_iter()
            .find(|(_, _, r)| r.contains(x, y))
        {
            return Some(h);
        }
        if let Some((i, ..)) = self
            .displays(size)
            .into_iter()
            .find(|(_, _, r)| r.contains(x, y))
        {
            return Some(Hit::Display(i));
        }
        if self.has_wallpaper() && Self::wallpaper_box(size).contains(x, y) {
            return Some(Hit::Wallpaper);
        }
        if !Self::grid(size, top).contains(x, y) {
            return None;
        }
        self.tiles(size, top)
            .iter()
            .position(|r| r.contains(x, y))
            .map(Hit::Tile)
    }

    fn has_wallpaper(&self) -> bool {
        matches!(self.list.get(self.selected), Some(Kept::Ours(_)))
    }

    fn words(&self, i: usize) -> (String, String) {
        match &self.list[i] {
            Kept::Ours(n) => {
                let t = &themes::ALL[*n];
                (t.name.to_string(), t.about.to_string())
            }
            Kept::Own(n, _) => (n.clone(), "Your own.".to_string()),
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, size: (f32, f32), top: f32) {
        let (w, h) = size;
        let tiles = self.tiles(size, top);
        c.clip(Self::grid(size, top), |c| {
            for (i, r) in tiles.iter().enumerate() {
                if r.bottom() < top - 4.0 || r.y > h - FOOT {
                    continue;
                }
                let back = match (i == self.selected, self.hover == Some(Hit::Tile(i))) {
                    (true, _) => SELECTED,
                    (_, true) => CARD_HOVER,
                    _ => CARD,
                };
                c.fill_round_rect(*r, 12.0, back);
                let edge = if i == self.selected { ACCENT } else { BORDER };
                c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, edge, 1.0);
                let p = Rect::new(r.x + 8.0, r.y + 8.0, r.w - 16.0, (r.w - 16.0) * 9.0 / 16.0);
                match self.pictures.get(i) {
                    Some(Some(img)) => c.fill_round_rect_image_cover(img, p, 7.0),
                    _ => c.fill_round_rect(p, 7.0, white(0.05)),
                }
                let (name, about) = self.words(i);
                let at = Rect::new(r.x + 12.0, p.bottom() + 5.0, r.w - 24.0, 20.0);
                kit.text(c, &name, Type::text(13.0).semibold(), at, TEXT);
                let at = Rect::new(r.x + 12.0, p.bottom() + 23.0, r.w - 24.0, 18.0);
                kit.text(c, &about, Type::text(11.5), at, MUTED);
            }
        });
        c.set_origin(0.0, 0.0);
        c.fill_rect(
            Rect::new(0.0, h - FOOT, w, FOOT),
            Color::rgba(0, 0, 0, 0.14),
        );
        c.fill_rect(Rect::new(0.0, h - FOOT, w, 1.0), BORDER);
        let (name, about) = self.words(self.selected);
        let y = h - FOOT + 10.0;
        let room = w - 2.0 * PAD - 420.0;
        let t = Type::text(14.0).semibold();
        kit.text(c, &name, t, Rect::new(PAD, y, room, 22.0), TEXT);
        let says = self.said.as_deref().unwrap_or(match self.naming {
            Some(_) => "What should your theme be called?",
            None => &about,
        });
        let at = Rect::new(PAD, y + 21.0, room + 60.0, 20.0);
        kit.text(c, says, Type::text(12.5), at, MUTED);
        if self.has_wallpaper() {
            let r = Self::wallpaper_box(size);
            let b = Rect::new(r.x, r.y + 4.0, 18.0, 18.0);
            let hot = self.hover == Some(Hit::Wallpaper);
            if self.wallpaper {
                c.fill_round_rect(b, 5.0, ACCENT);
                kit.text(c, "\u{E73E}", Type::glyph(10.0), b, TEXT);
            } else {
                c.fill_round_rect(b, 5.0, if hot { CARD_HOVER } else { CARD });
                c.stroke_round_rect(b.inset(0.5, 0.5), 4.5, white(0.3), 1.0);
            }
            let at = Rect::new(r.x + 27.0, r.y, r.w - 27.0, r.h);
            kit.text(c, "Its wallpaper, too", Type::text(12.5), at, TEXT);
        }
        for (i, name, r) in self.displays(size) {
            let on = i == self.display;
            let back = match (on, self.hover == Some(Hit::Display(i))) {
                (true, _) => ACCENT.with_alpha(0.85),
                (_, true) => white(0.14),
                _ => white(0.07),
            };
            c.fill_round_rect(r, 8.0, back);
            kit.text(c, &name, Type::text(12.0).semibold().center(), r, TEXT);
        }
        for (hit, name, r) in self.buttons(size) {
            let hot = self.hover == Some(hit);
            let back = match hit {
                Hit::Use => ACCENT.with_alpha(if hot { 1.0 } else { 0.88 }),
                Hit::Delete if self.armed => RED.with_alpha(if hot { 1.0 } else { 0.8 }),
                _ => white(if hot { 0.14 } else { 0.08 }),
            };
            c.fill_round_rect(r, 8.0, back);
            let t = Type::text(12.5).semibold().center();
            kit.text(c, &name, t, r, TEXT);
        }
        if let Some(n) = &self.naming {
            let f = Rect::new(PAD + 80.0, h - 46.0, 260.0, 34.0);
            c.fill_round_rect(f, 8.0, CARD);
            c.stroke_round_rect(f.inset(0.5, 0.5), 7.5, ACCENT, 1.0);
            let at = Rect::new(f.x + 12.0, f.y, f.w - 24.0, f.h);
            let t = Type::text(13.0);
            if n.is_empty() {
                kit.text(c, "Name", t, at, FAINT);
            } else {
                kit.text(c, n, t, at, TEXT);
            }
            let x = kit.measure(n, t).min(at.w);
            c.fill_rect(Rect::new(at.x + x + 1.0, f.y + 9.0, 1.5, 16.0), ACCENT);
        }
    }

    pub fn hover(&mut self, hit: Option<Hit>) -> bool {
        std::mem::replace(&mut self.hover, hit) != hit
    }

    pub fn wheel(&mut self, size: (f32, f32), top: f32, notches: f32) {
        self.scroll -= crow_win32::wheel::by(notches, 60.0, size.1 - top - FOOT);
        self.keep_scroll(size, top);
    }

    pub fn keep_scroll(&mut self, size: (f32, f32), top: f32) {
        let scroll = self.scroll;
        let end = self
            .tiles(size, top)
            .last()
            .map_or(0.0, |r| r.bottom() + scroll);
        let most = (end + 8.0 - (size.1 - FOOT)).max(0.0);
        self.scroll = self.scroll.clamp(0.0, most);
    }

    /// The displays the theme goes on.
    fn on(&self) -> Vec<Screen> {
        match self.screens.get(self.display) {
            Some(s) => vec![s.clone()],
            None => self.screens.clone(),
        }
    }

    fn use_it(&mut self, win: Win) {
        let Some(k) = self.list.get(self.selected).cloned() else {
            return;
        };
        let screens = self.on();
        let wants = self.wallpaper && self.has_wallpaper();
        let main = self.screens.first().cloned();
        self.said = None;
        self.working = Some(work(win, DONE, move || {
            let text = match &k {
                Kept::Ours(n) => {
                    let t = &themes::ALL[*n];
                    let all = screens.iter().flat_map(|s| t.items(s, themes::dpi_of(s)));
                    themes::text_of(all)
                }
                Kept::Own(_, p) => std::fs::read_to_string(p).map_err(|e| e.to_string())?,
            };
            themes::apply(&text, true)?;
            if let (true, Kept::Ours(n), Some(s)) = (wants, &k, main) {
                paper(&themes::ALL[*n], &s)?;
            }
            Ok("It is on the desktop. Its gadgets can be moved and changed.".to_string())
        }));
    }

    fn save(&mut self, win: Win) {
        let Some(name) = self.naming.take() else {
            if Store::load().items.is_empty() {
                self.said = Some("There are no gadgets on the desktop to keep.".into());
            } else {
                self.said = None;
                self.naming = Some(String::new());
            }
            return;
        };
        let r = themes::save_own(&name).map(|()| "Your theme is kept.".to_string());
        self.say(r);
        self.refresh(win);
    }

    fn import(&mut self, win: Win) {
        self.working = Some(work(win, DONE, move || {
            let kinds: &[(&str, &str)] = &[("Themes", "*.gadgets"), ("All files", "*.*")];
            let v = crow_win32::pick::open(None, kinds, None, false);
            let Some(p) = v.into_iter().next() else {
                return Ok(String::new());
            };
            themes::import(&p).map(|n| format!("{n} is one of your themes now."))
        }));
    }

    fn export(&mut self, win: Win) {
        let Some(Kept::Own(name, path)) = self.list.get(self.selected).cloned() else {
            return;
        };
        self.working = Some(work(win, DONE, move || {
            let kinds: &[(&str, &str)] = &[("Themes", "*.gadgets")];
            let to = crow_win32::pick::save(None, kinds, None, &format!("{name}.{ENDING}"), ENDING);
            let Some(to) = to else {
                return Ok(String::new());
            };
            std::fs::copy(&path, &to).map_err(|e| e.to_string())?;
            Ok("The theme is in that file.".into())
        }));
    }

    fn delete(&mut self, win: Win) {
        if !std::mem::replace(&mut self.armed, true) {
            return;
        }
        self.armed = false;
        let Some(Kept::Own(_, path)) = self.list.get(self.selected) else {
            return;
        };
        let r = std::fs::remove_file(path);
        self.say(
            r.map(|()| "The theme is gone.".into())
                .map_err(|e| e.to_string()),
        );
        self.refresh(win);
    }

    pub fn click(&mut self, win: Win, hit: Hit) {
        if hit != Hit::Delete {
            self.armed = false;
        }
        match hit {
            Hit::Tile(i) => {
                self.selected = i;
                self.said = None;
                self.naming = None;
            }
            Hit::Use => self.use_it(win),
            Hit::Back => {
                let r = themes::put_back().map(|()| "What was there is back.".to_string());
                self.say(r);
                self.back = themes::kept() > 0;
            }
            Hit::Save => self.save(win),
            Hit::Import => self.import(win),
            Hit::Export => self.export(win),
            Hit::Delete => self.delete(win),
            Hit::Wallpaper => self.wallpaper = !self.wallpaper,
            Hit::Display(i) => self.display = i,
        }
        win.invalidate();
    }

    pub fn use_at(&mut self, win: Win, i: usize) {
        self.click(win, Hit::Tile(i));
        self.use_it(win);
    }

    /// A character typed. False when it is nothing for here.
    pub fn typed(&mut self, ch: char) -> bool {
        let Some(n) = &mut self.naming else {
            return false;
        };
        if n.chars().count() < 60 {
            n.push(ch);
        }
        true
    }

    /// A key. False when it is nothing for here.
    pub fn key(&mut self, win: Win, vk: u16) -> bool {
        use crow_win32::msg::{VK_BACK, VK_ESCAPE, VK_RETURN};
        match (vk, &mut self.naming) {
            (v, Some(n)) if v == VK_BACK.0 => {
                n.pop();
            }
            (v, naming @ Some(_)) if v == VK_ESCAPE.0 => *naming = None,
            (v, Some(_)) if v == VK_RETURN.0 => self.save(win),
            (v, None) if v == VK_RETURN.0 => self.use_it(win),
            _ => return false,
        }
        win.invalidate();
        true
    }
}

/// Makes a theme's picture the wallpaper, in the main display's size.
fn paper(t: &themes::Theme, s: &Screen) -> Result<(), String> {
    let kit = Kit::new().map_err(|e| e.to_string())?;
    let d = themes::dir().ok_or("no folder for settings")?;
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let path = d.join(format!("{}.png", t.name.to_lowercase()));
    let path = path.to_string_lossy().into_owned();
    let (w, h) = (
        s.whole.width().max(1) as u32,
        s.whole.height().max(1) as u32,
    );
    kit.r
        .snapshot(w, h, 96, &path, |c| {
            t.scene.draw(c, Rect::new(0.0, 0.0, w as f32, h as f32))
        })
        .map_err(|e| e.to_string())?;
    wallpaper::set_all(&path).map_err(|e| e.to_string())
}

fn draw_pictures(list: &[Kept], real: Option<Screen>) -> Vec<Option<Pixels>> {
    let Ok(kit) = Kit::new() else {
        return Vec::new();
    };
    list.iter()
        .map(|k| match k {
            Kept::Ours(n) => themes::picture(&kit, &themes::ALL[*n], WIDE),
            Kept::Own(_, p) => {
                let text = std::fs::read_to_string(p).ok()?;
                let items: Vec<_> = Store::parse(&text).items.into_iter().map(|x| x.1).collect();
                let s = real.clone().unwrap_or_else(themes::usual_screen);
                themes::picture_of(&kit, None, &items, &s, themes::dpi_of(&s), WIDE)
            }
        })
        .collect()
}
