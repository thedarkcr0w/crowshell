//! Settings > Wi-Fi: the radio on or off, the networks in range with signal and security,
//! connecting (a saved network at once, a new or hidden one with its password typed here),
//! disconnecting, and forgetting (two clicks), also of saved networks that are not in range.
//!
//! The WLAN and radio calls wait on Windows services, so they run off this thread. After a
//! scan or a connect the worker itself waits the few seconds Windows needs before reading
//! again: no timers on the window.

use std::time::{Duration, Instant};

use crow_win32::Win;
use crow_win32::wifi::{self, Network, Security, Wifi};

use crate::page::{
    Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, button, choice, primary,
};

const RADIO: usize = 1;
const SCAN: usize = 2;
const HIDDEN: usize = 3;
const CANCEL: usize = 4;
const JOIN: usize = 5;
const SHOW: usize = 6;
/// The text boxes.
const BOX: usize = 10;
/// The kinds of security of a hidden network, by their place in [`KINDS`].
const KIND: usize = 20;
/// Network `i`'s main button is `MAIN + i`, and so on.
const MAIN: usize = 100;
const FORGET: usize = 400;
const SAVED: usize = 700;

const NAME: usize = 0;
const PASSWORD: usize = 1;

const KINDS: [(Security, &str); 3] = [
    (Security::Wpa2Personal, "WPA2"),
    (Security::Wpa3Personal, "WPA3"),
    (Security::Open, "No password"),
];

/// What the worker read.
struct State {
    radio: Result<Option<bool>, String>,
    adapter: Option<String>,
    networks: Result<Vec<Network>, String>,
    /// Saved networks, in range or not.
    saved: Vec<String>,
}

enum Msg {
    Read(State),
    Note(Note),
}

/// What is being typed for.
#[derive(Clone, PartialEq)]
enum Joining {
    Nothing,
    /// The password of the network of this name.
    Network(String),
    Hidden,
}

pub struct WifiPage {
    state: Option<State>,
    worker: Worker<Msg>,
    /// What the worker does.
    doing: &'static str,
    armed: Armed,
    joining: Joining,
    form: Form<2>,
    show: bool,
    /// The kind of security of the hidden network: an index into [`KINDS`].
    kind: usize,
}

fn read() -> State {
    let radio = wifi::radio_on().map_err(|e| e.message());
    let mut s = State {
        radio,
        adapter: None,
        networks: Ok(Vec::new()),
        saved: Vec::new(),
    };
    match Wifi::open() {
        Ok(Some(w)) => {
            // Off: the adapter answers "powered down", not a list.
            if !matches!(s.radio, Ok(Some(false))) {
                s.networks = w.networks().map_err(|e| e.message());
            }
            s.saved = w.profiles().unwrap_or_default();
            s.adapter = Some(w.adapter.clone());
        }
        Ok(None) => {}
        Err(e) => s.networks = Err(e.message()),
    }
    s
}

fn connected_to(w: &Wifi, ssid: &str) -> bool {
    w.networks()
        .is_ok_and(|v| v.iter().any(|n| n.connected && n.ssid == ssid))
}

/// Waits up to `limit` for the connection to `ssid` to come up; the result as a note.
fn wait_connected(w: &Wifi, ssid: &str, limit: Duration) -> (String, bool) {
    let start = Instant::now();
    while start.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(500));
        if connected_to(w, ssid) {
            return (format!("Connected to {ssid}"), false);
        }
    }
    (
        format!("Couldn't connect to {ssid}: check the password and the signal"),
        true,
    )
}

/// Asks for a connection and waits for it.
fn connect(ssid: &str, ask: impl FnOnce(&Wifi) -> crow_win32::Result<()>) -> Note {
    let w = Wifi::open().ok().flatten()?;
    Some(match ask(&w) {
        Ok(()) => wait_connected(&w, ssid, Duration::from_secs(15)),
        Err(e) => (format!("Couldn't connect: {}", e.message()), true),
    })
}

fn forget(profile: &str) -> Note {
    let w = Wifi::open().ok().flatten()?;
    Some(match w.forget(profile) {
        Ok(()) => (format!("Forgot {profile}"), false),
        Err(e) => (
            format!("{profile} was not forgotten: {}", e.message()),
            true,
        ),
    })
}

impl WifiPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            state: None,
            worker: Worker::new(win),
            doing: "",
            armed: Armed::default(),
            joining: Joining::Nothing,
            form: Form::default(),
            show: false,
            kind: 0,
        };
        p.refresh();
        p
    }

    /// For snapshots: shows `networks` as read, with the radio on.
    pub fn set_demo(&mut self, adapter: &str, networks: Vec<Network>, joining: Option<&str>) {
        self.worker.take();
        self.state = Some(State {
            radio: Ok(Some(true)),
            adapter: Some(adapter.into()),
            networks: Ok(networks),
            saved: vec!["Grandma's Wi-Fi".into()],
        });
        if let Some(j) = joining {
            self.start_joining(Joining::Network(j.into()));
            self.form.text[PASSWORD].0 = "hunter22".into();
        }
    }

    /// Runs `change`, then reads everything again.
    fn after(&mut self, doing: &'static str, change: impl FnOnce() -> Note + Send + 'static) {
        self.doing = doing;
        self.worker.then(move |r| {
            let note = change();
            r.send(Msg::Read(read()));
            r.send(Msg::Note(note));
        });
    }

    fn networks(&self) -> &[Network] {
        match &self.state {
            Some(State {
                networks: Ok(v), ..
            }) => v,
            _ => &[],
        }
    }

    /// Saved networks that are not in range.
    fn away(&self) -> Vec<String> {
        let near = |p: &String| {
            let mut n = self.networks().iter();
            n.any(|n| n.profile.as_ref() == Some(p))
        };
        let saved = self.state.iter().flat_map(|s| &s.saved);
        saved.filter(|p| !near(p)).cloned().collect()
    }

    fn radio(&self) -> Option<bool> {
        self.state.as_ref()?.radio.as_ref().ok().copied()?
    }

    fn start_joining(&mut self, what: Joining) {
        self.form.clear();
        self.form.focus = Some(match what {
            Joining::Hidden => NAME,
            _ => PASSWORD,
        });
        self.show = false;
        self.joining = what;
    }

    fn stop_joining(&mut self) {
        self.form.clear();
        self.joining = Joining::Nothing;
    }

    /// Saves the typed password as a profile and connects.
    fn join(&mut self) -> Note {
        let password = self.form.get(PASSWORD).to_string();
        match self.joining.clone() {
            Joining::Nothing => {}
            Joining::Network(ssid) => {
                let found = self.networks().iter().find(|n| n.ssid == ssid).cloned();
                let Some(n) = found else {
                    self.stop_joining();
                    return None;
                };
                // Checked here first, so a short password is a message, not a round trip.
                if let Err(m) = wifi::profile_xml(&n.ssid, n.security, &password) {
                    return Some((m, true));
                }
                self.stop_joining();
                self.after("Connecting\u{2026}", move || {
                    connect(&n.ssid, |w| w.connect_new(&n, &password))
                });
            }
            Joining::Hidden => {
                let ssid = self.form.get(NAME).trim().to_string();
                let security = KINDS[self.kind].0;
                if let Err(m) = wifi::hidden_profile_xml(&ssid, security, &password) {
                    return Some((m, true));
                }
                self.stop_joining();
                self.after("Connecting\u{2026}", move || {
                    connect(&ssid, |w| w.connect_hidden(&ssid, security, &password))
                });
            }
        }
        None
    }

    /// A network's main button.
    fn main(&mut self, i: usize) -> Note {
        let n = self.networks().get(i)?.clone();
        if n.connected {
            self.after("Disconnecting\u{2026}", move || {
                let w = Wifi::open().ok().flatten()?;
                Some(match w.disconnect() {
                    Ok(()) => (format!("Disconnected from {}", n.ssid), false),
                    Err(e) => (format!("Still connected: {}", e.message()), true),
                })
            });
        } else if let Some(profile) = n.profile.clone() {
            self.after("Connecting\u{2026}", move || {
                connect(&n.ssid, |w| w.connect(&profile))
            });
        } else if n.security.needs_password() {
            self.start_joining(Joining::Network(n.ssid));
        } else {
            self.after("Connecting\u{2026}", move || {
                connect(&n.ssid, |w| w.connect_new(&n, ""))
            });
        }
        None
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(s) => self.state = Some(s),
                Msg::Note(n) => note = n,
            }
        }
        if !self.worker.busy() {
            self.doing = "";
        }
        note
    }

    fn password_row(&self, title: String) -> Row {
        let mut field = self.form.field(PASSWORD, "Password", BOX + PASSWORD, 220.0);
        field.secret = !self.show;
        let show = if self.show { "Hide" } else { "Show" };
        Row::new('\u{E8D7}', title, "").field(field).with(vec![
            button(show, SHOW),
            button("Cancel", CANCEL),
            primary("Join", JOIN),
        ])
    }

    fn network_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (i, n) in self.networks().iter().enumerate() {
            let mut sub = String::new();
            if n.connected {
                sub.push_str("Connected \u{B7} ");
            } else if n.profile.is_some() {
                sub.push_str("Saved \u{B7} ");
            }
            sub.push_str(n.security.label());
            sub.push_str(&format!(" \u{B7} {}% signal", n.signal));
            if n.access_points > 1 {
                sub.push_str(&format!(" \u{B7} {} access points", n.access_points));
            }
            let joinable = n.profile.is_some()
                || n.security.needs_password()
                || matches!(n.security, Security::Open | Security::EnhancedOpen);
            let mut buttons = Vec::new();
            if n.profile.is_some() {
                buttons.push(self.armed.button("Forget", FORGET + i));
            }
            if n.connected {
                buttons.push(button("Disconnect", MAIN + i));
            } else if joinable {
                buttons.push(primary("Connect", MAIN + i));
            } else {
                sub.push_str(" \u{B7} joined with a work sign-in, which can't be typed here");
            }
            let glyph = match n.signal {
                0..=24 => '\u{E872}',
                25..=49 => '\u{E873}',
                50..=74 => '\u{E874}',
                _ => '\u{E701}',
            };
            let tone = if n.connected { Tone::Good } else { Tone::Plain };
            rows.push(Row::new(glyph, &n.ssid, sub).tone(tone).with(buttons));
            if self.joining == Joining::Network(n.ssid.clone()) {
                rows.push(self.password_row(format!("Password of {}", n.ssid)));
            }
        }
        if rows.is_empty() {
            let title = match (&self.state, self.radio()) {
                (None, _) => "Reading\u{2026}",
                (
                    Some(State {
                        networks: Err(_), ..
                    }),
                    _,
                ) => "The networks can't be read",
                (_, Some(false)) => "Turn Wi-Fi on to see networks",
                _ => "None in range",
            };
            rows.push(Row::new('\u{E701}', title, ""));
        }
        rows
    }

    fn hidden_rows(&self) -> Vec<Row> {
        if self.joining != Joining::Hidden {
            let row = Row::new(
                '\u{E890}',
                "Hidden network",
                "One that doesn't show its name: you type it",
            );
            return vec![row.with(vec![button("Join", HIDDEN)])];
        }
        let name = self.form.field(NAME, "Network name", BOX + NAME, 260.0);
        let mut first = Row::new('\u{E890}', "Name", "Capitals matter").field(name);
        let open = KINDS[self.kind].0 == Security::Open;
        if open {
            first.buttons = vec![button("Cancel", CANCEL), primary("Join", JOIN)];
        }
        let kinds = KINDS
            .iter()
            .enumerate()
            .map(|(i, k)| choice(k.1, i == self.kind, KIND + i))
            .collect();
        let mut rows = vec![
            first,
            Row::new('\u{E72E}', "Security", "As its router is set up").with(kinds),
        ];
        if !open {
            rows.push(self.password_row("Password".into()));
        }
        rows
    }
}

impl Source for WifiPage {
    fn refresh(&mut self) {
        if !self.worker.busy() {
            self.doing = "Reading\u{2026}";
        }
        self.worker.run(|r| r.send(Msg::Read(read())));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let mut tone = Tone::Plain;
        let sub = match &self.state {
            _ if !self.doing.is_empty() => self.doing.to_string(),
            None => "Reading\u{2026}".into(),
            Some(s) => {
                let adapter = s.adapter.clone().unwrap_or_default();
                match (&s.radio, &s.networks) {
                    (_, Err(e)) | (Err(e), _) => {
                        tone = Tone::Danger;
                        format!("Can't be read: {e}")
                    }
                    (Ok(Some(true)), _) => {
                        let on = self.networks().iter().find(|n| n.connected);
                        match on {
                            Some(n) => format!("Connected to {} \u{B7} {adapter}", n.ssid),
                            None => format!("On, not connected \u{B7} {adapter}"),
                        }
                    }
                    (Ok(Some(false)), _) => format!("Off \u{B7} {adapter}"),
                    (Ok(None), _) if s.adapter.is_none() => "This PC has no Wi-Fi".into(),
                    (Ok(None), _) => adapter,
                }
            }
        };
        let mut radio = Row::new('\u{E701}', "Wi-Fi", sub).tone(tone);
        let on = self.radio();
        if let Some(on) = on {
            radio = radio.switched(on, RADIO);
        }
        if on == Some(true) {
            radio = radio.with(vec![button("Look again", SCAN)]);
        }
        let mut groups = vec![Group::new("", vec![radio])];
        if self.state.as_ref().is_some_and(|s| s.adapter.is_none()) {
            return groups;
        }
        let mut rows = self.network_rows();
        if on != Some(false) {
            rows.extend(self.hidden_rows());
        }
        groups.push(Group::new("Networks in range", rows));
        let away: Vec<Row> = self
            .away()
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                Row::new('\u{E701}', p, "Saved \u{B7} joined when it is in range")
                    .with(vec![self.armed.button("Forget", SAVED + i)])
            })
            .collect();
        if !away.is_empty() {
            groups.push(Group::new("Saved networks", away));
        }
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            RADIO => {
                let on = !self.radio()?;
                self.stop_joining();
                let doing = if on {
                    "Turning on\u{2026}"
                } else {
                    "Turning off\u{2026}"
                };
                self.after(doing, move || match wifi::set_radio(on) {
                    Ok(()) => {
                        if on {
                            // The adapter needs a moment before it lists anything.
                            std::thread::sleep(Duration::from_secs(3));
                        }
                        None
                    }
                    Err(e) => Some((format!("Wi-Fi stays as it is: {}", e.message()), true)),
                });
            }
            SCAN => self.after("Looking for networks\u{2026}", || {
                let w = Wifi::open().ok().flatten()?;
                match w.scan() {
                    Ok(()) => {
                        std::thread::sleep(Duration::from_secs(4));
                        None
                    }
                    Err(e) => Some((format!("Can't look for networks: {}", e.message()), true)),
                }
            }),
            HIDDEN => self.start_joining(Joining::Hidden),
            CANCEL => self.stop_joining(),
            JOIN => return self.join(),
            SHOW => self.show = !self.show,
            id if id >= SAVED => {
                let p = self.away().get(id - SAVED)?.clone();
                if self.armed.click(id, win) {
                    self.after("Forgetting\u{2026}", move || forget(&p));
                }
            }
            id if id >= FORGET => {
                let p = self.networks().get(id - FORGET)?.profile.clone()?;
                if self.armed.click(id, win) {
                    self.after("Forgetting\u{2026}", move || forget(&p));
                }
            }
            id if id >= MAIN => return self.main(id - MAIN),
            id if id >= KIND => {
                self.kind = (id - KIND).min(KINDS.len() - 1);
            }
            id => self.form.focus = id.checked_sub(BOX),
        }
        None
    }

    fn typed(&mut self, c: char, _: Win) -> Option<Note> {
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => {
                if matches!(self.joining, Joining::Network(_)) {
                    self.form.focus = Some(PASSWORD); // the only one there is
                }
                Some(None)
            }
            Typed::Done => Some(self.join()),
            Typed::Left => {
                self.stop_joining();
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}
