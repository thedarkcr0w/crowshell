//! Settings > Mouse pointers: CrowShell's own sets (`pointer_art.rs`), Windows' and the
//! user's schemes, the pointer for each purpose, and how pointers behave.

use std::path::PathBuf;

use crow_config::Settings;
use crow_render::{Canvas, Color, Rect, Renderer};
use crow_win32::Win;
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::pointers::{self, Files, Habits, ROLES, Scheme};

use crate::page::{
    Act, Armed, Form, Group, Note, Row, Source, Typed, Worker, button, choice, primary,
};
use crate::pointer_art::{self, SIZES};
use crate::tiles::{Tile, Tiled, cache};

const NAME_IT: usize = 1;
const SAVE: usize = 2;
const NOT: usize = 3;
const NAME: usize = 4;
const DELETE: usize = 5;
const SHADOW: usize = 6;
const FIND: usize = 7;
const VANISH: usize = 8;
const SNAP: usize = 9;
const MOUSE: usize = 10;
const SIZE: usize = 100;
const TRAIL: usize = 200;
/// Purpose `i`'s buttons: `ROLE + 10 * i` plus one of these.
const ROLE: usize = 1000;
const BROWSE: usize = 0;
const PLAIN: usize = 1;

const TRAILS: [(&str, u32); 4] = [("None", 0), ("Short", 3), ("Medium", 5), ("Long", 7)];

/// What tiles show of a scheme.
const SHOWN: [usize; 4] = [0, 14, 3, 12];

enum Found {
    File(usize, String),
    Failed(String),
}

/// What a tile stands for.
enum Set {
    Ours(usize),
    Scheme(Box<Scheme>),
}

pub struct PointersPage {
    renderer: Renderer,
    accent: Color,
    sets: Vec<Set>,
    now: (String, Files),
    habits: Habits,
    /// One of [`SIZES`], for CrowShell's own.
    size: usize,
    name: Option<Form<1>>,
    armed: Armed,
    worker: Worker<Found>,
}

impl PointersPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> Self {
        let mut p = Self {
            renderer: r.clone(),
            accent: Color::rgba(10, 132, 255, 1.0),
            sets: Vec::new(),
            now: Default::default(),
            habits: Habits::default(),
            size: 0,
            name: None,
            armed: Armed::default(),
            worker: Worker::new(win),
        };
        p.refresh();
        // The size they were made in is in the name of their folder.
        if p.ours().is_some() {
            p.size = pointer_art::size_of(&p.now.1).unwrap_or(0);
        }
        p
    }

    fn name_of(&self, s: &Set) -> String {
        match s {
            Set::Ours(i) => pointer_art::sets(self.accent)[*i].0.into(),
            Set::Scheme(s) => s.name.clone(),
        }
    }

    /// Which of CrowShell's own is used now.
    fn ours(&self) -> Option<usize> {
        let sets = pointer_art::sets(self.accent);
        sets.iter().position(|(n, _)| *n == self.now.0)
    }

    /// Makes one of CrowShell's own and uses it.
    fn use_ours(&mut self, i: usize) -> Note {
        let name = pointer_art::sets(self.accent)[i].0;
        let done = pointer_art::choose(&self.renderer, name, self.size, self.accent);
        self.refresh();
        done.err().and_then(|e| failed(&e))
    }

    /// A picture of a scheme's pointers, made from its files.
    fn strip(&self, s: &Scheme) -> Option<PathBuf> {
        let plain: String = s.name.chars().filter(|c| c.is_alphanumeric()).collect();
        // Another scheme of the same name looks different.
        let sum = s.files.iter().flat_map(|f| f.bytes());
        let sum = sum.fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b.into()));
        let f = cache()?.join(format!("pointers-{plain}-{sum:x}.png"));
        if f.is_file() {
            return Some(f);
        }
        std::fs::create_dir_all(f.parent()?).ok()?;
        const PX: u32 = 48;
        let images: Vec<_> = SHOWN
            .iter()
            .filter_map(|i| pointers::load(&s.files[*i], PX as i32))
            .filter_map(|icon| self.renderer.image_from_icon(&icon).ok())
            .collect();
        if images.is_empty() {
            return None;
        }
        let w = images.len() as u32 * (PX + 16) - 16;
        let pixels = self.renderer.pixels(w, PX, 96, |c| {
            for (i, img) in images.iter().enumerate() {
                let x = i as f32 * (PX + 16) as f32;
                c.image(img, Rect::new(x, 0.0, PX as f32, PX as f32), 1.0);
            }
        });
        let f_text = f.to_string_lossy().into_owned();
        self.renderer.save(&pixels.ok()?, &f_text).ok()?;
        Some(f)
    }

    fn save(&mut self) -> Note {
        let name = self.name.as_ref()?.get(0).trim().replace(',', "");
        if name.is_empty() {
            return Some(("It needs a name.".into(), true));
        }
        self.name = None;
        let files = self.now.1.clone();
        let r = pointers::user()
            .save(&name, &files)
            .and_then(|()| pointers::choose(&name, &files, true));
        self.refresh();
        match r {
            Ok(()) => Some((format!("Saved as \u{201C}{name}\u{201D}"), false)),
            Err(e) => failed(&e),
        }
    }

    fn behave(&mut self, f: impl FnOnce(&mut Habits)) -> Note {
        let mut h = pointers::habits();
        f(&mut h);
        let r = pointers::set_habits(h);
        self.refresh();
        r.err().and_then(|e| failed(&e))
    }

    fn pick(&mut self, role: usize) {
        let picker = Picker {
            what: Pick::File,
            title: format!("Pointer: {}", ROLES[role].1),
            start: Some(crow_win32::startup::expand_env(r"%SystemRoot%\Cursors").into()),
            filters: vec![("Pointers".into(), "*.cur;*.ani".into())],
            ..Default::default()
        };
        self.worker.then(move |r| match filesapp::pick(&picker) {
            Ok(f) => {
                if let Some(f) = f.first() {
                    r.send(Found::File(role, f.to_string_lossy().into_owned()));
                }
            }
            Err(e) => r.send(Found::Failed(format!("Can't choose a file: {e}"))),
        });
    }

    /// The user's scheme that is used now.
    fn own(&self) -> Option<&Scheme> {
        self.sets.iter().find_map(|s| match s {
            Set::Scheme(s) if s.own && s.name == self.now.0 => Some(&**s),
            _ => None,
        })
    }
}

fn failed(e: &crow_win32::Error) -> Note {
    Some((format!("Can't change it: {}", e.message()), true))
}

impl Source for PointersPage {
    fn refresh(&mut self) {
        let s = Settings::load();
        if let Some((r, g, b)) = s.accent {
            self.accent = Color::rgba(r, g, b, 1.0);
        }
        self.now = pointers::user().now();
        self.habits = pointers::habits();
        self.sets = (0..3).map(Set::Ours).collect();
        let schemes = pointers::user().schemes().into_iter();
        self.sets.extend(
            schemes
                .filter(|s| !s.name.starts_with("CrowShell "))
                .map(|s| Set::Scheme(Box::new(s))),
        );
    }

    fn woke(&mut self) -> Note {
        let mut note = None;
        for f in self.worker.take() {
            match f {
                Found::File(role, f) => {
                    let r = pointers::set(role, &f);
                    self.refresh();
                    note = r.err().and_then(|e| failed(&e));
                }
                Found::Failed(e) => note = Some((e, true)),
            }
        }
        note
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut first = Vec::new();
        let mut buttons = vec![choice("Save as\u{2026}", self.name.is_some(), NAME_IT)];
        if self.own().is_some() {
            buttons.push(self.armed.button("Delete", DELETE));
        }
        let name = match self.now.0.as_str() {
            "" => "Windows\u{2019} own",
            n => n,
        };
        first.push(Row::new('\u{E8B0}', name, "The pointers now").with(buttons));
        if let Some(f) = &self.name {
            let row = Row::new('\u{E74E}', "Save these pointers as a scheme", "");
            let field = f.field(0, "Name", NAME, 220.0);
            let buttons = vec![primary("Save", SAVE), button("Cancel", NOT)];
            first.push(row.field(field).with(buttons));
        }
        if self.ours().is_some() {
            let sizes = SIZES.iter().enumerate();
            let sizes = sizes.map(|(i, (l, _))| choice(*l, self.size == i, SIZE + i));
            let row = Row::new('\u{E740}', "Size", "Of CrowShell\u{2019}s own pointers");
            first.push(row.with(sizes.collect()));
        }
        let h = self.habits;
        let trails = TRAILS.iter().enumerate();
        let trails = trails.map(|(i, (l, n))| choice(*l, h.trail == *n, TRAIL + i));
        let habits = vec![
            Row::new('\u{E7C5}', "Shadow", "Under the pointer").switched(h.shadow, SHADOW),
            Row::new('\u{E81C}', "Trail", "Pictures that follow it").with(trails.collect()),
            Row::new(
                '\u{E721}',
                "Show where it is",
                "Circles around it when Ctrl is pressed and let go",
            )
            .switched(h.find, FIND),
            Row::new('\u{E765}', "Hide it while typing", "").switched(h.vanish, VANISH),
            Row::new(
                '\u{E8FB}',
                "Go to the button",
                "In dialogs it moves to the button Enter would press",
            )
            .switched(h.snap, SNAP),
            Row::new('\u{E962}', "Speed and buttons", "")
                .with(vec![button("Mouse & keyboard", MOUSE)]),
        ];
        let roles = ROLES.iter().zip(&self.now.1).enumerate();
        let roles = roles.map(|(i, ((_, title), file))| {
            let id = ROLE + 10 * i;
            let sub = match file.rsplit('\\').next() {
                Some(f) if !f.is_empty() => f,
                _ => "Windows\u{2019} plain one",
            };
            let mut buttons = vec![button("Browse\u{2026}", id + BROWSE)];
            if !file.is_empty() {
                buttons.push(button("Plain", id + PLAIN));
            }
            let there = Some(file.clone()).filter(|f| std::path::Path::new(f).is_file());
            Row::new('\u{E8B0}', *title, sub).icon(there).with(buttons)
        });
        vec![
            Group::new("", first),
            Group::new("How it behaves", habits),
            Group::new("For each purpose", roles.collect()),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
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
            DELETE => {
                if !self.armed.click(id, win) {
                    return None;
                }
                let r = pointers::user().delete(&self.now.0);
                self.refresh();
                r.err().and_then(|e| failed(&e))
            }
            SHADOW => self.behave(|h| h.shadow = !h.shadow),
            FIND => self.behave(|h| h.find = !h.find),
            VANISH => self.behave(|h| h.vanish = !h.vanish),
            SNAP => self.behave(|h| h.snap = !h.snap),
            MOUSE => Act::Go(crate::SEC_INPUT).run(win),
            id if id >= ROLE => {
                let (role, what) = ((id - ROLE) / 10, (id - ROLE) % 10);
                if what == BROWSE {
                    self.pick(role);
                    return None;
                }
                let r = pointers::set(role, "");
                self.refresh();
                r.err().and_then(|e| failed(&e))
            }
            id if id >= TRAIL => {
                let n = TRAILS.get(id - TRAIL)?.1;
                self.behave(|h| h.trail = n)
            }
            id if id >= SIZE => {
                self.size = (id - SIZE).min(SIZES.len() - 1);
                let i = self.ours()?;
                self.use_ours(i)
            }
            _ => None,
        }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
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
        if let Some(f) = &mut self.name {
            f.pasted(text);
        }
    }
}

impl Tiled for PointersPage {
    fn shape(&self) -> f32 {
        2.3
    }

    fn whole(&self) -> bool {
        true
    }

    fn tiles(&mut self) -> Vec<Tile> {
        let tile = |s: &Set| {
            let name = self.name_of(s);
            let used = match s {
                // Windows names no scheme until one is chosen.
                Set::Scheme(s) if self.now.0.is_empty() => {
                    let (a, b) = (s.files.iter(), self.now.1.iter());
                    a.zip(b).take(15).all(|(a, b)| a.eq_ignore_ascii_case(b))
                }
                _ => name == self.now.0,
            };
            // Windows itself has a ")" too many in one.
            let name = match name.contains('(') {
                false => name.trim_end_matches(')').to_string(),
                true => name,
            };
            Tile {
                on: used,
                label: name,
                picture: match s {
                    Set::Ours(_) => None,
                    Set::Scheme(s) => self.strip(s),
                },
                // Dark and light pointers are both seen on it.
                back: Some(Color::rgba(86, 98, 116, 1.0)),
                ..Default::default()
            }
        };
        self.sets.iter().map(tile).collect()
    }

    fn chosen(&mut self, i: usize, _: Win) -> Note {
        let r = match self.sets.get(i)? {
            Set::Ours(i) => {
                let i = *i;
                return self.use_ours(i);
            }
            Set::Scheme(s) => pointers::choose(&s.name, &s.files, s.own),
        };
        self.refresh();
        r.err().and_then(|e| failed(&e))
    }

    fn over(&self, i: usize, c: &mut Canvas<'_>, r: Rect) {
        let Some(Set::Ours(n)) = self.sets.get(i) else {
            return;
        };
        let paint = pointer_art::sets(self.accent)[*n].1;
        let size = (r.h * 0.5).min(46.0);
        let gap = r.w / 4.6;
        let y = r.y + r.h / 2.0;
        for (k, (role, from_tip)) in [
            ("Arrow", (-0.30, -0.45)),
            ("Hand", (-0.10, -0.45)),
            ("Wait", (0.0, 0.0)),
            ("SizeAll", (0.0, 0.0f32)),
        ]
        .into_iter()
        .enumerate()
        {
            let x = r.x + r.w / 2.0 + (k as f32 - 1.5) * gap;
            let at = (x + from_tip.0 * size, y + from_tip.1 * size);
            pointer_art::draw(c, role, at, size, &paint, 0.1);
        }
    }
}
