//! Settings > Themes: CrowShell's and the user's own, with a small picture of what each looks
//! like; one click uses one, and it can be taken back. Saving, giving away and taking in.

use crow_config::Settings;
use crow_render::{Canvas, Color, Rect};
use crow_win32::Win;
use crow_win32::filesapp::{self, Pick, Picker};

use crate::page::{
    Armed, Form, Group, Note, Row, Source, Typed, Worker, button, choice, primary, spot,
};
use crate::themes::{self, EXTENSION, Theme, Wall};
use crate::tiles::{Tile, Tiled, cache};

const UNDO: usize = 1;
const NAME_IT: usize = 2;
const SAVE: usize = 3;
const NOT: usize = 4;
const NAME: usize = 5;
const IMPORT: usize = 6;
const SOUNDS: usize = 7;
const SAVER: usize = 8;
const POINTERS: usize = 9;
const ACCENT_OWN: usize = 10;
const HEX: usize = 11;
const HEX_USE: usize = 12;
/// CrowShell's blue, then [`SPOTS`], then Windows' accent color.
const ACCENTS: usize = 100;
const SPOTS: [themes::Rgb; 9] = [
    (94, 92, 230),
    (175, 82, 222),
    (226, 64, 140),
    (232, 62, 62),
    (226, 108, 28),
    (196, 144, 16),
    (52, 160, 80),
    (18, 152, 152),
    (116, 126, 146),
];
/// The user's theme `i`: `OWN + 10 * i` plus one of these.
const OWN: usize = 1000;
const EXPORT: usize = 0;
const DELETE: usize = 1;

/// The version of the pictures of the themes: another one when they look different.
const PICTURES: u32 = 1;

enum Found {
    /// A picture was drawn.
    Drawn,
    /// A theme is in use.
    Done(Note),
    Taken(Note),
}

pub struct ThemesPage {
    list: Vec<Theme>,
    /// How many of them are CrowShell's.
    own: usize,
    before: Option<Theme>,
    settings: Settings,
    name: Option<Form<1>>,
    /// A color being typed.
    hex: Option<Form<1>>,
    armed: Armed,
    worker: Worker<Found>,
    /// What is being used now.
    using: Option<String>,
}

fn picture(art: &str) -> Option<std::path::PathBuf> {
    Some(cache()?.join(format!("theme-{art}-{PICTURES}.jpg")))
}

impl ThemesPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            list: Vec::new(),
            own: 0,
            before: None,
            settings: Settings::default(),
            name: None,
            hex: None,
            armed: Armed::default(),
            worker: Worker::new(win),
            using: None,
        };
        p.refresh();
        let arts: Vec<String> = p
            .list
            .iter()
            .filter_map(|t| match &t.wall {
                Wall::Art(a) => Some(a.clone()),
                _ => None,
            })
            .collect();
        p.worker.run(move |r| {
            if let Some(dir) = cache() {
                let _ = std::fs::create_dir_all(dir);
            }
            for art in arts {
                if let Some(f) = picture(&art).filter(|f| !f.is_file())
                    && themes::draw(&art, (480, 270), &f)
                {
                    r.send(Found::Drawn);
                }
            }
        });
        p
    }

    /// Uses a theme, on the worker.
    fn start(&mut self, t: Theme) -> Note {
        let name = t.name.clone();
        self.using = Some(name.clone());
        self.worker.then(move |r| {
            r.send(Found::Done(Some(match t.choose() {
                Ok(()) => (format!("Theme: {name}"), false),
                Err(e) => (e, true),
            })));
        });
        Some((
            format!("Changing to {}\u{2026}", self.using.as_deref()?),
            false,
        ))
    }

    fn save(&mut self) -> Note {
        let name = self.name.as_ref()?.get(0).trim().to_string();
        if name.is_empty() {
            return Some(("It needs a name.".into(), true));
        }
        if self.list[..self.own].iter().any(|t| t.name == name) {
            return Some(("CrowShell has one of that name.".into(), true));
        }
        self.name = None;
        let r = Theme::now(&name).keep();
        self.refresh();
        Some(match r {
            Ok(()) => (format!("Saved as \u{201C}{name}\u{201D}"), false),
            Err(e) => (format!("Can't save it: {e}"), true),
        })
    }

    fn change(&mut self, f: impl FnOnce(&mut Settings)) -> Note {
        let mut s = Settings::load();
        f(&mut s);
        let r = s.save();
        self.settings = s;
        r.err().map(|e| (format!("Can't save it: {e}"), true))
    }

    fn use_accent(&mut self, color: Option<themes::Rgb>) -> Note {
        let note = self.change(|s| s.accent = color);
        crate::tell_dock();
        note
    }

    fn use_hex(&mut self) -> Note {
        let text = self.hex.as_ref()?.get(0);
        let Some(c) = crow_config::parse_color(text) else {
            return Some(("A color is six digits: #2E8BDE".into(), true));
        };
        self.hex = None;
        self.use_accent(Some(c))
    }

    fn accent_group(&self) -> Group {
        let now = self.settings.accent;
        let color = |(r, g, b): themes::Rgb| Color::rgba(r, g, b, 1.0);
        let blue = crow_render::accent::DEFAULT;
        let mut spots = vec![spot(color(blue), now.is_none(), ACCENTS)];
        spots.extend(
            SPOTS
                .iter()
                .enumerate()
                .map(|(i, c)| spot(color(*c), now == Some(*c), ACCENTS + 1 + i)),
        );
        if let Some(c) = now.filter(|c| !SPOTS.contains(c)) {
            spots.push(spot(color(c), true, ACCENT_OWN));
        }
        spots.push(button("As Windows", ACCENTS + SPOTS.len() + 1));
        spots.push(choice("Own\u{2026}", self.hex.is_some(), ACCENT_OWN));
        let row = Row::new('\u{E771}', "Accent color", "In all of CrowShell");
        let mut rows = vec![row.with(spots)];
        if let Some(f) = &self.hex {
            let field = f.field(0, "#2E8BDE", HEX, 140.0);
            let row = Row::new(
                '\u{E790}',
                "Another color",
                "Red, green and blue as six digits",
            );
            rows.push(row.field(field).with(vec![primary("Use", HEX_USE)]));
        }
        Group::new("", rows)
    }

    /// A button of one of the user's themes.
    fn own_button(&mut self, i: usize, what: usize, id: usize, win: Win) -> Note {
        let t = self.list.get(self.own + i)?.clone();
        match what {
            EXPORT => {
                let picker = Picker {
                    what: Pick::Save,
                    title: "Give the theme away".into(),
                    filters: vec![("Themes".into(), format!("*.{EXTENSION}"))],
                    name: format!("{}.{EXTENSION}", t.name),
                    ..Default::default()
                };
                self.worker.then(move |r| {
                    let Ok(files) = filesapp::pick(&picker) else {
                        return;
                    };
                    let Some(f) = files.first() else { return };
                    r.send(Found::Taken(Some(match t.export(f) {
                        Ok(()) => (format!("Written to {}", f.display()), false),
                        Err(e) => (format!("Can't write it: {e}"), true),
                    })));
                });
                None
            }
            _ => {
                if !self.armed.click(id, win) {
                    return None;
                }
                let r = t.file.as_ref().map(std::fs::remove_file);
                self.refresh();
                r?.err().map(|e| (format!("Can't delete it: {e}"), true))
            }
        }
    }
}

impl Source for ThemesPage {
    fn refresh(&mut self) {
        self.list = themes::own();
        self.own = self.list.len();
        self.list.extend(themes::users());
        self.before = themes::before();
        self.settings = Settings::load();
    }

    fn woke(&mut self) -> Note {
        let mut note = None;
        for f in self.worker.take() {
            match f {
                Found::Drawn => {}
                Found::Done(n) => {
                    self.using = None;
                    self.refresh();
                    note = n;
                }
                Found::Taken(n) => {
                    self.refresh();
                    note = n;
                }
            }
        }
        note
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut rows = Vec::new();
        if let Some(b) = &self.before {
            let title = match (b.name.as_str(), self.settings.theme.as_str()) {
                (themes::UNNAMED, "") => "As it was".to_string(),
                (themes::UNNAMED, now) => format!("As it was before {now}"),
                (name, _) => format!("Back to {name}, as it was"),
            };
            let sub = "Wallpaper, colors, glass, sounds and screen saver";
            let row = Row::new('\u{E7A7}', title, sub);
            rows.push(row.with(vec![button("Undo", UNDO)]));
        }
        let save = Row::new(
            '\u{E74E}',
            "Save as a theme",
            "Keeps how everything looks and sounds now",
        );
        rows.push(save.with(vec![
            choice("Save as\u{2026}", self.name.is_some(), NAME_IT),
            button("Open a theme\u{2026}", IMPORT),
        ]));
        if let Some(f) = &self.name {
            let row = Row::new('\u{E8AC}', "What is it called?", "");
            let field = f.field(0, "Name", NAME, 220.0);
            let buttons = vec![primary("Save", SAVE), button("Cancel", NOT)];
            rows.push(row.field(field).with(buttons));
        }
        let mut out = vec![Group::new("", rows), self.accent_group()];

        let own = self.list[self.own..].iter().enumerate();
        let own: Vec<Row> = own
            .map(|(i, t)| {
                let id = OWN + 10 * i;
                let file = t.file.as_ref();
                let file = file.map_or(String::new(), |f| f.display().to_string());
                Row::new('\u{E790}', &t.name, file).with(vec![
                    button("Give away\u{2026}", id + EXPORT),
                    self.armed.button("Delete", id + DELETE),
                ])
            })
            .collect();
        if !own.is_empty() {
            out.push(Group::new("Your themes", own));
        }
        let s = &self.settings;
        out.push(Group::new(
            "What a theme changes",
            vec![
                Row::new('\u{E767}', "Sounds", "").switched(s.theme_sounds, SOUNDS),
                Row::new('\u{E708}', "Screen saver", "").switched(s.theme_saver, SAVER),
                Row::new('\u{E8B0}', "Mouse pointers", "").switched(s.theme_pointers, POINTERS),
            ],
        ));
        out
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            UNDO => {
                let t = self.before.clone()?;
                self.start(t)
            }
            NAME_IT => {
                self.name = match self.name.take() {
                    Some(_) => None,
                    None => Some(Form {
                        focus: Some(0),
                        ..Default::default()
                    }),
                };
                None
            }
            SAVE => self.save(),
            NOT => {
                self.name = None;
                None
            }
            NAME => {
                if let Some(f) = &mut self.name {
                    f.focus = Some(0);
                }
                None
            }
            IMPORT => {
                let picker = Picker {
                    what: Pick::File,
                    title: "Open a theme".into(),
                    filters: vec![(
                        "Themes".into(),
                        format!("*.{EXTENSION};*.theme;*.themepack;*.deskthemepack"),
                    )],
                    ..Default::default()
                };
                self.worker.then(move |r| {
                    let Ok(files) = filesapp::pick(&picker) else {
                        return;
                    };
                    let Some(f) = files.first() else { return };
                    r.send(Found::Taken(Some(match Theme::import(f) {
                        Ok(t) => (format!("{} is one of your themes now", t.name), false),
                        Err(e) => (format!("Can't open it: {e}"), true),
                    })));
                });
                None
            }
            SOUNDS => self.change(|s| s.theme_sounds = !s.theme_sounds),
            SAVER => self.change(|s| s.theme_saver = !s.theme_saver),
            POINTERS => self.change(|s| s.theme_pointers = !s.theme_pointers),
            ACCENT_OWN => {
                self.hex = match self.hex.take() {
                    Some(_) => None,
                    None => {
                        let mut f = Form::<1> {
                            focus: Some(0),
                            ..Default::default()
                        };
                        if let Some((r, g, b)) = self.settings.accent {
                            f.pasted(&format!("#{r:02X}{g:02X}{b:02X}"));
                        }
                        Some(f)
                    }
                };
                None
            }
            HEX => {
                if let Some(f) = &mut self.hex {
                    f.focus = Some(0);
                }
                None
            }
            HEX_USE => self.use_hex(),
            id if (ACCENTS..ACCENTS + SPOTS.len() + 2).contains(&id) => {
                let color = match id - ACCENTS {
                    0 => None,
                    n if n <= SPOTS.len() => Some(SPOTS[n - 1]),
                    _ => Some(crow_win32::personalize::theme().accent?),
                };
                self.use_accent(color)
            }
            id if id >= OWN => self.own_button((id - OWN) / 10, (id - OWN) % 10, id, win),
            _ => None,
        }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        if let Some(f) = &mut self.hex {
            return match f.typed(c) {
                Typed::Nothing => None,
                Typed::Changed => Some(None),
                Typed::Done => Some(self.use_hex()),
                Typed::Left => {
                    self.hex = None;
                    Some(None)
                }
            };
        }
        match self.name.as_mut()?.typed(c) {
            Typed::Done => Some(self.save()),
            Typed::Left => {
                self.name = None;
                Some(None)
            }
            _ => Some(None),
        }
    }

    fn pasted(&mut self, text: &str) {
        if let Some(f) = &mut self.hex {
            f.pasted(text);
        } else if let Some(f) = &mut self.name {
            f.pasted(text);
        }
    }
}

impl Tiled for ThemesPage {
    fn tiles(&mut self) -> Vec<Tile> {
        let now = self.using.as_ref().unwrap_or(&self.settings.theme);
        let tile = |t: &Theme| Tile {
            label: t.name.clone(),
            picture: match &t.wall {
                Wall::Keep => None,
                Wall::Art(a) => picture(a),
                Wall::File(f) => Some(f.into()),
            },
            on: t.name == *now,
            back: matches!(t.wall, Wall::Keep).then_some(Color::rgba(40, 45, 58, 1.0)),
            ..Default::default()
        };
        self.list.iter().map(tile).collect()
    }

    fn chosen(&mut self, i: usize, _: Win) -> Note {
        let t = self.list.get(i)?.clone();
        self.start(t)
    }

    /// A window, and the dock below it, as the theme makes them.
    fn over(&self, i: usize, c: &mut Canvas<'_>, r: Rect) {
        let Some(t) = self.list.get(i) else { return };
        let k = r.w / 220.0;
        let color = |(r, g, b): (u8, u8, u8), a: f32| Color::rgba(r, g, b, a);
        let accent = t
            .accent
            .map_or(Color::rgba(10, 132, 255, 1.0), |a| color(a, 1.0));
        let tint = |part: u8| match t.glass {
            Some(g) => {
                let a = 0.22 + 0.66 * f32::from(part) / 100.0;
                color(g.color.unwrap_or((40, 44, 54)), a)
            }
            None => Color::rgba(28, 28, 33, 0.96),
        };
        let (window, dock) = match t.glass {
            Some(g) => (tint(g.window_tint), tint(g.tint)),
            None => (tint(0), tint(0)),
        };
        let shine = t.glass.map_or(0.0, |g| f32::from(g.shine) / 100.0);
        let light = |a: f32| Color::rgba(255, 255, 255, a);
        // The window.
        let w = Rect::new(r.x + 34.0 * k, r.y + 20.0 * k, 118.0 * k, 68.0 * k);
        c.shadow(w, 6.0 * k, 3.0 * k, 10.0 * k, Color::rgba(0, 0, 0, 0.35));
        c.fill_round_rect(w, 6.0 * k, window);
        let top = Rect::new(w.x, w.y, w.w, 18.0 * k);
        c.fill_round_rect_vgradient(top, 6.0 * k, light(0.34 * shine), light(0.0));
        c.stroke_round_rect(w.inset(0.5, 0.5), 5.5 * k, light(0.14 + 0.2 * shine), 1.0);
        let bar = |x: f32, y: f32, len: f32, a: f32| {
            (
                Rect::new(w.x + x * k, w.y + y * k, len * k, 4.0 * k),
                light(a),
            )
        };
        for (line, color) in [
            bar(9.0, 8.0, 34.0, 0.75),
            bar(40.0, 24.0, 66.0, 0.45),
            bar(40.0, 33.0, 52.0, 0.28),
            bar(40.0, 42.0, 60.0, 0.28),
            bar(9.0, 24.0, 22.0, 0.45),
            bar(9.0, 33.0, 22.0, 0.28),
        ] {
            c.fill_round_rect(line, 2.0 * k, color);
        }
        let press = Rect::new(w.x + 78.0 * k, w.y + 52.0 * k, 30.0 * k, 9.0 * k);
        c.fill_round_rect(press, 3.0 * k, accent);
        for (n, a) in [(0.0, 0.5), (1.0, 0.5), (2.0, 0.8)] {
            let x = w.right() - (26.0 - n * 9.0) * k;
            c.fill_ellipse(x, w.y + 9.0 * k, 2.2 * k, 2.2 * k, light(a));
        }
        // The dock.
        let d = Rect::new(
            r.x + r.w / 2.0 - 58.0 * k,
            r.bottom() - 22.0 * k,
            116.0 * k,
            16.0 * k,
        );
        c.fill_round_rect(d, 6.0 * k, dock);
        c.stroke_round_rect(d.inset(0.5, 0.5), 5.5 * k, light(0.12 + 0.2 * shine), 1.0);
        for n in 0..6 {
            let x = d.x + (6.0 + n as f32 * 13.0) * k;
            let tile = Rect::new(x, d.y + 3.5 * k, 9.0 * k, 9.0 * k);
            let color = if n == 0 { accent } else { light(0.32) };
            c.fill_round_rect(tile, 2.5 * k, color);
        }
        let time = Rect::new(d.right() - 26.0 * k, d.y + 6.0 * k, 20.0 * k, 4.0 * k);
        c.fill_round_rect(time, 2.0 * k, light(0.6));
    }
}
