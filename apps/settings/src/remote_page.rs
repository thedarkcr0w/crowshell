//! Settings > Remote Desktop: whether this PC may be used from others, by whom, and how; and
//! using others from here, which Windows' own program (`mstsc.exe`) does. What needs an
//! administrator is done by this program run elevated (`net_admin`).

use std::path::PathBuf;

use crow_win32::files::{Known, known_folder};
use crow_win32::netlist::{self, Category};
use crow_win32::remote::{self, Pc, State};
use crow_win32::{Win, elevated, shell};

use crate::net_admin::{self, said};
use crate::page::{
    Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, button, choice, primary,
};

const ALLOW: usize = 1;
const FIRST: usize = 2;
const SAVE_PORT: usize = 3;
const ADD: usize = 4;
const CONNECT: usize = 5;
const WHOLE: usize = 6;
const SAVE_PC: usize = 7;
const NETWORK: usize = 8;
const HELP: usize = 9;
const FIREWALL: usize = 10;
const EVERYWHERE: usize = 1000;
/// The text boxes.
const BOX: usize = 20;
/// Account `i` may no longer; PC `i` of those lately used, and of those saved.
const REMOVE: usize = 100;
const AGAIN: usize = 200;
const FORGET: usize = 300;
const OPEN: usize = 400;
const CHANGE: usize = 500;

const PC: usize = 0;
const WHO: usize = 1;
const PORT: usize = 2;

struct Read {
    state: State,
    /// This PC is on public networks only.
    public: bool,
    recent: Vec<Pc>,
    saved: Vec<PathBuf>,
}

enum Msg {
    Read(Box<Read>),
    Note(Note),
}

pub struct RemotePage {
    read: Option<Read>,
    form: Form<3>,
    /// Over every display.
    whole: bool,
    armed: Armed,
    worker: Worker<Msg>,
    doing: Option<&'static str>,
}

/// Where connections are saved: Documents first, and the desktop.
fn folders() -> Vec<PathBuf> {
    [Known::Documents, Known::Desktop]
        .into_iter()
        .filter_map(|k| known_folder(k).map(PathBuf::from))
        .collect()
}

fn read() -> Read {
    let here = netlist::connected().unwrap_or_default();
    Read {
        state: remote::read(),
        public: !here.is_empty() && here.iter().all(|n| n.category == Category::Public),
        recent: remote::recent(),
        saved: remote::saved(&folders()),
    }
}

fn opened(r: crow_win32::Result<()>) -> Note {
    let e = r.err()?;
    Some((format!("Can't open it: {}", e.message()), true))
}

impl RemotePage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            read: None,
            form: Form::default(),
            whole: false,
            armed: Armed::default(),
            worker: Worker::new(win),
            doing: None,
        };
        p.refresh();
        if win.is_none() && std::env::var_os("CROWSHELL_SNAPSHOT_REMOTE_DEMO").is_some() {
            p.demo();
        }
        p
    }

    /// For snapshots: made-up accounts and PCs.
    fn demo(&mut self) {
        self.take();
        if let Some(r) = &mut self.read {
            r.state.allowed = Some(true);
            r.state.users = vec![r"CROW\Anna".into()];
            r.public = true;
            r.recent = vec![Pc {
                name: "server.example.com".into(),
                user: "crow".into(),
            }];
            r.saved = vec![PathBuf::from(r"C:\Users\Crow\Documents\nas.rdp")];
        }
    }

    /// Changes something as an administrator, then reads everything again.
    fn change(&mut self, what: &'static str, fields: Vec<String>, good: String) {
        self.doing = Some("Changing it\u{2026}");
        self.worker.then(move |r| {
            let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
            let note = net_admin::change(what, &fields, &good);
            r.send(Msg::Read(Box::new(read())));
            r.send(Msg::Note(note));
        });
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(r) => {
                    if self.form.focus != Some(PORT) {
                        self.form.text[PORT].0 = r.state.port.to_string();
                    }
                    self.read = Some(*r);
                }
                Msg::Note(n) => {
                    self.doing = None;
                    note = n.or(note);
                }
            }
        }
        note
    }

    fn typed_in(&self, i: usize) -> String {
        self.form.get(i).trim().to_string()
    }

    fn connect(&mut self) -> Note {
        let pc = self.typed_in(PC);
        if !remote::good_pc(&pc) {
            self.form.focus = Some(PC);
            return Some(("Type a PC's name or address".into(), true));
        }
        opened(remote::connect(&pc, self.whole))
    }

    fn add_user(&mut self) -> Note {
        let who = self.typed_in(WHO);
        if who.is_empty() {
            self.form.focus = Some(WHO);
            return Some(("Type the account's name".into(), true));
        }
        self.form.text[WHO].0.clear();
        let good = format!("{who} may use this PC from others");
        self.change("remote-user", vec![who, said(true).into()], good);
        None
    }

    fn save_port(&mut self) -> Note {
        let port = self.typed_in(PORT);
        match port.parse::<u16>() {
            Ok(1..) => {
                self.form.focus = None;
                let good = "It holds after a restart of the PC".to_string();
                self.change("remote-port", vec![port], good);
                None
            }
            _ => Some(("A port is a number from 1 to 65535".into(), true)),
        }
    }

    // --- Rows ---------------------------------------------------------------------------------

    fn here(&self, r: &Read) -> Vec<Row> {
        let s = &r.state;
        let mut rows = Vec::new();
        if !s.possible {
            let row = Row::new(
                '\u{E8AF}',
                "This PC can't be used from others",
                "Windows Home can't do that. Using others from here works",
            );
            return vec![row];
        }
        let name = std::env::var("COMPUTERNAME").unwrap_or_default();
        let (sub, tone) = match s.allowed {
            Some(true) => (
                format!("On: from elsewhere it is called {name}"),
                Tone::Good,
            ),
            Some(false) => ("Off: nobody can".into(), Tone::Plain),
            None => ("Windows doesn't say".into(), Tone::Warning),
        };
        let sub = self.doing.map(str::to_string).unwrap_or(sub);
        let mut row = Row::new('\u{E8AF}', "Use this PC from others", sub).tone(tone);
        if s.ruled {
            row.sub.push_str(" \u{B7} your organization decides it");
        } else {
            row = row.switched(s.allowed == Some(true), ALLOW);
        }
        rows.push(row);
        if s.allowed != Some(true) {
            return rows;
        }
        if r.public {
            let row = Row::new(
                '\u{E7BA}',
                "The network here is public",
                "There the firewall keeps others out. Is it yours? Then make it private",
            );
            rows.push(
                row.tone(Tone::Warning)
                    .with(vec![button("Network", NETWORK)]),
            );
        } else if !s.private {
            let row = Row::new(
                '\u{E7BA}',
                "The firewall keeps others out",
                "None of its rules lets them in",
            );
            rows.push(
                row.tone(Tone::Warning)
                    .with(vec![button("Firewall", FIREWALL)]),
            );
        }
        let first = Row::new(
            '\u{E72E}',
            "Ask who they are first",
            "Before they see anything of this PC. Leave it on",
        );
        rows.push(match s.known_first {
            Some(on) => first.switched(on, FIRST),
            None => first,
        });
        let field = self.form.field(PORT, "3389", BOX + PORT, 100.0);
        let mut port = Row::new('\u{E968}', "Port", "3389, unless you need another").field(field);
        if self.typed_in(PORT) != s.port.to_string() {
            port = port.with(vec![primary("Save", SAVE_PORT)]);
        }
        rows.push(port);
        rows
    }

    fn who(&self, r: &Read) -> Vec<Row> {
        let mut rows = vec![Row::new(
            '\u{E7EF}',
            "Administrators of this PC",
            "They always may. Each needs a password",
        )];
        for (i, u) in r.state.users.iter().enumerate() {
            let row = Row::new('\u{E77B}', u, "May use this PC from others");
            rows.push(row.with(vec![self.armed.button("Remove", REMOVE + i)]));
        }
        let field = self.form.field(WHO, "Account name", BOX + WHO, 220.0);
        rows.push(
            Row::new('\u{E8FA}', "Somebody else", "An account of this PC")
                .field(field)
                .with(vec![button("Add", ADD)]),
        );
        rows
    }

    fn there(&self, r: &Read) -> Vec<Row> {
        let field = self.form.field(PC, "Name or address", BOX + PC, 240.0);
        let mut rows = vec![
            Row::new('\u{E8AF}', "Use another PC", "One where this is allowed")
                .field(field)
                .with(vec![button("Save", SAVE_PC), primary("Connect", CONNECT)]),
            Row::new('\u{E7F4}', "How it shows", "").with(vec![
                choice("On one display", !self.whole, WHOLE),
                choice("On all of them", self.whole, EVERYWHERE),
            ]),
        ];
        for (i, f) in r.saved.iter().enumerate() {
            let name = f.file_stem().map(|n| n.to_string_lossy().into_owned());
            let sub = f.to_string_lossy();
            let row = Row::new('\u{E7F8}', name.unwrap_or_default(), sub);
            rows.push(row.with(vec![
                button("Change", CHANGE + i),
                primary("Connect", OPEN + i),
            ]));
        }
        for (i, p) in r.recent.iter().enumerate() {
            let sub = match p.user.is_empty() {
                true => "Used lately".to_string(),
                false => format!("Used lately, as {}", p.user),
            };
            let row = Row::new('\u{E81C}', &p.name, sub);
            rows.push(row.with(vec![
                self.armed.button("Forget", FORGET + i),
                primary("Connect", AGAIN + i),
            ]));
        }
        rows
    }
}

impl Source for RemotePage {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(Msg::Read(Box::new(read()))));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn busy(&self) -> bool {
        self.doing.is_some()
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let Some(r) = &self.read else {
            return vec![Group::new(
                "",
                vec![Row::new('\u{E8AF}', "Reading\u{2026}", "")],
            )];
        };
        let mut groups = vec![Group::new("This PC", self.here(r))];
        if r.state.possible && r.state.allowed == Some(true) {
            groups.push(Group::new("Who may", self.who(r)));
        }
        groups.push(Group::new("Other PCs", self.there(r)));
        if PathBuf::from(elevated::system32("msra.exe")).is_file() {
            let row = Row::new(
                '\u{E897}',
                "Remote Assistance",
                "Somebody you invite sees your screen, and helps",
            );
            groups.push(Group::new(
                "Help",
                vec![row.with(vec![button("Open", HELP)])],
            ));
        }
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            ALLOW => {
                let on = self.read.as_ref()?.state.allowed != Some(true);
                // Letting others in takes a second click.
                if on && !self.armed.click(id, win) {
                    let m = "Click again: then whoever knows a password of yours can get in";
                    return Some((m.into(), true));
                }
                self.change("remote", vec![said(on).into()], String::new());
            }
            FIRST => {
                let on = self.read.as_ref()?.state.known_first != Some(true);
                if !on && !self.armed.click(id, win) {
                    let m = "Click again: then strangers can reach the sign-in screen";
                    return Some((m.into(), true));
                }
                self.change("remote-first", vec![said(on).into()], String::new());
            }
            SAVE_PORT => return self.save_port(),
            ADD => return self.add_user(),
            CONNECT => return self.connect(),
            WHOLE => self.whole = false,
            SAVE_PC => {
                let pc = self.typed_in(PC);
                if !remote::good_pc(&pc) {
                    self.form.focus = Some(PC);
                    return Some(("Type a PC's name or address".into(), true));
                }
                let folder = folders().into_iter().next()?;
                let saved = remote::save(&folder, &pc, "");
                self.refresh();
                return Some(match saved {
                    Ok(_) => (format!("{pc} was saved, in Documents"), false),
                    Err(e) => (format!("Not saved: {e}"), true),
                });
            }
            NETWORK => crate::go(win, crate::SEC_NETWORK),
            FIREWALL => crate::go(win, crate::SEC_FIREWALL),
            HELP => return opened(shell::run(&elevated::system32("msra.exe"), "")),
            id if id >= EVERYWHERE => self.whole = true,
            id if id >= CHANGE => {
                let f = self.read.as_ref()?.saved.get(id - CHANGE)?;
                return opened(remote::open(f, true));
            }
            id if id >= OPEN => {
                let f = self.read.as_ref()?.saved.get(id - OPEN)?;
                return opened(remote::open(f, false));
            }
            id if id >= FORGET => {
                let name = self.read.as_ref()?.recent.get(id - FORGET)?.name.clone();
                if self.armed.click(id, win) {
                    let done = remote::forget(&name);
                    self.refresh();
                    let e = done.err()?;
                    return Some((format!("Not forgotten: {}", e.message()), true));
                }
            }
            id if id >= AGAIN => {
                let pc = &self.read.as_ref()?.recent.get(id - AGAIN)?.name;
                return opened(remote::connect(pc, self.whole));
            }
            id if id >= REMOVE => {
                let who = self.read.as_ref()?.state.users.get(id - REMOVE)?.clone();
                if self.armed.click(id, win) {
                    let good = format!("{who} may no longer");
                    self.change("remote-user", vec![who, said(false).into()], good);
                }
            }
            id => self.form.focus = id.checked_sub(BOX).filter(|i| *i <= PORT),
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let was = self.form.focus?;
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => {
                if c == '\t' {
                    self.form.focus = Some(was); // each box is a thing of its own
                }
                Some(None)
            }
            Typed::Done => Some(match was {
                PC => self.connect(),
                WHO => self.add_user(),
                _ => self.save_port(),
            }),
            Typed::Left => {
                let port = self.read.as_ref().map_or(0, |r| r.state.port);
                self.form.text[PORT].0 = port.to_string();
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}
