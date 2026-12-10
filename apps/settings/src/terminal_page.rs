//! Settings > Terminal: how CrowShell's Terminal looks, what it does, the programs it runs and
//! its colors (`crow_config::terminal`). Saved at once; open Terminals are told and change.
//! And whether console programs that other programs start open in it
//! (`crow_win32::handoff`), which Default apps shows, too.

use crow_config::terminal::{
    Bell, Cursor, Handed, Profile, Rgb, RightClick, Scheme, Terminal, color, color_text,
};
use crow_render::{Color, Renderer};
use crow_win32::Win;
use crow_win32::handoff::{self, Chosen};
use crow_win32::installed::{self, Shell};

use crate::page::{
    Armed, Form, Group, Note, Row, Slider, Source, Typed, Worker, button, choice, primary, spot,
};

const CONSOLES: usize = 1;
const FONT: usize = 2;
const LIGATURES: usize = 3;
const SCHEME: usize = 4;
const BLINK: usize = 5;
const START: usize = 6;
const COPY: usize = 7;
const ASK: usize = 8;
const RESTORE: usize = 9;
const CLOSE: usize = 10;
const QUAKE: usize = 11;
const MARKS: usize = 12;
const SIZE: usize = 13;
const SOLID: usize = 14;
const EDIT: usize = 15;
const DELETE: usize = 16;
const SET: usize = 17;
const ADD: usize = 18;
const SAVE: usize = 19;
const REMOVE: usize = 20;
const ADMIN: usize = 21;
const SHOWN: usize = 22;
const HANDED: usize = 30;
const CURSOR: usize = 34;
const RIGHT: usize = 40;
const BELL: usize = 44;
const KEPT: usize = 48;
/// Text box `i`.
const FIELD: usize = 60;
/// Color `i` of a scheme: its 16, text, background, cursor.
const SPOT: usize = 100;
/// The color of a program's tabs; the first is none.
const TAB: usize = 130;
/// A program's row.
const OPEN: usize = 200;
const PICK_FONT: usize = 1000;
const PICK_SCHEME: usize = 2000;
const PICK_START: usize = 3000;
/// The colors of one program; the first is "as the others".
const PICK_OWN: usize = 4000;

/// Text boxes.
const NAME: usize = 0;
const COMMAND: usize = 1;
const FOLDER: usize = 2;
const OWN_FONT: usize = 3;
const OWN_SIZE: usize = 4;
const HEX: usize = 5;

const LINES: [(u32, &str); 4] = [
    (1_000, "1,000"),
    (10_000, "10,000"),
    (100_000, "100,000"),
    (1_000_000, "1,000,000"),
];

/// The colors of tabs, as in Terminal's own menu.
const TAB_COLORS: [Rgb; 8] = [
    (255, 95, 87),
    (255, 159, 64),
    (255, 214, 10),
    (48, 209, 88),
    (64, 200, 224),
    (10, 132, 255),
    (191, 90, 242),
    (142, 142, 147),
];

// --- Console programs of others -----------------------------------------------------------------

/// The switch that has console programs open in Terminal.
pub struct Consoles {
    on: bool,
    /// Only those that CrowShell starts.
    partly: bool,
    chosen: Chosen,
    worker: Worker<Result<(), String>>,
    /// What was asked for.
    wanted: Option<bool>,
}

impl Consoles {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            on: handoff::is_on() || handoff::is_partly_on(),
            partly: handoff::is_partly_on(),
            chosen: handoff::chosen(),
            worker: Worker::new(win),
            wanted: None,
        }
    }

    pub fn refresh(&mut self) {
        self.partly = handoff::is_partly_on();
        (self.on, self.chosen) = (handoff::is_on() || self.partly, handoff::chosen());
    }

    pub fn busy(&self) -> bool {
        self.worker.busy()
    }

    pub fn woke(&mut self) -> Note {
        let mut note = None;
        for r in self.worker.take() {
            let wanted = self.wanted.take();
            self.refresh();
            note = Some(match (r, wanted) {
                (Err(e), _) if handoff::is_partly_on() => (
                    format!("Only what CrowShell starts itself opens there: {e}."),
                    true,
                ),
                (Err(e), _) => (format!("It stays as it was: {e}."), true),
                (Ok(()), Some(true)) => (
                    "Console programs open in CrowShell's Terminal from now on.".into(),
                    false,
                ),
                (Ok(()), _) => ("Console programs open where they did before.".into(), false),
            });
        }
        note
    }

    pub fn switch(&mut self) -> Note {
        if self.worker.busy() {
            return None;
        }
        let on = !self.on;
        self.wanted = Some(on);
        self.worker.then(move |r| {
            r.send(match on {
                true => handoff::turn_on(),
                false => handoff::turn_off().map_err(|e| e.message()),
            });
        });
        None
    }

    pub fn row(&self, id: usize) -> Row {
        let sub = match self.wanted {
            Some(true) => "Asking Windows to start it\u{2026}",
            _ => "Those that other programs start: a .bat, an installer, cmd from anywhere",
        };
        let now = match self.chosen {
            _ if self.partly => {
                "Only those that Files, the launcher and the Run window start: Windows can't \
                 hand over the others"
                    .into()
            }
            _ if self.on => "Turning it off puts back what was there".into(),
            Chosen::Ours => "Windows looks for Terminal where it isn't any more".to_string(),
            c => {
                let what = match c {
                    Chosen::Console => "Windows' console window",
                    Chosen::Other => "another terminal",
                    _ => "Windows Terminal, or Windows' console window",
                };
                format!("Now they open in {what}. Windows' own setting, for your account")
            }
        };
        Row::new(
            '\u{E756}',
            "Open console programs in CrowShell's Terminal",
            sub,
        )
        .detail(now)
        .switched(self.wanted.unwrap_or(self.on), id)
    }
}

// --- The page -----------------------------------------------------------------------------------

/// The list that is open.
#[derive(Clone, PartialEq)]
enum Open {
    None,
    Fonts,
    Schemes,
    /// Making a scheme of one's own: the color that is chosen.
    Colors(usize),
    Start,
    /// A program: which of the list, or a new one.
    Program(Option<usize>),
}

/// A program in the list.
struct Program {
    glyph: char,
    name: String,
    command: String,
    /// What the user made of it.
    mine: Option<Profile>,
    /// Found on this PC, not the user's own.
    found: bool,
}

pub struct TerminalPage {
    cfg: Terminal,
    fonts: Vec<String>,
    shells: Vec<Shell>,
    consoles: Consoles,
    open: Open,
    form: Form<6>,
    /// The program that is being changed.
    edited: Profile,
    armed: Armed,
}

fn rgb(c: Rgb) -> Color {
    Color::rgba(c.0, c.1, c.2, 1.0)
}

impl TerminalPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> Self {
        let mut p = Self {
            cfg: Terminal::load(),
            fonts: r.mono_families().unwrap_or_default(),
            shells: installed::shells(),
            consoles: Consoles::new(win),
            open: Open::None,
            form: Form::default(),
            edited: Profile::default(),
            armed: Armed::default(),
        };
        // What a snapshot shows.
        match std::env::var("CROWSHELL_SNAPSHOT_TERMINAL").as_deref() {
            Ok("program") => p.edit(Some(0)),
            Ok("schemes") => p.open = Open::Schemes,
            Ok("fonts") => p.open = Open::Fonts,
            Ok("colors") => p.open = Open::Colors(1),
            _ => {}
        }
        p
    }

    fn save(&self) -> Note {
        match self.cfg.save() {
            Ok(()) => {
                crate::tell_dock();
                None
            }
            Err(e) => Some((format!("Not saved: {e}"), true)),
        }
    }

    fn programs(&self) -> Vec<Program> {
        let mine = |name: &str| self.cfg.profiles.iter().find(|p| p.name == name).cloned();
        let glyph = |k| match k {
            installed::ShellKind::PowerShell => '\u{E943}',
            installed::ShellKind::Prompt => '\u{E756}',
            installed::ShellKind::Linux => '\u{E7C3}',
        };
        let mut v: Vec<Program> = self
            .shells
            .iter()
            .map(|s| {
                let m = mine(&s.name);
                let command = m.as_ref().map(|m| m.command.clone());
                Program {
                    glyph: m.as_ref().and_then(|m| m.glyph).unwrap_or(glyph(s.kind)),
                    name: s.name.clone(),
                    command: command
                        .filter(|c| !c.is_empty())
                        .unwrap_or_else(|| s.command.clone()),
                    mine: m,
                    found: true,
                }
            })
            .collect();
        for p in &self.cfg.profiles {
            if !p.command.is_empty() && v.iter().all(|o| o.name != p.name) {
                v.push(Program {
                    glyph: p.glyph.unwrap_or('\u{E756}'),
                    name: p.name.clone(),
                    command: p.command.clone(),
                    mine: Some(p.clone()),
                    found: false,
                });
            }
        }
        v
    }

    fn scheme(&self) -> Scheme {
        self.cfg.scheme(&self.cfg.scheme)
    }

    /// The scheme in use is the user's own.
    fn own_scheme(&self) -> bool {
        self.cfg.schemes.iter().any(|s| s.name == self.cfg.scheme)
    }

    // --- Rows ---------------------------------------------------------------------------------

    fn look(&self) -> Vec<Row> {
        let c = &self.cfg;
        let label = |o: &Open| if self.open == *o { "Close" } else { "Change" };
        let font = match c.font.as_str() {
            "" => "Cascadia Mono",
            f => f,
        };
        let mut rows =
            vec![Row::new('\u{E8D2}', "Font", font).with(vec![button(label(&Open::Fonts), FONT)])];
        if self.open == Open::Fonts {
            let names = self.fonts.iter().enumerate();
            rows.extend(names.map(|(i, f)| Row::pick(f, f == font, PICK_FONT + i)));
        }
        let (least, most) = (
            f32::from(*Terminal::SIZES.start()),
            f32::from(*Terminal::SIZES.end()),
        );
        let part = (f32::from(c.size) - least) / (most - least);
        rows.push(
            Row::new(
                '\u{E8E9}',
                "Text size",
                "Ctrl and the wheel change it for one window",
            )
            .slider(Slider::new(part, c.size.to_string(), SIZE)),
        );
        rows.push(
            Row::new(
                '\u{E8E4}',
                "Ligatures",
                "Fonts that can draw => and != as one character do",
            )
            .switched(c.ligatures, LIGATURES),
        );
        let s = self.scheme();
        let colors = matches!(self.open, Open::Colors(_));
        let mut buttons = vec![button(label(&Open::Schemes), SCHEME)];
        buttons.push(match (colors, self.own_scheme()) {
            (true, _) => button("Done", EDIT),
            (_, true) => button("Edit", EDIT),
            _ => button("Make my own", EDIT),
        });
        rows.push(Row::new('\u{E790}', "Colors", s.name.clone()).with(buttons));
        if self.open == Open::Schemes {
            let all = c.all_schemes();
            rows.extend(
                all.iter()
                    .enumerate()
                    .map(|(i, o)| Row::pick(&o.name, o.name == s.name, PICK_SCHEME + i)),
            );
        }
        if let Open::Colors(at) = self.open {
            rows.extend(self.colors(&s, at));
        } else {
            let eight = |from: usize| (from..from + 8).map(|i| spot(rgb(s.ansi[i]), false, SCHEME));
            rows.push(Row::new(' ', "", "").with(eight(0).chain(eight(8)).collect()));
        }
        let solid = f32::from(c.solid) / 100.0;
        rows.push(
            Row::new(
                '\u{E81E}',
                "Background",
                "How much of what is behind the window it covers",
            )
            .slider(Slider::new(solid, format!("{} %", c.solid), SOLID)),
        );
        let cursors = Cursor::ALL.iter().enumerate().map(|(i, v)| {
            let label = match v {
                Cursor::Block => "Block",
                Cursor::Bar => "Bar",
                Cursor::Underline => "Underline",
                Cursor::Hollow => "Outline",
            };
            choice(label, c.cursor == *v, CURSOR + i)
        });
        rows.push(
            Row::new('\u{E8AC}', "Cursor", "Programs may ask for another one")
                .with(cursors.collect()),
        );
        rows.push(Row::new('\u{E7B3}', "Blinking cursor", "").switched(c.blink, BLINK));
        rows
    }

    /// The colors of the user's own scheme, one of which is being changed.
    fn colors(&self, s: &Scheme, at: usize) -> Vec<Row> {
        let eight = |from: usize| {
            let range = from..from + 8;
            range
                .map(|i| spot(rgb(s.ansi[i]), at == i, SPOT + i))
                .collect()
        };
        let others = [s.fg, s.bg, s.cursor];
        let others = others
            .iter()
            .enumerate()
            .map(|(i, c)| spot(rgb(*c), at == 16 + i, SPOT + 16 + i))
            .collect();
        let name = match at {
            0..16 => {
                let plain = [
                    "Black", "Red", "Green", "Yellow", "Blue", "Magenta", "Cyan", "White",
                ];
                match at {
                    0..8 => plain[at].to_string(),
                    _ => format!("Bright {}", plain[at - 8].to_lowercase()),
                }
            }
            16 => "Text".into(),
            17 => "Background".into(),
            _ => "Cursor".into(),
        };
        vec![
            Row::new('\u{E790}', "Plain colors", "Click one to change it").with(eight(0)),
            Row::new('\u{E790}', "Bright colors", "").with(eight(8)),
            Row::new('\u{E790}', "Text, background, cursor", "").with(others),
            Row::new(
                '\u{E70F}',
                name,
                "Red, green and blue in hexadecimal, like #0a84ff",
            )
            .field(self.form.field(HEX, "#rrggbb", FIELD + HEX, 120.0))
            .with(vec![primary("Set", SET)]),
            Row::new('\u{E74D}', "Delete these colors", "CrowShell's come back")
                .with(vec![self.armed.button("Delete", DELETE)]),
        ]
    }

    fn does(&self) -> Vec<Row> {
        let c = &self.cfg;
        let programs = self.programs();
        let start = programs.iter().find(|p| p.name == c.start);
        let start = start.or(programs.first()).map_or("", |p| p.name.as_str());
        let open = self.open == Open::Start;
        let mut rows = vec![
            Row::new('\u{E756}', "New windows and tabs start", start)
                .with(vec![button(if open { "Close" } else { "Change" }, START)]),
        ];
        if open {
            let all = programs.iter().enumerate();
            rows.extend(all.map(|(i, p)| Row::pick(&p.name, p.name == start, PICK_START + i)));
        }
        let right = RightClick::ALL.iter().enumerate().map(|(i, v)| {
            let label = match v {
                RightClick::CopyPaste => "Copy or paste",
                RightClick::Menu => "A menu",
            };
            choice(label, c.right_click == *v, RIGHT + i)
        });
        let bells = Bell::ALL.iter().enumerate().map(|(i, v)| {
            let label = match v {
                Bell::Nothing => "Nothing",
                Bell::Flash => "A flash",
                Bell::Sound => "A sound",
            };
            choice(label, c.bell == *v, BELL + i)
        });
        let kept = LINES
            .iter()
            .enumerate()
            .map(|(i, (n, label))| choice(*label, c.scrollback == *n, KEPT + i));
        rows.extend([
            Row::new(
                '\u{E81C}',
                "Open the tabs that were open",
                "And their panes, in the folders they were in",
            )
            .switched(c.restore, RESTORE),
            Row::new(
                '\u{E711}',
                "Close a tab when its program ends",
                "If it ends without an error",
            )
            .switched(c.close_on_exit, CLOSE),
            Row::new('\u{E8C8}', "Copy what is selected at once", "")
                .switched(c.copy_on_select, COPY),
            Row::new('\u{E8B0}', "The right mouse button", "").with(right.collect()),
            Row::new(
                '\u{E77F}',
                "Ask before pasting several lines",
                "Where each of them would run at once",
            )
            .switched(c.ask_paste, ASK),
            Row::new('\u{EA8F}', "A program that rings the bell gets", "").with(bells.collect()),
            Row::new('\u{E81C}', "Lines kept to scroll back to", "").with(kept.collect()),
            Row::new(
                '\u{E8AB}',
                "Slide down with Win and the key left of 1",
                "A terminal at the top of the screen, from anywhere (Win+` on a US keyboard)",
            )
            .switched(c.quake, QUAKE),
            Row::new(
                '\u{E718}',
                "Shells tell where they are",
                "So that new panes open in the same folder, and Ctrl+Alt+Up finds commands",
            )
            .switched(c.marks, MARKS),
        ]);
        rows
    }

    fn program_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (i, p) in self.programs().iter().enumerate() {
            let open = self.open == Open::Program(Some(i));
            let hidden = p.mine.as_ref().is_some_and(|m| m.hidden);
            let sub = match hidden {
                true => format!("Not in the menu \u{B7} {}", p.command),
                false => p.command.clone(),
            };
            let label = if open { "Close" } else { "Change" };
            rows.push(Row::new(p.glyph, p.name.clone(), sub).with(vec![button(label, OPEN + i)]));
            if open {
                rows.extend(self.edit_rows(p.found));
            }
        }
        let new = self.open == Open::Program(None);
        rows.push(
            Row::new(
                '\u{E710}',
                "Another program",
                "A shell, a script, a connection: any command",
            )
            .with(vec![button(if new { "Close" } else { "Add" }, ADD)]),
        );
        if new {
            rows.extend(self.edit_rows(false));
        }
        rows
    }

    fn edit_rows(&self, found: bool) -> Vec<Row> {
        let e = &self.edited;
        let field = |i: usize, hint: &str, w: f32| self.form.field(i, hint, FIELD + i, w);
        let mut rows = Vec::new();
        if !found {
            rows.push(Row::new('\u{E8AC}', "Name", "").field(field(NAME, "My shell", 300.0)));
        }
        rows.push(Row::new('\u{E756}', "Command", "").field(field(
            COMMAND,
            if found {
                "As it is found"
            } else {
                "ssh me@server"
            },
            300.0,
        )));
        rows.push(Row::new('\u{E8B7}', "Starts in", "").field(field(
            FOLDER,
            "Your own folder",
            300.0,
        )));
        rows.push(
            Row::new('\u{E8D2}', "Font", "Empty: as the others")
                .field(field(OWN_FONT, "Font", 180.0)),
        );
        rows.push(Row::new('\u{E8E9}', "Text size", "").field(field(
            OWN_SIZE,
            "As the others",
            120.0,
        )));
        let mut colors = vec![choice("None", e.color.is_none(), TAB)];
        colors.extend(
            TAB_COLORS
                .iter()
                .enumerate()
                .map(|(i, c)| spot(rgb(*c), e.color == Some(*c), TAB + 1 + i)),
        );
        rows.push(Row::new('\u{E790}', "Color of its tabs", "").with(colors));
        rows.push(Row::pick(
            "Colors as the others",
            e.scheme.is_empty(),
            PICK_OWN,
        ));
        for (i, s) in self.cfg.all_schemes().iter().enumerate() {
            rows.push(Row::pick(&s.name, s.name == e.scheme, PICK_OWN + 1 + i));
        }
        rows.push(
            Row::new('\u{E7EF}', "As an administrator", "In a window of its own")
                .switched(e.admin, ADMIN),
        );
        rows.push(Row::new('\u{E700}', "In the menu", "").switched(!e.hidden, SHOWN));
        let gone = if found { "As it was" } else { "Remove" };
        let there = self.cfg.profiles.iter().any(|p| p.name == e.name);
        let mut buttons = vec![primary("Save", SAVE)];
        if there {
            buttons.push(self.armed.button(gone, REMOVE));
        }
        rows.push(Row::new('\u{E74E}', "", "").with(buttons));
        rows
    }

    // --- Clicks -------------------------------------------------------------------------------

    /// Opens a list, or closes it.
    fn toggle(&mut self, o: Open) {
        self.open = if self.open == o { Open::None } else { o };
        self.form = Form::default();
    }

    fn edit(&mut self, which: Option<usize>) {
        let o = Open::Program(which);
        if self.open == o {
            self.open = Open::None;
            return;
        }
        let programs = self.programs();
        let p = which.and_then(|i| programs.get(i));
        let mine = p.and_then(|p| p.mine.clone());
        self.edited = mine.unwrap_or_else(|| Profile {
            name: p.map(|p| p.name.clone()).unwrap_or_default(),
            ..Default::default()
        });
        self.form = Form::default();
        let e = &self.edited;
        let texts = [
            (NAME, e.name.clone()),
            (COMMAND, e.command.clone()),
            (FOLDER, e.folder.clone()),
            (OWN_FONT, e.font.clone()),
            (OWN_SIZE, e.size.map(|s| s.to_string()).unwrap_or_default()),
        ];
        for (i, t) in texts {
            self.form.text[i].0 = t;
        }
        self.open = o;
    }

    fn save_program(&mut self) -> Note {
        let text = |i: usize| self.form.get(i).trim().to_string();
        let Open::Program(which) = self.open else {
            return None;
        };
        let found = which.is_some_and(|i| self.programs().get(i).is_some_and(|p| p.found));
        let mut p = self.edited.clone();
        let before = p.name.clone();
        if !found {
            p.name = text(NAME);
        }
        (p.command, p.folder, p.font) = (text(COMMAND), text(FOLDER), text(OWN_FONT));
        if p.name.is_empty() || (p.command.is_empty() && !found) {
            return Some(("It needs a name and a command".into(), true));
        }
        if p.name.contains(['[', ']']) {
            return Some(("A name can't have brackets in it".into(), true));
        }
        let taken = p.name != before && self.programs().iter().any(|o| o.name == p.name);
        if taken {
            return Some((
                format!("There is a \u{201C}{}\u{201D} already", p.name),
                true,
            ));
        }
        let size = text(OWN_SIZE);
        p.size = size.parse().ok().filter(|n| Terminal::SIZES.contains(n));
        if !size.is_empty() && p.size.is_none() {
            return Some(("The text size is a number from 8 to 32".into(), true));
        }
        match self.cfg.profiles.iter().position(|o| o.name == before) {
            Some(i) if !before.is_empty() => self.cfg.profiles[i] = p,
            _ => self.cfg.profiles.push(p),
        }
        self.open = Open::None;
        self.save()
    }

    /// The color that is being changed, of the user's own scheme.
    fn color_mut(&mut self) -> Option<&mut Rgb> {
        let Open::Colors(at) = self.open else {
            return None;
        };
        let name = self.cfg.scheme.clone();
        let s = self.cfg.schemes.iter_mut().find(|s| s.name == name)?;
        Some(match at {
            0..16 => &mut s.ansi[at],
            16 => &mut s.fg,
            17 => &mut s.bg,
            _ => &mut s.cursor,
        })
    }

    fn show_color(&mut self) {
        if let Some(c) = self.color_mut().map(|c| *c) {
            self.form.text[HEX].0 = color_text(c);
            self.form.focus = Some(HEX);
        }
    }

    fn set_color(&mut self) -> Note {
        let Some(new) = color(self.form.get(HEX)) else {
            return Some(("Six digits and letters up to F, like #0a84ff".into(), true));
        };
        *self.color_mut()? = new;
        self.save()
    }

    /// Goes on with the scheme in use as the user's own, or with that.
    fn edit_colors(&mut self) -> Note {
        if matches!(self.open, Open::Colors(_)) {
            self.open = Open::None;
            return None;
        }
        let mut note = None;
        if !self.own_scheme() {
            let mut s = self.scheme();
            let names: Vec<String> = self.cfg.all_schemes().into_iter().map(|s| s.name).collect();
            let mut name = "My colors".to_string();
            let mut n = 2;
            while names.contains(&name) {
                name = format!("My colors {n}");
                n += 1;
            }
            s.name = name.clone();
            self.cfg.schemes.push(s);
            self.cfg.scheme = name;
            note = self.save();
        }
        self.open = Open::Colors(0);
        self.show_color();
        note
    }
}

impl Source for TerminalPage {
    fn refresh(&mut self) {
        self.cfg = Terminal::load();
        self.shells = installed::shells();
        self.consoles.refresh();
    }

    fn woke(&mut self) -> Note {
        self.consoles.woke()
    }

    fn busy(&self) -> bool {
        self.consoles.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        let handed = Handed::ALL.iter().enumerate().map(|(i, v)| {
            let label = match v {
                Handed::Window => "A window",
                Handed::Tab => "A tab",
            };
            choice(label, self.cfg.handed == *v, HANDED + i)
        });
        vec![
            Group::new(
                "",
                vec![
                    self.consoles.row(CONSOLES),
                    Row::new(
                        '\u{E737}',
                        "Each of them opens",
                        "A tab of a Terminal that was started after this was chosen",
                    )
                    .with(handed.collect()),
                ],
            ),
            Group::new("How it looks", self.look()),
            Group::new("What it does", self.does()),
            Group::new("What runs in it", self.program_rows()),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        self.form.focus = (FIELD..FIELD + 6).contains(&id).then(|| id - FIELD);
        // Another window may have saved, too.
        if !matches!(self.open, Open::Colors(_) | Open::Program(_)) {
            self.cfg = Terminal::load();
        }
        let c = &mut self.cfg;
        let on = match id {
            LIGATURES => Some(&mut c.ligatures),
            BLINK => Some(&mut c.blink),
            COPY => Some(&mut c.copy_on_select),
            ASK => Some(&mut c.ask_paste),
            RESTORE => Some(&mut c.restore),
            CLOSE => Some(&mut c.close_on_exit),
            QUAKE => Some(&mut c.quake),
            MARKS => Some(&mut c.marks),
            _ => None,
        };
        if let Some(on) = on {
            *on = !*on;
            return self.save();
        }
        match id {
            CONSOLES => return self.consoles.switch(),
            FONT => self.toggle(Open::Fonts),
            SCHEME => self.toggle(Open::Schemes),
            START => self.toggle(Open::Start),
            EDIT => return self.edit_colors(),
            SET => return self.set_color(),
            DELETE => {
                if self.armed.click(DELETE, win) {
                    let name = std::mem::take(&mut self.cfg.scheme);
                    self.cfg.schemes.retain(|s| s.name != name);
                    self.open = Open::None;
                    return self.save();
                }
            }
            ADD => self.edit(None),
            SAVE => return self.save_program(),
            REMOVE => {
                if self.armed.click(REMOVE, win) {
                    let name = self.edited.name.clone();
                    self.cfg.profiles.retain(|p| p.name != name);
                    self.open = Open::None;
                    return self.save();
                }
            }
            ADMIN => self.edited.admin = !self.edited.admin,
            SHOWN => self.edited.hidden = !self.edited.hidden,
            _ => return self.pick(id),
        }
        None
    }

    fn slide(&mut self, id: usize, value: f32, done: bool) -> Note {
        match id {
            SIZE => {
                let (a, b) = (*Terminal::SIZES.start(), *Terminal::SIZES.end());
                self.cfg.size = a + (value * f32::from(b - a)).round() as u8;
            }
            SOLID => self.cfg.solid = (value * 100.0).round() as u8,
            _ => return None,
        }
        if done { self.save() } else { None }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Done => Some(match self.open {
                Open::Colors(_) => self.set_color(),
                _ => self.save_program(),
            }),
            _ => Some(None),
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}

impl TerminalPage {
    /// A click on one of several.
    fn pick(&mut self, id: usize) -> Note {
        match id {
            id if id >= PICK_OWN => {
                let all = self.cfg.all_schemes();
                let name = (id - PICK_OWN).checked_sub(1).and_then(|i| all.get(i));
                self.edited.scheme = name.map(|s| s.name.clone()).unwrap_or_default();
                return None;
            }
            id if id >= PICK_START => {
                self.cfg.start = self.programs().get(id - PICK_START)?.name.clone();
            }
            id if id >= PICK_SCHEME => {
                let s = self.cfg.all_schemes().get(id - PICK_SCHEME)?.name.clone();
                self.cfg.scheme = if s == Scheme::OWN { String::new() } else { s };
            }
            id if id >= PICK_FONT => {
                let f = self.fonts.get(id - PICK_FONT)?.clone();
                self.cfg.font = if f == "Cascadia Mono" {
                    String::new()
                } else {
                    f
                };
            }
            id if id >= OPEN => {
                self.edit(Some(id - OPEN));
                return None;
            }
            id if id >= TAB => {
                let c = (id - TAB).checked_sub(1).and_then(|i| TAB_COLORS.get(i));
                self.edited.color = c.copied();
                return None;
            }
            id if id >= SPOT => {
                self.open = Open::Colors(id - SPOT);
                self.show_color();
                return None;
            }
            id if id >= FIELD => return None,
            id if id >= KEPT => self.cfg.scrollback = LINES.get(id - KEPT)?.0,
            id if id >= BELL => self.cfg.bell = *Bell::ALL.get(id - BELL)?,
            id if id >= RIGHT => self.cfg.right_click = *RightClick::ALL.get(id - RIGHT)?,
            id if id >= CURSOR => self.cfg.cursor = *Cursor::ALL.get(id - CURSOR)?,
            id => self.cfg.handed = *Handed::ALL.get(id.checked_sub(HANDED)?)?,
        }
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> TerminalPage {
        let mut p = TerminalPage::new(&Renderer::new().unwrap(), None);
        p.cfg = Terminal::default();
        p
    }

    #[test]
    fn every_row_has_its_own_numbers() {
        let mut p = page();
        for open in [
            Open::None,
            Open::Fonts,
            Open::Schemes,
            Open::Colors(3),
            Open::Start,
            Open::Program(Some(0)),
            Open::Program(None),
        ] {
            p.open = open;
            let mut ids: Vec<usize> = Vec::new();
            for r in p.groups().iter().flat_map(|g| &g.rows) {
                // The spots of the scheme in use all open the list.
                ids.extend(r.buttons.iter().map(|b| b.id).filter(|i| *i != SCHEME));
                ids.extend(r.switch.map(|s| s.1));
                ids.extend(r.pick.map(|s| s.1));
                ids.extend(r.field.as_ref().map(|f| f.id));
                ids.extend(r.slider.as_ref().map(|s| s.id));
            }
            let n = ids.len();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), n);
        }
    }

    #[test]
    fn programs_are_listed_once() {
        let mut p = page();
        p.cfg.profile_mut("Command Prompt").hidden = true;
        p.cfg.profiles.push(Profile {
            name: "Mine".into(),
            command: "x".into(),
            ..Default::default()
        });
        let all = p.programs();
        assert_eq!(all.len(), p.shells.len() + 1);
        assert!(!all.last().unwrap().found);
    }
}
