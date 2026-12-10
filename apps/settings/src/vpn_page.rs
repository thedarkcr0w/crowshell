//! Settings > VPN & proxy: the VPN connections (connect, disconnect, add, remove) and the
//! proxy programs go through.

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
const INTERNET: usize = 6;
/// The text boxes.
const BOX: usize = 10;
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

const KINDS: [&str; 5] = ["Automatic", "IKEv2", "SSTP", "L2TP", "PPTP"];
const L2TP: usize = 3;

enum Msg {
    Read(Vec<Vpn>, Option<Proxy>),
    Note(Note),
}

pub struct VpnPage {
    list: Option<Vec<Vpn>>,
    proxy: Option<Proxy>,
    worker: Worker<Msg>,
    /// The connection that is being connected, disconnected or added.
    doing: Option<(String, &'static str)>,
    adding: bool,
    kind: usize,
    form: Form<6>,
    armed: Armed,
}

fn read() -> Msg {
    Msg::Read(vpn::list(), vpn::proxy().ok())
}

impl VpnPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            list: None,
            proxy: None,
            worker: Worker::new(win),
            doing: None,
            adding: false,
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
        self.adding = true;
        self.kind = L2TP;
        self.form.focus = Some(NAME);
        self.form.text[NAME].0 = "Home".into();
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(l, p) => {
                    if self.form.focus != Some(PROXY_SERVER) {
                        let server = p.as_ref().map(|p| p.server.clone());
                        self.form.text[PROXY_SERVER].0 = server.unwrap_or_default();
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
        self.adding = false;
        for b in &mut self.form.text[..PROXY_SERVER] {
            b.0.clear();
        }
        self.form.focus = None;
    }

    fn add(&mut self) {
        let text: Vec<String> = (NAME..=PASSWORD)
            .map(|i| match i {
                PASSWORD => self.form.get(i).to_string(),
                _ => self.form.get(i).trim().to_string(),
            })
            .collect();
        let kind = self.kind;
        if text[NAME].is_empty() || text[SERVER].is_empty() {
            return; // the boxes say what is missing
        }
        self.stop_adding();
        let name = text[NAME].clone();
        self.after(&name, "Adding\u{2026}", move |name| {
            let [_, server, key, user, password] = &text[..] else {
                return None;
            };
            Some(match vpn::add(name, server, kind, key, user, password) {
                Ok(()) => (format!("{name} was added"), false),
                Err(Failure::Said(e)) => (format!("{name} was not added: {e}"), true),
                Err(Failure::Asks) => (format!("{name} was added"), false),
            })
        });
    }

    fn set_proxy(&mut self, on: bool) -> Note {
        let server = self.form.get(PROXY_SERVER).trim().to_string();
        if on && server.is_empty() {
            self.form.focus = Some(PROXY_SERVER);
            return Some(("Type the proxy's address first".into(), true));
        }
        let p = Proxy { on, server };
        let r = vpn::set_proxy(&p);
        self.form.focus = None;
        match r {
            Ok(()) => {
                self.proxy = Some(p);
                None
            }
            Err(e) => Some((format!("The proxy was not changed: {}", e.message()), true)),
        }
    }

    fn add_rows(&self) -> Vec<Row> {
        if !self.adding {
            let add = Row::new(
                '\u{E710}',
                "Add a VPN",
                "With the address, name and password you were given",
            );
            return vec![add.with(vec![primary("Add", ADD)])];
        }
        let line = |glyph, title: &str, i, hint: &str| {
            Row::new(glyph, title, "").field(self.form.field(i, hint, BOX + i, 320.0))
        };
        let kinds = KINDS
            .iter()
            .enumerate()
            .map(|(i, k)| choice(*k, i == self.kind, KIND + i))
            .collect();
        let mut rows = vec![
            line('\u{E8AC}', "Name", NAME, "What to call it"),
            line('\u{E774}', "Server", SERVER, "vpn.example.com"),
            Row::new('\u{E705}', "Kind", "If you weren't told, Automatic").with(kinds),
        ];
        if self.kind == L2TP {
            rows.push(line('\u{E8D7}', "Shared key", KEY, "Pre-shared key"));
        }
        rows.push(line('\u{E77B}', "User name", USER, "Yours there"));
        let mut last = line('\u{E8D7}', "Password", PASSWORD, "Yours there");
        last.field = last.field.map(|f| f.secret());
        rows.push(last.with(vec![button("Cancel", CANCEL), primary("Save", SAVE)]));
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

        let on = self.proxy.as_ref().is_some_and(|p| p.on);
        let saved = self.proxy.as_ref().map(|p| p.server.as_str());
        let mut proxy = Row::new(
            '\u{E774}',
            "Proxy",
            "Programs that use Windows' settings go through it",
        )
        .field(
            self.form
                .field(PROXY_SERVER, "host:port", BOX + PROXY_SERVER, 260.0),
        );
        if self.proxy.is_some() {
            proxy = proxy.switched(on, PROXY);
        }
        if on && saved != Some(self.form.get(PROXY_SERVER).trim()) {
            proxy = proxy.with(vec![primary("Save", SAVE_PROXY)]);
        }
        let more = Row::new(
            '\u{E713}',
            "Windows' Internet window",
            "Exceptions to the proxy, a script that sets it",
        );
        vec![
            Group::new("VPN", rows),
            Group::new(
                "Proxy",
                vec![proxy, more.with(vec![button("Open", INTERNET)])],
            ),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let vpn = |i: usize| self.list.as_ref()?.get(i).cloned();
        match id {
            ADD => {
                self.adding = true;
                self.form.focus = Some(NAME);
            }
            CANCEL => self.stop_adding(),
            SAVE => self.add(),
            PROXY => {
                let on = !self.proxy.as_ref()?.on;
                return self.set_proxy(on);
            }
            SAVE_PROXY => return self.set_proxy(true),
            INTERNET => {
                return crow_win32::shell::control_panel("inetcpl.cpl,,4")
                    .err()
                    .map(|e| (format!("Can't open it: {}", e.message()), true));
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
            id => self.form.focus = id.checked_sub(BOX),
        }
        None
    }

    fn typed(&mut self, c: char, _: Win) -> Option<Note> {
        let was = self.form.focus?;
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => {
                // Tab stays among the boxes that show.
                let f = self.form.focus;
                self.form.focus = match f {
                    Some(KEY) if was == SERVER && self.kind != L2TP => Some(USER),
                    _ if was == PROXY_SERVER => Some(PROXY_SERVER),
                    Some(PROXY_SERVER) => Some(NAME),
                    f => f,
                };
                Some(None)
            }
            Typed::Done if was == PROXY_SERVER => Some(self.set_proxy(true)),
            Typed::Done => {
                self.add();
                Some(None)
            }
            Typed::Left => {
                if was != PROXY_SERVER {
                    self.stop_adding();
                }
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}
