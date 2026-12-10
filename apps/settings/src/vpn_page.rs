//! Settings > VPN & proxy: the VPN and broadband connections (connect, disconnect, add,
//! remove), the proxy programs go through, and what programs kept of the web.

use crow_win32::Win;
use crow_win32::vpn::{self, Failure, Proxy, Vpn};

use crate::page::{
    Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, button, choice, primary,
};

const ADD: usize = 1;
const CANCEL: usize = 2;
const SAVE: usize = 3;
const PROXY: usize = 4;
const SAVE_PROXY: usize = 5;
const PHONE_BOOK: usize = 6;
const ADD_BROADBAND: usize = 7;
const LOCAL: usize = 8;
const DETECT: usize = 9;
/// The text boxes.
const BOX: usize = 10;
const SCRIPT_ON: usize = 25;
const CLEAR_PAGES: usize = 26;
const CLEAR_ALL: usize = 27;
/// The kinds of tunnel ([`vpn::TUNNELS`]).
const KIND: usize = 30;
/// Connection `i`'s buttons.
const MAIN: usize = 100;
const EDIT: usize = 200;
const REMOVE: usize = 300;

const NAME: usize = 0;
const SERVER: usize = 1;
const KEY: usize = 2;
const USER: usize = 3;
const PASSWORD: usize = 4;
const PROXY_SERVER: usize = 5;
const EXCEPT: usize = 6;
const SCRIPT: usize = 7;

const KINDS: [&str; 5] = ["Automatic", "IKEv2", "SSTP", "L2TP", "PPTP"];
const L2TP: usize = 3;

enum Msg {
    Read(Vec<Vpn>, Option<Proxy>),
    Note(Note),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Adding {
    Nothing,
    Vpn,
    Broadband,
}

pub struct VpnPage {
    list: Option<Vec<Vpn>>,
    proxy: Option<Proxy>,
    worker: Worker<Msg>,
    /// The connection that is being connected, disconnected or added.
    doing: Option<(String, &'static str)>,
    adding: Adding,
    kind: usize,
    form: Form<8>,
    armed: Armed,
}

fn read() -> Msg {
    Msg::Read(vpn::list(), vpn::proxy().ok())
}

/// What is typed about exceptions, without Windows' word for "what is here".
fn shown(except: &str) -> String {
    vpn::exceptions(except, false).replace(';', ", ")
}

fn local(p: &Proxy) -> bool {
    p.except.to_lowercase().contains("<local>")
}

impl VpnPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            list: None,
            proxy: None,
            worker: Worker::new(win),
            doing: None,
            adding: Adding::Nothing,
            kind: 0,
            form: Form::default(),
            armed: Armed::default(),
        };
        p.refresh();
        p
    }

    /// For snapshots: a connection being added.
    pub fn demo(&mut self) {
        self.take();
        self.list = Some(vec![
            Vpn {
                name: "Crow's Nest".into(),
                connected: true,
            },
            Vpn {
                name: "Work".into(),
                connected: false,
            },
        ]);
        self.adding = Adding::Vpn;
        self.kind = L2TP;
        self.form.focus = Some(NAME);
        self.form.text[NAME].0 = "Home".into();
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(l, p) => {
                    if self.form.focus.is_none_or(|f| f < PROXY_SERVER) {
                        self.fill(p.as_ref());
                    }
                    (self.list, self.proxy) = (Some(l), p);
                }
                Msg::Note(n) => {
                    self.doing = None;
                    note = n;
                }
            }
        }
        note
    }

    /// Writes what is set into the proxy's boxes.
    fn fill(&mut self, p: Option<&Proxy>) {
        let p = p.cloned().unwrap_or_default();
        self.form.text[PROXY_SERVER].0 = p.server;
        self.form.text[EXCEPT].0 = shown(&p.except);
        self.form.text[SCRIPT].0 = p.script;
    }

    /// Runs `change` for the connection `name`, then reads the list again.
    fn after(
        &mut self,
        name: &str,
        what: &'static str,
        change: impl FnOnce(&str) -> Note + Send + 'static,
    ) {
        self.doing = Some((name.into(), what));
        let name = name.to_string();
        self.worker.then(move |r| {
            let note = change(&name);
            r.send(read());
            r.send(Msg::Note(note));
        });
    }

    fn stop_adding(&mut self) {
        self.adding = Adding::Nothing;
        for b in &mut self.form.text[..PROXY_SERVER] {
            b.0.clear();
        }
        self.form.focus = None;
    }

    fn start_adding(&mut self, what: Adding) {
        self.stop_adding();
        self.adding = what;
        self.form.focus = Some(NAME);
    }

    fn add(&mut self) {
        let text: Vec<String> = (NAME..=PASSWORD)
            .map(|i| match i {
                PASSWORD => self.form.get(i).to_string(),
                _ => self.form.get(i).trim().to_string(),
            })
            .collect();
        let (what, kind) = (self.adding, self.kind);
        if text[NAME].is_empty() || what == Adding::Vpn && text[SERVER].is_empty() {
            return; // the boxes say what is missing
        }
        self.stop_adding();
        let name = text[NAME].clone();
        self.after(&name, "Adding\u{2026}", move |name| {
            let [_, server, key, user, password] = &text[..] else {
                return None;
            };
            let done = match what {
                Adding::Broadband => vpn::add_broadband(name, user, password),
                _ => vpn::add(name, server, kind, key, user, password),
            };
            Some(match done {
                Ok(()) => (format!("{name} was added"), false),
                Err(Failure::Said(e)) => (format!("{name} was not added: {e}"), true),
                Err(Failure::Asks) => (format!("{name} was added"), false),
            })
        });
    }

    /// Changes how programs get to the internet: what is set, as `f` changes it.
    fn set_proxy(&mut self, f: impl FnOnce(&mut Proxy)) -> Note {
        let mut p = self.proxy.clone()?;
        f(&mut p);
        self.form.focus = None;
        let r = vpn::set_proxy(&p);
        match r {
            Ok(()) => {
                self.fill(Some(&p));
                self.proxy = Some(p);
                None
            }
            Err(e) => Some((format!("The proxy was not changed: {}", e.message()), true)),
        }
    }

    fn typed_in(&self, i: usize) -> String {
        self.form.get(i).trim().to_string()
    }

    /// Takes what is typed in the proxy's boxes.
    fn save_proxy(&mut self) -> Note {
        let (server, script) = (self.typed_in(PROXY_SERVER), self.typed_in(SCRIPT));
        let except = self.typed_in(EXCEPT);
        self.set_proxy(|p| {
            p.except = vpn::exceptions(&except, local(p));
            p.on &= !server.is_empty();
            p.by_script &= !script.is_empty();
            (p.server, p.script) = (server, script);
        })
    }

    fn missing(&mut self, i: usize, what: &str) -> Note {
        self.form.focus = Some(i);
        Some((format!("Type the {what}'s address first"), true))
    }

    fn add_rows(&self) -> Vec<Row> {
        let line = |glyph, title: &str, i, hint: &str| {
            Row::new(glyph, title, "").field(self.form.field(i, hint, BOX + i, 320.0))
        };
        let vpn = Row::new(
            '\u{E710}',
            "Add a VPN",
            "With the address, name and password you were given",
        )
        .with(vec![primary("Add", ADD)]);
        let broadband = Row::new(
            '\u{E839}',
            "Add a broadband connection",
            "For a modem that wants your provider's name and password (PPPoE)",
        )
        .with(vec![button("Add", ADD_BROADBAND)]);
        let mut rows = Vec::new();
        match self.adding {
            Adding::Nothing => return vec![vpn, broadband],
            Adding::Broadband => rows.push(vpn),
            Adding::Vpn => {}
        }
        rows.push(line('\u{E8AC}', "Name", NAME, "What to call it"));
        if self.adding == Adding::Vpn {
            let kinds = KINDS
                .iter()
                .enumerate()
                .map(|(i, k)| choice(*k, i == self.kind, KIND + i))
                .collect();
            rows.push(line('\u{E774}', "Server", SERVER, "vpn.example.com"));
            rows.push(Row::new('\u{E705}', "Kind", "If you weren't told, Automatic").with(kinds));
            if self.kind == L2TP {
                rows.push(line('\u{E8D7}', "Shared key", KEY, "Pre-shared key"));
            }
        }
        rows.push(line('\u{E77B}', "User name", USER, "Yours there"));
        let mut last = line('\u{E8D7}', "Password", PASSWORD, "Yours there");
        last.field = last.field.map(|f| f.secret());
        rows.push(last.with(vec![button("Cancel", CANCEL), primary("Save", SAVE)]));
        if self.adding == Adding::Vpn {
            rows.push(broadband);
        }
        rows
    }

    fn proxy_rows(&self) -> Vec<Row> {
        let p = self.proxy.clone().unwrap_or_default();
        let field = |i, hint: &str| self.form.field(i, hint, BOX + i, 260.0);
        let save = |row: Row, changed: bool| match changed {
            true => row.with(vec![primary("Save", SAVE_PROXY)]),
            false => row,
        };
        let mut proxy = Row::new(
            '\u{E774}',
            "Proxy",
            "Programs that use Windows' settings go through it",
        )
        .field(field(PROXY_SERVER, "host:port"));
        proxy = save(proxy, p.on && p.server != self.typed_in(PROXY_SERVER));
        let except = Row::new(
            '\u{E8AB}',
            "Not for",
            "Websites that programs go to without it",
        )
        .field(field(EXCEPT, "*.example.com, 10.*"));
        let typed = vpn::exceptions(self.form.get(EXCEPT), false);
        let except = save(except, typed != vpn::exceptions(&p.except, false));
        let near = Row::new(
            '\u{E80F}',
            "Not for your own network",
            "Names without a dot in them",
        );
        let detect = Row::new(
            '\u{E721}',
            "Ask the network for a proxy",
            "Most have none. Windows comes with this on",
        );
        let script = Row::new(
            '\u{E943}',
            "Set by a script",
            "At the address you were given",
        )
        .field(field(SCRIPT, "http://example.com/proxy.pac"));
        let mut script = save(script, p.by_script && p.script != self.typed_in(SCRIPT));
        let mut rows = vec![proxy, except, near, detect];
        if self.proxy.is_some() {
            let on = [
                (p.on, PROXY),
                (false, 0),
                (local(&p), LOCAL),
                (p.detect, DETECT),
            ];
            rows = rows
                .into_iter()
                .zip(on)
                .map(|(r, (on, id))| if id == 0 { r } else { r.switched(on, id) })
                .collect();
            script = script.switched(p.by_script, SCRIPT_ON);
        }
        rows.push(script);
        rows
    }
}

impl Source for VpnPage {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(read()));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn busy(&self) -> bool {
        self.doing.is_some()
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let mut rows = Vec::new();
        for (i, v) in self.list.iter().flatten().enumerate() {
            let doing = self.doing.as_ref().filter(|d| d.0 == v.name);
            let (sub, tone) = match (doing, v.connected) {
                (Some(d), _) => (d.1, Tone::Warning),
                (None, true) => ("Connected", Tone::Good),
                (None, false) => ("Not connected", Tone::Plain),
            };
            let main = if v.connected {
                button("Disconnect", MAIN + i)
            } else {
                primary("Connect", MAIN + i)
            };
            let mut buttons = vec![button("Properties", EDIT + i)];
            if !v.connected {
                buttons.push(self.armed.button("Remove", REMOVE + i));
            }
            buttons.push(main);
            rows.push(Row::new('\u{E705}', &v.name, sub).tone(tone).with(buttons));
        }
        rows.extend(self.add_rows());
        let book = Row::new(
            '\u{E717}',
            "Windows' phone book",
            "A telephone modem, and everything else a connection can be told",
        );
        rows.push(book.with(vec![button("Open", PHONE_BOOK)]));

        let pages = Row::new(
            '\u{E8A5}',
            "Pages and pictures",
            "So that they are loaded anew",
        );
        let all = Row::new(
            '\u{E81C}',
            "Cookies and history as well",
            "Programs may ask you to sign in again",
        );
        vec![
            Group::new("VPN", rows),
            Group::new("Proxy", self.proxy_rows()),
            Group::new(
                "What programs kept of the web",
                vec![
                    pages.with(vec![button("Clear", CLEAR_PAGES)]),
                    all.with(vec![self.armed.button("Clear", CLEAR_ALL)]),
                ],
            )
            .about(
                "Of programs that show websites with Windows' own parts. Browsers such as \
                 Firefox and Chrome keep, and clear, theirs themselves.",
            ),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let vpn = |i: usize| self.list.as_ref()?.get(i).cloned();
        match id {
            ADD => self.start_adding(Adding::Vpn),
            ADD_BROADBAND => self.start_adding(Adding::Broadband),
            CANCEL => self.stop_adding(),
            SAVE => self.add(),
            PROXY => {
                let on = !self.proxy.as_ref()?.on;
                let server = self.typed_in(PROXY_SERVER);
                if on && server.is_empty() {
                    return self.missing(PROXY_SERVER, "proxy");
                }
                return self.set_proxy(|p| (p.on, p.server) = (on, server));
            }
            SCRIPT_ON => {
                let on = !self.proxy.as_ref()?.by_script;
                let script = self.typed_in(SCRIPT);
                if on && script.is_empty() {
                    return self.missing(SCRIPT, "script");
                }
                return self.set_proxy(|p| (p.by_script, p.script) = (on, script));
            }
            LOCAL => return self.set_proxy(|p| p.except = vpn::exceptions(&p.except, !local(p))),
            DETECT => return self.set_proxy(|p| p.detect = !p.detect),
            SAVE_PROXY => return self.save_proxy(),
            PHONE_BOOK => {
                let exe = crow_win32::elevated::system32("rasphone.exe");
                let e = crow_win32::shell::run(&exe, "").err()?;
                return Some((format!("Can't open it: {}", e.message()), true));
            }
            CLEAR_PAGES | CLEAR_ALL => {
                let all = id == CLEAR_ALL;
                if !all || self.armed.click(id, win) {
                    self.after("", "Clearing\u{2026}", move |_| {
                        let n = vpn::clear_web_cache(all);
                        Some((format!("{n} things were cleared"), false))
                    });
                }
            }
            id if id >= REMOVE => {
                let v = vpn(id - REMOVE)?;
                if self.armed.click(id, win) {
                    self.after(&v.name, "Removing\u{2026}", |name| {
                        match vpn::remove(name).err()? {
                            Failure::Said(e) => Some((format!("{name} stays: {e}"), true)),
                            Failure::Asks => None,
                        }
                    });
                }
            }
            id if id >= EDIT => {
                return vpn::dialog(&vpn(id - EDIT)?.name, true)
                    .err()
                    .map(|e| (format!("Can't open it: {}", e.message()), true));
            }
            id if id >= MAIN => {
                let v = vpn(id - MAIN)?;
                if v.connected {
                    self.after(
                        &v.name,
                        "Disconnecting\u{2026}",
                        |name| match vpn::disconnect(name).err()? {
                            Failure::Said(e) => Some((format!("{name}: {e}"), true)),
                            Failure::Asks => None,
                        },
                    );
                } else {
                    self.after(&v.name, "Connecting\u{2026}", |name| {
                        Some(match vpn::connect(name) {
                            Ok(()) => (format!("Connected to {name}"), false),
                            Err(Failure::Asks) => {
                                let _ = vpn::dialog(name, false);
                                (format!("{name} asks for your name and password"), false)
                            }
                            Err(Failure::Said(e)) => (format!("{name}: {e}"), true),
                        })
                    });
                }
            }
            id if id >= KIND => self.kind = (id - KIND).min(KINDS.len() - 1),
            id => self.form.focus = id.checked_sub(BOX).filter(|i| *i <= SCRIPT),
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let was = self.form.focus?;
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => {
                // Tab stays among the boxes that show.
                let vpn = self.adding == Adding::Vpn;
                let f = self.form.focus;
                self.form.focus = match f {
                    Some(f) if f == was => Some(f),
                    Some(SERVER) if !vpn => Some(USER),
                    Some(KEY) if self.kind != L2TP => Some(USER),
                    Some(PROXY_SERVER) if was == PASSWORD => Some(NAME),
                    Some(NAME) if was == SCRIPT => Some(PROXY_SERVER),
                    f => f,
                };
                Some(None)
            }
            Typed::Done => Some(match was {
                PROXY_SERVER if !self.typed_in(PROXY_SERVER).is_empty() => {
                    let server = self.typed_in(PROXY_SERVER);
                    self.set_proxy(|p| (p.on, p.server) = (true, server))
                }
                PROXY_SERVER.. => self.save_proxy(),
                _ => {
                    self.add();
                    None
                }
            }),
            Typed::Left => {
                if was < PROXY_SERVER {
                    self.stop_adding();
                } else {
                    let p = self.proxy.clone();
                    self.fill(p.as_ref());
                }
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}
