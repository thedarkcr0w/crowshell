//! Settings > Firewall: whether it is on, on private and on public networks; which apps may
//! be reached from the network; every rule, searchable; and making rules. Reading is off the
//! window's thread; every change is made by this program run elevated (`net_admin`).

use std::cell::RefCell;
use std::path::Path;

use crow_render::{Canvas, Rect, Renderer};
use crow_theme::{FAINT, GREEN, RED};
use crow_ui::table::{self, Col, Key, Pane, Table};
use crow_win32::Win;
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::firewall::{self, App, DOMAIN, Guard, New, PRIVATE, PUBLIC, Rule};

use crate::net_admin::{self, said};
use crate::page::{
    Armed, Form, Group, ListPage, Note, Page, Row, Source, Tone, Typed, Worker, button, choice,
    primary,
};

const BACK: usize = 1;
const APPS: usize = 2;
const RULES: usize = 3;
const NEW: usize = 4;
const RESET: usize = 5;
const ALLOW_APP: usize = 6;
const SAVE: usize = 7;
const CHOOSE: usize = 8;
const ABOUT_PROGRAM: usize = 9;
const ABOUT_PORTS: usize = 10;
const TCP: usize = 11;
const UDP: usize = 12;
const COMING: usize = 13;
const GOING: usize = 14;
const ALLOW: usize = 15;
const BLOCK: usize = 16;
/// The rules shown: all, incoming, outgoing.
const WAY: usize = 20;
/// The text boxes.
const BOX: usize = 30;
/// The networks a new rule holds on.
const ON: usize = 40;
/// Part `p` of the firewall on networks of kind `n`: `PART + 10 * n + p`.
const PART: usize = 100;
/// What is in the table: a column, a button of the pane, a row.
const COLUMN: usize = 1_000_000;
const ACTION: usize = COLUMN + 100;
const LINE: usize = COLUMN + 1000;

const SEARCH: usize = 0;
const NAME: usize = 0;
const PROGRAM: usize = 1;
const PORTS: usize = 2;

/// The kinds of networks, as they are called here.
const NETWORKS: [(i32, &str); 3] = [(PRIVATE, "Private"), (PUBLIC, "Public"), (DOMAIN, "Work")];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Home,
    Apps,
    Rules,
    New,
}

struct State {
    guards: Result<Vec<Guard>, String>,
    /// What is set here holds.
    ours: bool,
    others: Vec<String>,
    rules: Vec<Rule>,
    apps: Vec<App>,
}

enum Msg {
    Read(Box<State>),
    /// A program was chosen, to be let in at once or for a new rule.
    Picked(String, bool),
    Note(Note),
}

/// What a new rule will be.
struct Draft {
    /// It is about ports, not a program.
    ports: bool,
    udp: bool,
    incoming: bool,
    allow: bool,
    networks: i32,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            ports: false,
            udp: false,
            incoming: true,
            allow: true,
            networks: PRIVATE,
        }
    }
}

struct Firewall {
    state: Option<State>,
    mode: Mode,
    /// 0: every rule, 1: about what comes in, 2: about what goes out.
    way: usize,
    draft: Draft,
    form: Form<3>,
    armed: Armed,
    worker: Worker<Msg>,
    doing: Option<&'static str>,
    /// Counts what changes the table.
    version: usize,
}

fn read() -> State {
    let rules = firewall::rules().unwrap_or_default();
    State {
        guards: firewall::guards().map_err(|e| e.message()),
        ours: firewall::ours(),
        others: firewall::others(),
        apps: firewall::apps(&rules, firewall::resolve),
        rules,
    }
}

fn networks(mask: i32) -> String {
    let on: Vec<&str> = NETWORKS
        .iter()
        .filter(|n| mask & n.0 != 0)
        .map(|n| n.1)
        .collect();
    match on.len() {
        3 => "All".into(),
        _ => on.join(", "),
    }
}

/// What a program is called: its file's name without ".exe".
fn stem(program: &str) -> String {
    let name = Path::new(program).file_stem();
    name.map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The ports a rule is about, for people.
fn ports(r: &Rule) -> String {
    let p = match r.incoming {
        true => &r.local_ports,
        false => &r.remote_ports,
    };
    match p.as_str() {
        "" | "*" => "Any".into(),
        p => p.replace(',', ", "),
    }
}

impl Firewall {
    fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            state: None,
            mode: Mode::Home,
            way: 0,
            draft: Draft::default(),
            form: Form::default(),
            armed: Armed::default(),
            worker: Worker::new(win),
            doing: None,
            version: 0,
        };
        p.refresh();
        // For snapshots.
        if win.is_none() {
            match std::env::var("CROWSHELL_SNAPSHOT_FIREWALL").as_deref() {
                Ok("apps") => p.show(Mode::Apps),
                Ok("rules") => p.show(Mode::Rules),
                Ok("new") => p.show(Mode::New),
                _ => {}
            }
        }
        p
    }

    fn show(&mut self, mode: Mode) {
        self.mode = mode;
        self.form.clear();
        match mode {
            Mode::New => {
                self.draft = Draft::default();
                self.form.focus = Some(NAME);
            }
            Mode::Apps | Mode::Rules => self.form.focus = Some(SEARCH),
            Mode::Home => {}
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

    fn pick(&mut self, at_once: bool) {
        self.doing = Some("Choose a program\u{2026}");
        self.worker.then(move |r| {
            let picked = filesapp::pick(&Picker {
                what: Pick::File,
                title: "Program".into(),
                start: std::env::var_os("ProgramFiles").map(Into::into),
                filters: vec![("Programs".into(), "*.exe".into())],
                ..Default::default()
            });
            let note = match picked {
                Ok(v) => {
                    if let Some(p) = v.into_iter().next() {
                        let p = p.to_string_lossy().into_owned();
                        r.send(Msg::Picked(p, at_once));
                    }
                    None
                }
                Err(e) => Some((format!("Files can't be opened: {e}"), true)),
            };
            r.send(Msg::Note(note));
        });
    }

    fn make(&mut self, n: &New, good: String) {
        let fields = vec![
            n.name.clone(),
            n.program.clone(),
            n.ports.clone(),
            said(n.udp).into(),
            said(n.incoming).into(),
            said(n.allow).into(),
            n.networks.to_string(),
        ];
        self.change("new-rule", fields, good);
    }

    fn save(&mut self) -> Note {
        let get = |i: usize| self.form.get(i).trim().to_string();
        let bad = |m: String| Some((m, true));
        let (mut name, mut program) = (get(NAME), get(PROGRAM));
        let mut ports = String::new();
        if self.draft.ports {
            program = String::new();
            match firewall::parse_ports(&get(PORTS)) {
                Ok(p) => ports = p,
                Err(m) => return bad(m),
            }
            if name.is_empty() {
                name = format!("Ports {ports}");
            }
        } else if !Path::new(&program).is_absolute() || !Path::new(&program).is_file() {
            return bad("Choose a program first".into());
        }
        if name.is_empty() {
            name = stem(&program);
        }
        if self.draft.networks == 0 {
            return bad("Choose the networks it holds on".into());
        }
        let n = New {
            name,
            program,
            ports,
            udp: self.draft.udp,
            incoming: self.draft.incoming,
            allow: self.draft.allow,
            networks: self.draft.networks,
        };
        self.make(&n, format!("The rule {} was made", n.name));
        self.show(Mode::Rules);
        None
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(s) => {
                    self.state = Some(*s);
                    self.version += 1;
                }
                Msg::Picked(program, true) => {
                    let name = stem(&program);
                    let n = New {
                        name: name.clone(),
                        program,
                        ports: String::new(),
                        udp: false,
                        incoming: true,
                        allow: true,
                        networks: PRIVATE,
                    };
                    let good = format!("{name} may be reached on private networks now");
                    self.make(&n, good);
                }
                Msg::Picked(program, false) => self.form.text[PROGRAM].0 = program,
                Msg::Note(n) => {
                    if !self.worker.busy() || n.is_some() {
                        self.doing = None;
                    }
                    note = n.or(note);
                }
            }
        }
        if !self.worker.busy() {
            self.doing = None;
        }
        note
    }

    fn rules(&self) -> &[Rule] {
        self.state.as_ref().map_or(&[], |s| &s.rules)
    }

    fn apps(&self) -> &[App] {
        self.state.as_ref().map_or(&[], |s| &s.apps)
    }

    fn rule(&self, key: &str) -> Option<&Rule> {
        let key = u64::from_str_radix(key, 16).ok()?;
        self.rules().iter().find(|r| r.key() == key)
    }

    // --- The table ----------------------------------------------------------------------------

    fn columns(&self) -> Vec<Col> {
        let col = |title, width| Col {
            title,
            width,
            right: false,
            desc_first: false,
        };
        match self.mode {
            Mode::Apps => vec![
                col("App", 0.0),
                col("Private networks", 150.0),
                col("Public networks", 150.0),
            ],
            _ => vec![
                col("Rule", 0.0),
                col("Way", 80.0),
                col("Does", 80.0),
                col("Protocol", 90.0),
                col("Ports", 130.0),
                col("Networks", 150.0),
            ],
        }
    }

    fn lines(&self) -> Vec<table::Row> {
        match self.mode {
            Mode::Apps => self.apps().iter().map(app_line).collect(),
            Mode::Rules => {
                let mut seen = std::collections::HashSet::new();
                self.rules()
                    .iter()
                    .filter(|r| match self.way {
                        1 => r.incoming,
                        2 => !r.incoming,
                        _ => true,
                    })
                    // Windows has some of its own twice.
                    .filter(|r| seen.insert(r.key()))
                    .map(rule_line)
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn pane(&self, key: &str) -> Option<Pane> {
        match self.mode {
            Mode::Apps => self.apps().iter().find(|a| a.key == key).map(app_pane),
            Mode::Rules => Some(self.rule_pane(self.rule(key)?)),
            _ => None,
        }
    }

    fn rule_pane(&self, r: &Rule) -> Pane {
        let mut facts = Vec::new();
        for (label, value) in [
            ("Program", r.program.clone()),
            ("Service", r.service.clone()),
            ("Protocol", r.protocol_name()),
            ("Ports", ports(r)),
            ("Networks", networks(r.networks)),
            (
                "From and to",
                match r.remote_addresses.as_str() {
                    "*" => "Any address".into(),
                    "LocalSubnet" => "This network".into(),
                    a => a.replace(',', ", "),
                },
            ),
            ("Group", firewall::resolve(&r.group)),
        ] {
            if !value.is_empty() {
                facts.push((label, value));
            }
        }
        let does = match (r.allow, r.incoming) {
            (true, true) => "Lets in what comes",
            (true, false) => "Lets out what goes",
            (false, true) => "Keeps out what comes",
            (false, false) => "Keeps in what would go",
        };
        let delete = match self.armed.is(ACTION + 1) {
            true => "Click again to delete",
            false => "Delete",
        };
        Pane {
            title: r.name.clone(),
            subtitle: match r.enabled {
                true => does.into(),
                false => format!("Turned off \u{B7} {}", does.to_lowercase()),
            },
            facts,
            body: (!r.about.is_empty()).then(|| r.about.clone()),
            actions: vec![
                if r.enabled { "Turn off" } else { "Turn on" }.into(),
                delete.into(),
            ],
        }
    }

    /// Button `i` of the pane of what has this key.
    fn action(&mut self, key: &str, i: usize, win: Win) {
        match self.mode {
            Mode::Apps => {
                let Some(a) = self.apps().iter().find(|a| a.key == key) else {
                    return;
                };
                let (network, on) = match i {
                    0 => (PRIVATE, !a.private),
                    _ => (PUBLIC, !a.public),
                };
                let fields = vec![key.into(), network.to_string(), said(on).into()];
                self.change("app", fields, String::new());
            }
            Mode::Rules => {
                let Some(r) = self.rule(key) else { return };
                let (n, on) = (r.key().to_string(), !r.enabled);
                if i == 0 {
                    self.change("rule", vec![n, said(on).into()], String::new());
                } else if self.armed.click(ACTION + 1, win) {
                    self.change("rule", vec![n, "delete".into()], "It was deleted".into());
                }
            }
            _ => {}
        }
    }

    // --- Rows ---------------------------------------------------------------------------------

    fn home(&self) -> Vec<Group> {
        let mut groups = Vec::new();
        let state = match &self.state {
            Some(s) => s,
            None => {
                return vec![Group::new(
                    "",
                    vec![Row::new('\u{E83D}', "Reading\u{2026}", "")],
                )];
            }
        };
        let mut first = Vec::new();
        if !state.others.is_empty() {
            let sub = "Then Windows' own may not count: see that program";
            let title = format!("{} guards this PC too", state.others.join(", "));
            first.push(Row::new('\u{E83D}', title, sub).tone(Tone::Warning));
        }
        if !state.ours {
            let sub = "What is changed here may not hold";
            let title = "Rules of your organization come first";
            first.push(Row::new('\u{E7EF}', title, sub).tone(Tone::Warning));
        }
        let guards = match &state.guards {
            Ok(g) => g.as_slice(),
            Err(e) => {
                let row = Row::new('\u{E83D}', "Windows' firewall doesn't answer", e.as_str());
                first.push(row.tone(Tone::Danger));
                &[]
            }
        };
        if !first.is_empty() {
            groups.push(Group::new("", first));
        }
        for g in guards {
            // The network of a company matters to a PC that is on one.
            if g.network == DOMAIN && !g.current {
                continue;
            }
            let (title, about) = match g.network {
                PRIVATE => ("Private networks", "At home"),
                PUBLIC => ("Public networks", "Elsewhere, among strangers"),
                _ => ("Work networks", "Your organization's"),
            };
            let here = match g.current {
                true => ", and this PC is on one now",
                false => "",
            };
            let (text, tone) = match (g.on, g.closed) {
                (false, _) => ("Off: everything may try to come in", Tone::Danger),
                (true, true) => ("On, and nothing comes in", Tone::Good),
                (true, false) if g.open => {
                    ("On, but it lets in what no rule is about", Tone::Warning)
                }
                (true, false) => ("On: only what a rule allows comes in", Tone::Good),
            };
            let id = PART + 10 * g.network as usize;
            let mut rows = vec![
                Row::new('\u{E83D}', "Firewall", text)
                    .tone(tone)
                    .switched(g.on, id),
            ];
            if g.on {
                rows.push(
                    Row::new(
                        '\u{E72E}',
                        "Let nothing in",
                        "Not even apps that are allowed; you still get out",
                    )
                    .switched(g.closed, id + 1),
                );
                rows.push(
                    Row::new(
                        '\u{EA8F}',
                        "Ask about new apps",
                        "When one that has no rule wants to be reached",
                    )
                    .switched(g.tells, id + 2),
                );
            }
            let group = Group::new(title, rows).about(format!("{about}{here}."));
            groups.push(group.asks());
        }
        let on = state.rules.iter().filter(|r| r.enabled).count();
        groups.push(Group::new(
            "What it lets through",
            vec![
                Row::new(
                    '\u{E71D}',
                    "Apps",
                    format!("{} apps have rules about being reached", state.apps.len()),
                )
                .with(vec![
                    button("Allow another", ALLOW_APP),
                    primary("Show", APPS),
                ]),
                Row::new(
                    '\u{E8FD}',
                    "Rules",
                    format!("{}, of which {on} are on", state.rules.len()),
                )
                .with(vec![button("New rule", NEW), button("Show", RULES)]),
                Row::new(
                    '\u{E777}',
                    "As Windows came",
                    "Every rule that programs or you have made goes",
                )
                .with(vec![self.armed.button("Reset", RESET)]),
            ],
        ));
        groups
    }

    fn new_rule(&self) -> Vec<Group> {
        let d = &self.draft;
        let field = |i, hint: &str, w| self.form.field(i, hint, BOX + i, w);
        let mut rows = vec![
            Row::new('\u{E8AC}', "Name", "What the rule is called")
                .field(field(NAME, "Name", 320.0)),
            Row::new('\u{E71D}', "It is about", "").with(vec![
                choice("A program", !d.ports, ABOUT_PROGRAM),
                choice("Ports", d.ports, ABOUT_PORTS),
            ]),
        ];
        rows.push(match d.ports {
            false => Row::new('\u{E756}', "Program", "Its file")
                .field(field(PROGRAM, r"C:\Program Files\...", 320.0))
                .with(vec![button("Choose", CHOOSE)]),
            true => Row::new('\u{E968}', "Ports", "One or more, or from one to another")
                .field(field(PORTS, "80, 5000-5010", 220.0))
                .with(vec![choice("TCP", !d.udp, TCP), choice("UDP", d.udp, UDP)]),
        });
        rows.push(
            Row::new('\u{E8AB}', "Way", "Others reach it, or it reaches others").with(vec![
                choice("Coming in", d.incoming, COMING),
                choice("Going out", !d.incoming, GOING),
            ]),
        );
        let on = NETWORKS
            .iter()
            .enumerate()
            .map(|(i, n)| choice(n.1, d.networks & n.0 != 0, ON + i))
            .collect();
        rows.push(Row::new('\u{E774}', "Networks", "Where the rule holds").with(on));
        rows.push(Row::new('\u{E83D}', "What it does", "").with(vec![
            choice("Allow", d.allow, ALLOW),
            choice("Block", !d.allow, BLOCK),
            button("Cancel", BACK),
            primary("Make the rule", SAVE),
        ]));
        vec![Group::new("A new rule", rows)]
    }
}

fn app_line(a: &App) -> table::Row {
    let yes = |b: bool| if b { "Let in" } else { "" }.to_string();
    let on = a.private || a.public;
    table::Row {
        key: a.key.clone(),
        cells: vec![a.name.clone(), yes(a.private), yes(a.public)],
        sort: vec![
            Key::Text(a.name.to_lowercase()),
            Key::Num((!a.private).into()),
            Key::Num((!a.public).into()),
        ],
        dot: Some(if on { GREEN } else { FAINT }),
        search: format!("{} {}", a.name, a.program).to_lowercase(),
        icon: None,
    }
}

fn app_pane(a: &App) -> Pane {
    let mut facts = Vec::new();
    if !a.program.is_empty() {
        facts.push(("Program", a.program.clone()));
    }
    let word = |b: bool| if b { "Let in" } else { "Kept out" }.to_string();
    facts.push(("On private networks", word(a.private)));
    facts.push(("On public networks", word(a.public)));
    let action = |b: bool, where_: &str| match b {
        true => format!("Keep out on {where_} networks"),
        false => format!("Let in on {where_} networks"),
    };
    Pane {
        title: a.name.clone(),
        subtitle: match a.group {
            true => "A part of Windows, or an app from the Store".into(),
            false => "An app".into(),
        },
        facts,
        body: Some(
            "What is let in can be reached by other PCs on the network. What an app fetches \
             itself always comes in."
                .into(),
        ),
        actions: vec![action(a.private, "private"), action(a.public, "public")],
    }
}

fn rule_line(r: &Rule) -> table::Row {
    let does = match (r.enabled, r.allow) {
        (false, _) => "Off",
        (true, true) => "Allows",
        (true, false) => "Blocks",
    };
    let cells = vec![
        r.name.clone(),
        if r.incoming { "In" } else { "Out" }.into(),
        does.into(),
        r.protocol_name(),
        ports(r),
        networks(r.networks),
    ];
    table::Row {
        key: format!("{:x}", r.key()),
        sort: cells.iter().map(|c| Key::Text(c.to_lowercase())).collect(),
        dot: Some(match (r.enabled, r.allow) {
            (false, _) => FAINT,
            (true, true) => GREEN,
            (true, false) => RED,
        }),
        search: format!(
            "{} {} {} {} {}",
            r.name, r.program, r.service, r.local_ports, r.remote_ports
        )
        .to_lowercase(),
        icon: None,
        cells,
    }
}

impl Source for Firewall {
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
        let top = |title: &str, sub: String| {
            let sub = self.doing.map(str::to_string).unwrap_or(sub);
            Row::new('\u{E83D}', title, sub).field(self.form.field(
                SEARCH,
                "Search",
                BOX + SEARCH,
                220.0,
            ))
        };
        match self.mode {
            Mode::Home => self.home(),
            Mode::New => self.new_rule(),
            Mode::Apps => {
                let n = self.apps().len();
                let row = top("Apps", format!("{n} that may be reached, or not"));
                vec![Group::new(
                    "",
                    vec![row.with(vec![
                        button("Back", BACK),
                        primary("Allow another", ALLOW_APP),
                    ])],
                )]
            }
            Mode::Rules => {
                let ways = ["All", "In", "Out"].iter().enumerate();
                let mut buttons = vec![button("Back", BACK)];
                buttons.extend(ways.map(|(i, w)| choice(*w, i == self.way, WAY + i)));
                buttons.push(primary("New rule", NEW));
                let row = top("Rules", format!("{} of them", self.rules().len()));
                vec![Group::new("", vec![row.with(buttons)])]
            }
        }
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            BACK => {
                let to = match self.mode {
                    Mode::New => Mode::Rules,
                    _ => Mode::Home,
                };
                self.show(to);
            }
            APPS => self.show(Mode::Apps),
            RULES => self.show(Mode::Rules),
            NEW => self.show(Mode::New),
            ALLOW_APP => self.pick(true),
            CHOOSE => self.pick(false),
            SAVE => return self.save(),
            RESET => {
                if self.armed.click(id, win) {
                    let good = "The firewall is as Windows came with it";
                    self.change("firewall-reset", vec![], good.into());
                }
            }
            ABOUT_PROGRAM | ABOUT_PORTS => {
                self.draft.ports = id == ABOUT_PORTS;
                self.form.focus = Some(if self.draft.ports { PORTS } else { PROGRAM });
            }
            TCP | UDP => self.draft.udp = id == UDP,
            COMING | GOING => self.draft.incoming = id == COMING,
            ALLOW | BLOCK => self.draft.allow = id == ALLOW,
            WAY..BOX => {
                self.way = id - WAY;
                self.version += 1;
            }
            ON..PART => self.draft.networks ^= NETWORKS.get(id - ON)?.0,
            BOX..ON => self.form.focus = Some(id - BOX).filter(|i| *i <= PORTS),
            id => {
                let (network, part) = ((id.checked_sub(PART)?) / 10, (id - PART) % 10);
                let guards = self.state.as_ref()?.guards.as_ref().ok()?;
                let g = guards.iter().find(|g| g.network as usize == network)?;
                let (part, on) = match part {
                    0 => ("firewall", !g.on),
                    1 => ("closed", !g.closed),
                    _ => ("tells", !g.tells),
                };
                // Without it, everything is open: that takes a second click.
                if part == "firewall" && !on && !self.armed.click(id, win) {
                    let m = "Click again to turn the firewall off: this PC is open then";
                    return Some((m.into(), true));
                }
                let fields = vec![network.to_string(), part.into(), said(on).into()];
                self.change("guard", fields, String::new());
            }
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let searching = matches!(self.mode, Mode::Apps | Mode::Rules);
        if self.form.focus.is_none() {
            match (searching, c) {
                (true, '\u{1b}') => {
                    self.show(Mode::Home);
                    return Some(None);
                }
                (true, c) if !c.is_control() => self.form.focus = Some(SEARCH),
                _ => return None,
            }
        }
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => {
                // Tab stays among the boxes that show.
                let f = self.form.focus;
                self.form.focus = match f {
                    _ if searching => Some(SEARCH),
                    Some(PROGRAM) if self.draft.ports => Some(PORTS),
                    Some(PORTS) if !self.draft.ports => Some(NAME),
                    f => f,
                };
                Some(None)
            }
            Typed::Done if searching => Some(None),
            Typed::Done => Some(self.save()),
            Typed::Left => {
                match self.mode {
                    Mode::New => self.show(Mode::Rules),
                    _ if self.form.get(SEARCH).is_empty() => self.show(Mode::Home),
                    _ => self.form.clear(),
                }
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}

/// The page: the rows, and in two of its modes a table under them.
pub struct FirewallPage {
    list: ListPage<Firewall>,
    /// With the mode and the version it shows.
    table: RefCell<Option<(Mode, usize, Table)>>,
    renderer: Renderer,
}

impl FirewallPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        let mut p = Self {
            list: ListPage::new(r, Firewall::new(win))?,
            table: RefCell::new(None),
            renderer: r.clone(),
        };
        p.look();
        Ok(p)
    }

    /// Fills the table again, where what it shows changed.
    fn look(&mut self) {
        let s = &self.list.source;
        let table = self.table.get_mut();
        if !matches!(s.mode, Mode::Apps | Mode::Rules) {
            *table = None;
            return;
        }
        if table.as_ref().is_none_or(|t| t.0 != s.mode) {
            let t = Table::new(&self.renderer, s.columns(), 0, false);
            *table = t.ok().map(|t| (s.mode, usize::MAX, t));
        }
        if let Some((_, version, t)) = table {
            if *version != s.version {
                *version = s.version;
                t.set_rows(s.lines());
            }
            t.set_query(s.form.get(SEARCH).trim());
        }
    }

    /// Where the table is.
    fn below(&self, area: Rect) -> Rect {
        let h = self.list.height(area);
        Rect::new(area.x, area.y + h, area.w, (area.h - h).max(0.0))
    }

    fn pane(&self, t: &Table) -> Option<Pane> {
        self.list.source.pane(t.selected.as_deref()?)
    }

    fn busy_with_table<T>(&mut self, f: impl FnOnce(&mut Table) -> T) -> Option<T> {
        self.table.get_mut().as_mut().map(|t| f(&mut t.2))
    }
}

fn table_hit(id: usize) -> Option<table::Hit> {
    match id {
        LINE.. => Some(table::Hit::Row(id - LINE)),
        ACTION.. => Some(table::Hit::Action(id - ACTION)),
        COLUMN.. => Some(table::Hit::Column(id - COLUMN)),
        _ => None,
    }
}

impl Page for FirewallPage {
    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        let rows = self.table.borrow().is_none();
        rows.then(|| self.list.place(area, title)).flatten()
    }

    fn refresh(&mut self) {
        Page::refresh(&mut self.list);
        self.look();
    }

    fn woke(&mut self) -> Note {
        let note = Page::woke(&mut self.list);
        self.look();
        note
    }

    fn busy(&self) -> bool {
        Page::busy(&self.list)
    }

    fn settle(&mut self) {
        Page::woke(&mut self.list);
        self.look();
        // For snapshots: something is selected.
        self.busy_with_table(|t| t.click(table::Hit::Row(2)));
    }

    fn height(&self, area: Rect) -> f32 {
        match self.table.borrow().is_some() {
            true => area.h, // the table scrolls by itself
            false => self.list.height(area),
        }
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        if let Some((_, _, t)) = &*self.table.borrow() {
            let pane = self.pane(t);
            if let Some(h) = t.hit(self.below(area), pane.as_ref(), x, y) {
                return Some(match h {
                    table::Hit::Column(i) => COLUMN + i,
                    table::Hit::Action(i) => ACTION + i,
                    table::Hit::Row(i) => LINE + i,
                });
            }
        }
        self.list.hit(area, x, y)
    }

    fn typing(&self) -> Option<usize> {
        self.list.typing()
    }

    fn is_field(&self, hit: usize) -> bool {
        self.list.is_field(hit)
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        self.list.nudge(hit, by, area)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        let note = match table_hit(hit) {
            Some(table::Hit::Action(i)) => {
                let key = self.busy_with_table(|t| t.selected.clone()).flatten();
                if let Some(k) = key {
                    self.list.source.action(&k, i, win);
                }
                self.list.reload();
                None
            }
            Some(h) => {
                self.busy_with_table(|t| t.click(h));
                None
            }
            None => Page::click(&mut self.list, hit, win),
        };
        self.look();
        note
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let note = Page::typed(&mut self.list, c)?;
        self.look();
        Some(note)
    }

    fn pasted(&mut self, text: &str) {
        Page::pasted(&mut self.list, text);
        self.look();
    }

    fn wheel(&mut self, notches: f32, area: Rect) -> bool {
        let below = self.below(area);
        self.busy_with_table(|t| t.wheel(notches, below)).is_some()
    }

    fn click_away(&mut self) {
        self.list.source.form.focus = None;
        self.list.reload();
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        if let Some((_, _, t)) = &mut *self.table.borrow_mut() {
            t.hover = hover.and_then(table_hit);
            let pane = self.pane(t);
            t.draw(c, r, self.below(area), pane.as_ref(), &|_| None);
        }
        self.list.draw(c, r, area, view, hover);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        assert_eq!(networks(i32::MAX), "All");
        assert_eq!(networks(PRIVATE | DOMAIN), "Private, Work");
        assert_eq!(stem(r"C:\Game\game.exe"), "game");
        let r = Rule {
            incoming: true,
            local_ports: "80,443".into(),
            remote_ports: "*".into(),
            ..Default::default()
        };
        assert_eq!(ports(&r), "80, 443");
        assert_eq!(
            ports(&Rule {
                incoming: false,
                ..r
            }),
            "Any"
        );
        assert_eq!(table_hit(LINE + 5), Some(table::Hit::Row(5)));
        assert_eq!(table_hit(ACTION + 1), Some(table::Hit::Action(1)));
        assert_eq!(table_hit(COLUMN), Some(table::Hit::Column(0)));
        assert_eq!(table_hit(PART), None);
    }
}
