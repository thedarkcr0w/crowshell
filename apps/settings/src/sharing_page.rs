//! Settings > Sharing: whether others on the network find this PC, the folders it shares and
//! who uses them, network drives, and the other computers on the network. What needs an
//! administrator is done by this program run elevated (`net_admin`).

use std::path::{Path, PathBuf};

use crow_win32::elevated;
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::firewall::{self, GROUP_DISCOVERY, GROUP_FILES, PRIVATE, PUBLIC};
use crow_win32::netdrives::{self, Computer, Drive};
use crow_win32::netlist::{self, Category};
use crow_win32::shares::{self, Open, Session, Share};
use crow_win32::{Win, clipboard, shell};

use crate::net_admin::{self, said};
use crate::page::{
    Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, button, choice, primary,
};

const COPY_NAME: usize = 1;
const SHARE: usize = 2;
const CANCEL: usize = 3;
const SAVE: usize = 4;
const ONLY_READ: usize = 5;
const WRITE: usize = 6;
const PEOPLE: usize = 7;
const CONNECT: usize = 8;
const KEEP: usize = 9;
const COMPUTERS: usize = 10;
const PUBLIC_FOLDER: usize = 11;
const NETWORK: usize = 12;
/// Being found, then sharing: on private networks, then on public ones.
const SEEN: usize = 20;
/// The text boxes.
const BOX: usize = 30;
/// Of shared folder `i`, drive `i`, and so on.
const OPEN_SHARE: usize = 100;
const STOP: usize = 200;
const OPEN_DRIVE: usize = 300;
const DRIVE_OFF: usize = 400;
const SESSION: usize = 500;
const FILE: usize = 1000;
const COMPUTER: usize = 10_000;
const THEIRS_OPEN: usize = 20_000;
const THEIRS_DRIVE: usize = 30_000;

const NAME: usize = 0;
const FOLDER: usize = 1;
const LETTER: usize = 2;
const USER: usize = 3;
const PASSWORD: usize = 4;

#[derive(Clone, PartialEq)]
enum Editing {
    Nothing,
    /// A folder to share, and whether others may change what is in it.
    Share(PathBuf, bool),
    /// A network drive, and whether it comes back at sign-in.
    Drive(bool),
}

struct State {
    /// In the order of [`SEEN`]; `None`: the firewall doesn't say.
    seen: Option<[bool; 4]>,
    /// The network here is a public one.
    public: bool,
    shares: Result<Vec<Share>, String>,
    drives: Vec<Drive>,
    letters: Vec<char>,
}

enum Msg {
    Read(Box<State>),
    People(Vec<Session>, Vec<Open>),
    Computers(Vec<Computer>),
    /// What the computer of this path shares.
    Theirs(String, Result<Vec<Share>, String>),
    Picked(PathBuf),
    Note(Note),
}

pub struct SharingPage {
    state: Option<State>,
    people: Option<(Vec<Session>, Vec<Open>)>,
    computers: Option<Vec<Computer>>,
    theirs: Option<(String, Result<Vec<Share>, String>)>,
    editing: Editing,
    form: Form<5>,
    armed: Armed,
    worker: Worker<Msg>,
    doing: Option<&'static str>,
}

fn read() -> State {
    let seen = firewall::rules().ok().map(|rules| {
        let on = |group: &str, network| {
            let mut all = rules.iter();
            all.any(|r| r.group == group && r.enabled && r.allow && r.on(network))
        };
        [
            on(GROUP_DISCOVERY, PRIVATE),
            on(GROUP_DISCOVERY, PUBLIC),
            on(GROUP_FILES, PRIVATE),
            on(GROUP_FILES, PUBLIC),
        ]
    });
    let here = netlist::connected().unwrap_or_default();
    State {
        seen,
        public: !here.is_empty() && here.iter().all(|n| n.category == Category::Public),
        shares: shares::list().map_err(|e| e.message()),
        drives: netdrives::list(),
        letters: netdrives::free_letters(),
    }
}

fn people() -> crow_win32::Result<(Vec<Session>, Vec<Open>)> {
    if elevated::already() {
        return Ok((shares::sessions()?, shares::open_files()?));
    }
    net_admin::read("people", &[]).map(|s| shares::unpack(&s))
}

fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

fn public_folder() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("PUBLIC")?);
    p.is_dir().then_some(p)
}

fn open(path: &str) -> Note {
    let e = shell::open(path).err()?;
    Some((format!("Can't open it: {}", e.message()), true))
}

fn minutes(seconds: u32) -> String {
    crate::uptime_text(u64::from(seconds) * 1000)
}

impl SharingPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            state: None,
            people: None,
            computers: None,
            theirs: None,
            editing: Editing::Nothing,
            form: Form::default(),
            armed: Armed::default(),
            worker: Worker::new(win),
            doing: None,
        };
        p.refresh();
        if win.is_none() && std::env::var_os("CROWSHELL_SNAPSHOT_SHARING_DEMO").is_some() {
            p.demo();
        }
        p
    }

    /// For snapshots: made-up folders, people and drives.
    fn demo(&mut self) {
        self.take();
        let share = |name: &str, path: &str, users, write| Share {
            name: name.into(),
            path: path.into(),
            remark: String::new(),
            users,
            windows: false,
            write,
        };
        if let Some(s) = &mut self.state {
            s.shares = Ok(vec![
                share("Films", r"D:\Films", 1, Some(false)),
                share("Music", r"D:\Music", 0, Some(true)),
            ]);
            s.drives = vec![Drive {
                letter: "Z:".into(),
                folder: r"\\nas\backup".into(),
                user: r"NAS\crow".into(),
                connected: true,
                kept: true,
            }];
        }
        self.people = Some((
            vec![Session {
                pc: "192.168.0.20".into(),
                user: "Anna".into(),
                files: 1,
                seconds: 3700,
            }],
            vec![Open {
                id: 1,
                path: r"D:\Films\Crows.mkv".into(),
                user: "Anna".into(),
                writing: false,
            }],
        ));
        self.editing = Editing::Drive(true);
        self.form.focus = Some(FOLDER);
        self.form.text[LETTER].0 = "Y".into();
    }

    /// Runs `f`, then reads everything again.
    fn run(&mut self, doing: &'static str, f: impl FnOnce() -> Note + Send + 'static) {
        self.doing = Some(doing);
        self.worker.then(move |r| {
            let note = f();
            r.send(Msg::Read(Box::new(read())));
            r.send(Msg::Note(note));
        });
    }

    /// Changes something as an administrator.
    fn change(&mut self, what: &'static str, fields: Vec<String>, good: String) {
        self.run("Changing it\u{2026}", move || {
            let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
            net_admin::change(what, &fields, &good)
        });
    }

    fn look_at_people(&mut self, first: Option<(&'static str, Vec<String>)>) {
        self.doing = Some("Looking\u{2026}");
        self.worker.then(move |r| {
            let mut note = None;
            if let Some((what, fields)) = first {
                let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
                note = net_admin::change(what, &fields, "");
            }
            match people() {
                Ok((s, f)) => r.send(Msg::People(s, f)),
                Err(e) if elevated::cancelled(&e) => {}
                Err(e) => note = Some((format!("It can't be read: {}", e.message()), true)),
            }
            r.send(Msg::Note(note));
        });
    }

    fn pick(&mut self) {
        self.doing = Some("Choose a folder\u{2026}");
        self.worker.then(move |r| {
            let picked = filesapp::pick(&Picker {
                what: Pick::Folder,
                title: "Folder to share".into(),
                ..Default::default()
            });
            let note = match picked {
                Ok(v) => {
                    if let Some(p) = v.into_iter().next() {
                        r.send(Msg::Picked(p));
                    }
                    None
                }
                Err(e) => Some((format!("Files can't be opened: {e}"), true)),
            };
            r.send(Msg::Note(note));
        });
    }

    fn edit(&mut self, what: Editing) {
        self.form.clear();
        match &what {
            Editing::Nothing => {}
            Editing::Share(p, _) => {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
                // A whole drive is called by its letter.
                let name = name.unwrap_or_else(|| {
                    let s = p.to_string_lossy();
                    s.chars().filter(|c| c.is_alphanumeric()).collect()
                });
                self.form.text[NAME].0 = name;
                self.form.focus = Some(NAME);
            }
            Editing::Drive(_) => {
                let free = self.state.as_ref().and_then(|s| s.letters.first());
                self.form.text[LETTER].0 = free.map(char::to_string).unwrap_or_default();
                self.form.focus = Some(FOLDER);
            }
        }
        self.editing = what;
    }

    fn save(&mut self) -> Note {
        let get = |i: usize| self.form.get(i).trim().to_string();
        let bad = |m: &str| Some((m.to_string(), true));
        match self.editing.clone() {
            Editing::Nothing => {}
            Editing::Share(path, write) => {
                let name = get(NAME);
                if !shares::good_name(&name) {
                    return bad("It can't be shared by that name");
                }
                let good = format!(r"It is \\{}\{name} now", computer_name());
                let path = path.to_string_lossy().into_owned();
                self.edit(Editing::Nothing);
                self.change("share", vec![name, path, said(write).into()], good);
            }
            Editing::Drive(keep) => {
                let Some(folder) = netdrives::parse_folder(&get(FOLDER)) else {
                    self.form.focus = Some(FOLDER);
                    return bad(r"The folder is typed like \\PC\Folder");
                };
                let letter = get(LETTER).trim_end_matches([':', '\\']).to_uppercase();
                let free = self.state.as_ref().is_some_and(|s| {
                    let mut all = s.letters.iter();
                    letter.is_empty() || all.any(|l| l.to_string() == letter)
                });
                if !free {
                    self.form.focus = Some(LETTER);
                    return bad("That letter is taken: type another one, or none");
                }
                let letter = match letter.is_empty() {
                    true => letter,
                    false => format!("{letter}:"),
                };
                let (user, password) = (get(USER), self.form.get(PASSWORD).to_string());
                self.edit(Editing::Nothing);
                self.run("Connecting\u{2026}", move || {
                    let keep = keep && !letter.is_empty();
                    let r = netdrives::connect(&letter, &folder, &user, &password, keep);
                    Some(match r {
                        Ok(()) => (format!("{folder} is connected"), false),
                        Err(e) => (format!("Not connected: {}", e.message()), true),
                    })
                });
            }
        }
        None
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(s) => self.state = Some(*s),
                Msg::People(s, f) => self.people = Some((s, f)),
                Msg::Computers(c) => self.computers = Some(c),
                Msg::Theirs(pc, v) => self.theirs = Some((pc, v)),
                Msg::Picked(p) => self.edit(Editing::Share(p, false)),
                Msg::Note(n) => {
                    self.doing = None;
                    note = n.or(note);
                }
            }
        }
        note
    }

    fn shares(&self) -> &[Share] {
        match &self.state {
            Some(State { shares: Ok(v), .. }) => v,
            _ => &[],
        }
    }

    fn drives(&self) -> &[Drive] {
        self.state.as_ref().map_or(&[], |s| &s.drives)
    }

    /// What the computer that was looked into shares.
    fn theirs(&self) -> &[Share] {
        match &self.theirs {
            Some((_, Ok(v))) => v,
            _ => &[],
        }
    }

    // --- Rows ---------------------------------------------------------------------------------

    fn seen_rows(&self) -> Vec<Row> {
        let name = computer_name();
        let row = Row::new(
            '\u{E7F8}',
            format!(r"\\{name}"),
            "What others type to find this PC",
        );
        let mut rows = vec![row.with(vec![button("Copy", COPY_NAME)])];
        let Some(s) = &self.state else {
            return rows;
        };
        let Some(seen) = s.seen else {
            rows.push(Row::new(
                '\u{E72E}',
                "The firewall doesn't say what others may see",
                "",
            ));
            return rows;
        };
        for (n, glyph, title, sub) in [
            (
                0,
                '\u{E774}',
                "Found by other PCs",
                "This PC and others see each other, on networks of these kinds",
            ),
            (
                2,
                '\u{E902}',
                "Shared folders can be opened",
                "By whoever may sign in to this PC, on networks of these kinds",
            ),
        ] {
            let one = |i: usize, label: &str| match self.armed.is(SEEN + i) {
                true => self.armed.button("", SEEN + i),
                false => choice(label, seen[i], SEEN + i),
            };
            let buttons = vec![one(n, "Private"), one(n + 1, "Public")];
            rows.push(Row::new(glyph, title, sub).with(buttons));
        }
        if s.public {
            let row = Row::new(
                '\u{E7BA}',
                "The network here is public",
                "Is it yours? Then make it private, on the Network page",
            );
            rows.push(
                row.tone(Tone::Warning)
                    .with(vec![button("Network", NETWORK)]),
            );
        }
        rows
    }

    fn share_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        match self.state.as_ref().map(|s| &s.shares) {
            None => rows.push(Row::new('\u{E8B7}', "Reading\u{2026}", "")),
            Some(Err(e)) => rows.push(
                Row::new('\u{E8B7}', "The shared folders can't be read", e.as_str())
                    .tone(Tone::Warning),
            ),
            Some(Ok(_)) => {}
        }
        for (i, s) in self.shares().iter().enumerate() {
            if s.windows {
                continue;
            }
            let mut sub = match s.path.is_empty() {
                true => "Windows doesn't say where it is".to_string(),
                false => s.path.clone(),
            };
            sub.push_str(match s.write {
                Some(true) => " \u{B7} everyone may read and change it",
                Some(false) => " \u{B7} everyone may read it",
                None => " \u{B7} not for everyone",
            });
            if s.users > 0 {
                sub.push_str(&format!(" \u{B7} {} in use now", s.users));
            }
            let buttons = vec![
                button("Open", OPEN_SHARE + i),
                self.armed.button("Stop", STOP + i),
            ];
            rows.push(Row::new('\u{E8B7}', &s.name, sub).with(buttons));
        }
        let own: Vec<&str> = self
            .shares()
            .iter()
            .filter(|s| s.windows)
            .map(|s| s.name.as_str())
            .collect();
        match &self.editing {
            Editing::Share(path, write) => {
                let sub = path.to_string_lossy();
                let name = self.form.field(NAME, "Name", BOX + NAME, 260.0);
                rows.push(Row::new('\u{E8B7}', "Shared as", sub).field(name));
                rows.push(
                    Row::new(
                        '\u{E72E}',
                        "Everyone who may sign in to this PC",
                        "The folder's own rules hold all the same",
                    )
                    .with(vec![
                        choice("May read it", !write, ONLY_READ),
                        choice("May change it too", *write, WRITE),
                        button("Cancel", CANCEL),
                        primary("Share", SAVE),
                    ]),
                );
            }
            _ => {
                let row = Row::new(
                    '\u{E710}',
                    "Share a folder",
                    "Others on the network find it under this PC's name",
                );
                rows.push(row.with(vec![primary("Choose", SHARE)]));
            }
        }
        if let Some(p) = public_folder() {
            let row = Row::new(
                '\u{E77B}',
                "Public folder",
                "Everybody who uses this PC finds what is in it",
            );
            rows.push(
                row.icon(Some(p.to_string_lossy().into_owned()))
                    .with(vec![button("Open", PUBLIC_FOLDER)]),
            );
        }
        if !own.is_empty() {
            let row = Row::new(
                '\u{E7EF}',
                "Windows' own",
                format!("{}: for administrators, and hidden", own.join(", ")),
            );
            rows.push(row);
        }
        rows
    }

    fn people_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let look = |sub: &str, label: &str| {
            let sub = self.doing.unwrap_or(sub).to_string();
            Row::new('\u{E716}', "Who is connected", sub).with(vec![button(label, PEOPLE)])
        };
        let Some((sessions, files)) = &self.people else {
            let sub = match elevated::already() {
                true => "Who uses these folders now, and which files",
                false => "Who uses these folders now. Only an administrator may see it",
            };
            return vec![look(sub, "Look")];
        };
        let sub = match sessions.len() {
            0 => "Nobody".to_string(),
            1 => "One".to_string(),
            n => n.to_string(),
        };
        rows.push(look(&sub, "Look again"));
        for (i, s) in sessions.iter().enumerate() {
            let user = if s.user.is_empty() {
                "Somebody"
            } else {
                &s.user
            };
            let sub = format!(
                "From {} \u{B7} for {} \u{B7} files open: {}",
                s.pc.trim_start_matches('\\'),
                minutes(s.seconds),
                s.files
            );
            let row = Row::new('\u{E77B}', user, sub);
            rows.push(row.with(vec![self.armed.button("Disconnect", SESSION + i)]));
        }
        for (i, f) in files.iter().enumerate().take(200) {
            let name = Path::new(&f.path).file_name();
            let name = name.map_or(f.path.clone(), |n| n.to_string_lossy().into_owned());
            let how = if f.writing { "writing" } else { "reading" };
            let sub = format!("{} is {how} it \u{B7} {}", f.user, f.path);
            let row = Row::new('\u{E8A5}', name, sub);
            rows.push(row.with(vec![self.armed.button("Close", FILE + i)]));
        }
        rows
    }

    fn drive_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (i, d) in self.drives().iter().enumerate() {
            let title = match d.letter.is_empty() {
                true => d.folder.clone(),
                false => format!("{} {}", d.letter, d.folder),
            };
            let mut sub = match d.connected {
                true => "Connected".to_string(),
                false => "Not connected now".to_string(),
            };
            if !d.user.is_empty() {
                sub.push_str(&format!(" as {}", d.user));
            }
            if d.kept {
                sub.push_str(" \u{B7} again at every sign-in");
            }
            let tone = if d.connected { Tone::Good } else { Tone::Plain };
            let buttons = vec![
                button("Open", OPEN_DRIVE + i),
                self.armed.button("Disconnect", DRIVE_OFF + i),
            ];
            rows.push(Row::new('\u{E8CE}', title, sub).tone(tone).with(buttons));
        }
        let Editing::Drive(keep) = self.editing else {
            let row = Row::new(
                '\u{E710}',
                "Connect a folder of another PC",
                "It gets a letter, and shows among the drives",
            );
            rows.push(row.with(vec![button("Connect", CONNECT)]));
            return rows;
        };
        let line = |glyph, title: &str, sub: &str, i, hint: &str| {
            Row::new(glyph, title, sub).field(self.form.field(i, hint, BOX + i, 260.0))
        };
        rows.push(line(
            '\u{E8B7}',
            "Folder",
            "The PC's name, then the folder's",
            FOLDER,
            r"\\PC\Folder",
        ));
        rows.push(line('\u{E8CE}', "Letter", "Empty for none", LETTER, "Z"));
        rows.push(
            Row::new('\u{E72C}', "Connect it again at every sign-in", "").switched(keep, KEEP),
        );
        rows.push(line(
            '\u{E77B}',
            "User name",
            "There; empty for yours",
            USER,
            r"PC\name",
        ));
        let mut last = line(
            '\u{E8D7}',
            "Password",
            "There; empty for yours",
            PASSWORD,
            "Password",
        );
        last.field = last.field.map(|f| f.secret());
        rows.push(last.with(vec![button("Cancel", CANCEL), primary("Connect", SAVE)]));
        rows
    }

    fn computer_rows(&self) -> Vec<Row> {
        let look = |sub: &str| {
            let sub = self.doing.unwrap_or(sub).to_string();
            Row::new('\u{E721}', "Look for computers", sub)
        };
        let Some(all) = &self.computers else {
            return vec![
                look("Those that let themselves be found. It takes a few seconds")
                    .with(vec![button("Look", COMPUTERS)]),
            ];
        };
        let sub = match all.is_empty() {
            true => "None was found. What isn't found can still be typed, as \\\\PC\\Folder",
            false => "These were found",
        };
        let mut rows = vec![look(sub).with(vec![button("Look again", COMPUTERS)])];
        for (i, c) in all.iter().enumerate() {
            let row = Row::new('\u{E7F8}', &c.name, &*c.path);
            rows.push(row.with(vec![button("Its folders", COMPUTER + i)]));
            let Some((pc, v)) = &self.theirs else {
                continue;
            };
            if *pc != c.path {
                continue;
            }
            if let Err(e) = v {
                rows.push(Row::new('\u{E7BA}', "It doesn't say", e.as_str()).tone(Tone::Warning));
            }
            if v.as_ref().is_ok_and(Vec::is_empty) {
                rows.push(Row::new('\u{E8B7}', "It shares nothing", ""));
            }
            for (n, s) in self.theirs().iter().enumerate() {
                rows.push(Row::new('\u{E8B7}', &s.name, &*s.remark).with(vec![
                    button("Open", THEIRS_OPEN + n),
                    button("As a drive", THEIRS_DRIVE + n),
                ]));
            }
        }
        rows
    }
}

impl Source for SharingPage {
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
        vec![
            Group::new("", self.seen_rows()),
            Group::new("Folders of this PC", self.share_rows()),
            Group::new("", self.people_rows()),
            Group::new("Network drives", self.drive_rows()),
            Group::new("Other computers", self.computer_rows()),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            COPY_NAME => {
                let text = format!(r"\\{}", computer_name());
                return Some(match clipboard::set_text(win, &text) {
                    Ok(()) => ("Copied".into(), false),
                    Err(e) => (format!("Can't copy: {}", e.message()), true),
                });
            }
            NETWORK => crate::go(win, crate::SEC_NETWORK),
            SHARE => self.pick(),
            CANCEL => self.edit(Editing::Nothing),
            SAVE => return self.save(),
            ONLY_READ | WRITE => {
                if let Editing::Share(_, write) = &mut self.editing {
                    *write = id == WRITE;
                }
            }
            KEEP => {
                if let Editing::Drive(keep) = &mut self.editing {
                    *keep = !*keep;
                }
            }
            PEOPLE => self.look_at_people(None),
            CONNECT => self.edit(Editing::Drive(true)),
            COMPUTERS => {
                self.doing = Some("Looking\u{2026}");
                self.theirs = None;
                self.worker.then(|r| {
                    r.send(Msg::Computers(netdrives::computers()));
                    r.send(Msg::Note(None));
                });
            }
            PUBLIC_FOLDER => return open(&public_folder()?.to_string_lossy()),
            id if id >= THEIRS_DRIVE => {
                let folder = self.their_folder(id - THEIRS_DRIVE)?;
                self.edit(Editing::Drive(true));
                self.form.text[FOLDER].0 = folder;
                self.form.focus = Some(LETTER);
                return Some(("Say the rest under Network drives".into(), false));
            }
            id if id >= THEIRS_OPEN => return open(&self.their_folder(id - THEIRS_OPEN)?),
            id if id >= COMPUTER => {
                let pc = self.computers.as_ref()?.get(id - COMPUTER)?.path.clone();
                if self.theirs.as_ref().is_some_and(|t| t.0 == pc) {
                    self.theirs = None;
                    return None;
                }
                self.doing = Some("Asking it\u{2026}");
                self.worker.then(move |r| {
                    let v = shares::of(&pc).map_err(|e| e.message());
                    r.send(Msg::Theirs(pc, v));
                    r.send(Msg::Note(None));
                });
            }
            id if id >= FILE => {
                let f = self.people.as_ref()?.1.get(id - FILE)?.id.to_string();
                if self.armed.click(id, win) {
                    self.look_at_people(Some(("close-file", vec![f])));
                }
            }
            id if id >= SESSION => {
                let s = self.people.as_ref()?.0.get(id - SESSION)?.clone();
                if self.armed.click(id, win) {
                    self.look_at_people(Some(("disconnect", vec![s.pc, s.user])));
                }
            }
            id if id >= DRIVE_OFF => {
                let d = self.drives().get(id - DRIVE_OFF)?.clone();
                if self.armed.click(id, win) {
                    self.run("Disconnecting\u{2026}", move || {
                        let name = match d.letter.is_empty() {
                            true => &d.folder,
                            false => &d.letter,
                        };
                        let e = netdrives::disconnect(name, false).err()?;
                        Some((format!("Still connected: {}", e.message()), true))
                    });
                }
            }
            id if id >= OPEN_DRIVE => {
                let d = self.drives().get(id - OPEN_DRIVE)?;
                return match d.letter.is_empty() {
                    true => open(&d.folder),
                    false => open(&format!("{}\\", d.letter)),
                };
            }
            id if id >= STOP => {
                let name = self.shares().get(id - STOP)?.name.clone();
                if self.armed.click(id, win) {
                    let good = format!("{name} is not shared any more; the folder stays");
                    self.change("unshare", vec![name], good);
                }
            }
            id if id >= OPEN_SHARE => {
                let s = self.shares().get(id - OPEN_SHARE)?;
                return match s.path.is_empty() {
                    true => open(&format!(r"\\{}\{}", computer_name(), s.name)),
                    false => open(&s.path),
                };
            }
            id if id >= BOX => self.form.focus = Some(id - BOX).filter(|i| *i <= PASSWORD),
            id => {
                let i = id.checked_sub(SEEN).filter(|i| *i < 4)?;
                let on = !self.state.as_ref()?.seen?[i];
                let (group, network) = (
                    [GROUP_DISCOVERY, GROUP_FILES][i / 2],
                    [PRIVATE, PUBLIC][i % 2],
                );
                // Strangers would see it: that takes a second click.
                if on && network == PUBLIC && !self.armed.click(id, win) {
                    return None;
                }
                let fields = vec![group.into(), network.to_string(), said(on).into()];
                self.change("group", fields, String::new());
            }
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => {
                // Tab stays among the boxes that show.
                let f = self.form.focus;
                self.form.focus = match (&self.editing, f) {
                    (Editing::Share(..), _) => Some(NAME),
                    (_, Some(NAME)) => Some(FOLDER),
                    (_, f) => f,
                };
                Some(None)
            }
            Typed::Done => Some(self.save()),
            Typed::Left => {
                self.edit(Editing::Nothing);
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}

impl SharingPage {
    /// The whole path of folder `n` of the computer that was looked into.
    fn their_folder(&self, n: usize) -> Option<String> {
        let name = &self.theirs().get(n)?.name;
        Some(format!(r"{}\{name}", self.theirs.as_ref()?.0))
    }
}
