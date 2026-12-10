//! Settings > Wi-Fi: the radio on or off, the networks in range with signal and security,
//! connecting (a saved network at once, a new or hidden one with its password typed here),
//! disconnecting, and forgetting (two clicks), also of saved networks that are not in range;
//! and how a saved network is joined: by itself or not, metered, under which hardware
//! address, before which others, and its password.
//!
//! The WLAN and radio calls wait on Windows services, so they run off this thread. After a
//! scan or a connect the worker itself waits the few seconds Windows needs before reading
//! again: no timers on the window.

use std::time::{Duration, Instant};

use crow_win32::wifi::saved::{Address, Air, Link, Saved};
use crow_win32::wifi::{self, Network, Security, Wifi};
use crow_win32::{Win, clipboard, elevation};

use crate::net_admin::{self, said};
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
/// Of the saved network whose details show.
const AUTO: usize = 40;
const METERED: usize = 41;
const ADDRESS: usize = 42;
const EARLIER: usize = 45;
const LATER: usize = 46;
const SHOW_PASSWORD: usize = 47;
const COPY_PASSWORD: usize = 48;
/// Network `i`'s main button is `MAIN + i`, and so on.
const MAIN: usize = 100;
const FORGET: usize = 400;
const SAVED: usize = 700;
/// The details of network `i` in range, and of saved one `i` that is not.
const OPEN: usize = 1000;
const OPEN_AWAY: usize = 1300;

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
    /// Saved networks, in range or not, in the order Windows tries them.
    saved: Vec<String>,
    /// The access points in range.
    air: Vec<Air>,
    /// The connection that is up.
    link: Option<Link>,
}

enum Msg {
    Read(State),
    /// How the network of this name is joined.
    Saved(String, Option<Saved>),
    Password(String, String),
    Note(Note),
}

/// The saved network whose details show.
#[derive(Default)]
struct Open {
    name: String,
    saved: Option<Saved>,
    /// Once it was asked for.
    password: Option<String>,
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
    open: Option<Open>,
}

/// Changes how a saved network is joined: by `f`, or as an administrator where that isn't
/// allowed.
fn change(what: &str, fields: &[&str], f: impl FnOnce(&Wifi) -> crow_win32::Result<()>) -> Note {
    let w = Wifi::open().ok().flatten()?;
    match f(&w) {
        Err(e) if elevation::denied(&e) => net_admin::change(what, fields, ""),
        r => net_admin::note(r, ""),
    }
}

fn read() -> State {
    let radio = wifi::radio_on().map_err(|e| e.message());
    let mut s = State {
        radio,
        adapter: None,
        networks: Ok(Vec::new()),
        saved: Vec::new(),
        air: Vec::new(),
        link: None,
    };
    match Wifi::open() {
        Ok(Some(w)) => {
            // Off: the adapter answers "powered down", not a list.
            if !matches!(s.radio, Ok(Some(false))) {
                s.networks = w.networks().map_err(|e| e.message());
                s.air = w.air().unwrap_or_default();
                s.link = w.link();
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
            open: None,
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
            saved: vec!["Crow's Nest".into(), "Grandma's Wi-Fi".into()],
            air: Vec::new(),
            link: None,
        });
        self.open = Some(Open {
            name: "Grandma's Wi-Fi".into(),
            saved: Some(Saved {
                auto: true,
                address: Address::Random,
                metered: Some(false),
                password: true,
            }),
            password: None,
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

    /// Shows the details of a saved network, or no longer.
    fn toggle(&mut self, name: String) {
        if self.open.as_ref().is_some_and(|o| o.name == name) {
            self.open = None;
            return;
        }
        self.open = Some(Open {
            name: name.clone(),
            ..Default::default()
        });
        self.worker.then(move |r| {
            let w = Wifi::open().ok().flatten();
            let saved = w.and_then(|w| w.saved(&name).ok());
            r.send(Msg::Saved(name, saved));
        });
    }

    /// Changes how the open network is joined, then reads it again.
    fn set(
        &mut self,
        what: &'static str,
        to: String,
        f: impl FnOnce(&Wifi, &str) -> crow_win32::Result<()> + Send + 'static,
    ) {
        let Some(o) = &self.open else { return };
        let name = o.name.clone();
        self.doing = "Changing it\u{2026}";
        self.worker.then(move |r| {
            let note = change(what, &[&name, &to], |w| f(w, &name));
            r.send(Msg::Read(read()));
            let w = Wifi::open().ok().flatten();
            let saved = w.and_then(|w| w.saved(&name).ok());
            r.send(Msg::Saved(name, saved));
            r.send(Msg::Note(note));
        });
    }

    /// Reads the open network's password, as an administrator where that is needed.
    fn ask_password(&mut self) {
        let Some(o) = &self.open else { return };
        let name = o.name.clone();
        self.doing = "Reading\u{2026}";
        self.worker.then(move |r| {
            let w = Wifi::open().ok().flatten();
            let mut found = w.and_then(|w| w.password(&name).ok()).flatten();
            let mut note = None;
            if found.is_none() {
                match net_admin::read("wifi-password", &[&name]) {
                    Ok(p) => found = Some(p),
                    Err(e) if crow_win32::elevated::cancelled(&e) => {}
                    Err(e) => {
                        note = Some((format!("It can't be read: {}", e.message()), true));
                    }
                }
            }
            if let Some(p) = found {
                r.send(Msg::Password(name, p));
            }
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
                Msg::Saved(name, s) => {
                    if let Some(o) = self.open.as_mut().filter(|o| o.name == name) {
                        o.saved = s;
                    }
                }
                Msg::Password(name, p) => {
                    if let Some(o) = self.open.as_mut().filter(|o| o.name == name) {
                        o.password = Some(p);
                    }
                }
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
            sub.push_str(&self.place(n));
            let joinable = n.profile.is_some()
                || n.security.needs_password()
                || matches!(n.security, Security::Open | Security::EnhancedOpen);
            let mut buttons = Vec::new();
            if let Some(p) = &n.profile {
                buttons.push(button(self.details_label(p), OPEN + i));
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
            rows.extend(n.profile.iter().flat_map(|p| self.details(p)));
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

    /// Where a network is on the air: " · 5 GHz, channel 36".
    fn place(&self, n: &Network) -> String {
        let Some(s) = &self.state else {
            return String::new();
        };
        let link = s.link.as_ref().filter(|_| n.connected);
        // The access point in use, or else the nearest.
        let at = s
            .air
            .iter()
            .filter(|a| a.ssid == n.ssid && !a.band.is_empty())
            .min_by_key(|a| link.is_none_or(|l| l.point != a.point));
        let mut text = String::new();
        if let Some(a) = at {
            text = format!(" \u{B7} {}, channel {}", a.band, a.channel);
        }
        if let Some(l) = link {
            text.push_str(&format!(
                " \u{B7} {}, {} Mbps in, {} out",
                l.kind, l.receive, l.send
            ));
        }
        text
    }

    fn details_label(&self, profile: &str) -> &'static str {
        match self.open.as_ref().is_some_and(|o| o.name == profile) {
            true => "Close",
            false => "Details",
        }
    }

    /// How a saved network is joined, while its details show.
    fn details(&self, profile: &str) -> Vec<Row> {
        let Some(o) = self.open.as_ref().filter(|o| o.name == profile) else {
            return Vec::new();
        };
        let Some(s) = &o.saved else {
            let busy = self.worker.busy();
            let title = if busy {
                "Reading\u{2026}"
            } else {
                "It can't be read"
            };
            return vec![Row::new('\u{E946}', title, "")];
        };
        let auto = Row::new(
            '\u{E71B}',
            "Connect by itself",
            "Whenever it is in range, and no better one is",
        );
        let metered = Row::new(
            '\u{E9D2}',
            "Metered",
            match s.metered {
                Some(_) => "Windows and programs hold back on it",
                None => {
                    "Windows and programs hold back on it (Windows doesn't say whether they do)"
                }
            },
        );
        let is = |a: Address| s.address == a;
        let address = Row::new(
            '\u{E8EC}',
            "Hardware address",
            "A made-up one, so that this PC isn't known by it elsewhere",
        )
        .with(vec![
            choice("This PC's", is(Address::Real), ADDRESS),
            choice("Made-up", is(Address::Random), ADDRESS + 1),
            choice("Another every day", is(Address::Daily), ADDRESS + 2),
        ]);
        let mut rows = vec![
            auto.switched(s.auto, AUTO),
            metered.switched(s.metered == Some(true), METERED),
            address,
        ];
        let all = self.state.iter().flat_map(|s| &s.saved);
        let (at, n) = (
            all.clone().position(|p| p == profile),
            self.state.iter().flat_map(|s| &s.saved).count(),
        );
        if let Some(at) = at.filter(|_| n > 1) {
            let sub = format!("Number {} of the {n} that are tried", at + 1);
            let mut buttons = Vec::new();
            if at > 0 {
                buttons.push(button("Earlier", EARLIER));
            }
            if at + 1 < n {
                buttons.push(button("Later", LATER));
            }
            rows.push(Row::new('\u{E8CB}', "When several are in range", sub).with(buttons));
        }
        if s.password {
            let row = |sub: &str| Row::new('\u{E8D7}', "Password", sub);
            rows.push(match &o.password {
                Some(p) => row(p).with(vec![
                    button("Copy", COPY_PASSWORD),
                    button("Hide", SHOW_PASSWORD),
                ]),
                None => row("Saved. Whoever sees the screen sees it then")
                    .with(vec![self.armed.button("Show", SHOW_PASSWORD)]),
            });
        }
        rows
    }

    /// Where the open network is among the saved ones.
    fn tried(&self) -> Option<usize> {
        let o = self.open.as_ref()?;
        let saved = &self.state.as_ref()?.saved;
        saved.iter().position(|p| *p == o.name)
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
        let mut away: Vec<Row> = Vec::new();
        for (i, p) in self.away().into_iter().enumerate() {
            let buttons = vec![
                button(self.details_label(&p), OPEN_AWAY + i),
                self.armed.button("Forget", SAVED + i),
            ];
            let row = Row::new('\u{E701}', &p, "Saved \u{B7} joined when it is in range");
            away.push(row.with(buttons));
            away.extend(self.details(&p));
        }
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
            AUTO => {
                let on = !self.open.as_ref()?.saved.as_ref()?.auto;
                self.set("wifi-auto", said(on).into(), move |w, n| w.set_auto(n, on));
            }
            METERED => {
                let on = self.open.as_ref()?.saved.as_ref()?.metered != Some(true);
                self.set("wifi-metered", said(on).into(), move |w, n| {
                    w.set_metered(n, on)
                });
            }
            ADDRESS..EARLIER => {
                let (to, name) = [
                    (Address::Real, "real"),
                    (Address::Random, "random"),
                    (Address::Daily, "daily"),
                ][id - ADDRESS];
                self.set("wifi-address", name.into(), move |w, n| {
                    w.set_address(n, to)
                });
            }
            EARLIER | LATER => {
                let at = self.tried()?;
                let to = match id {
                    EARLIER => at.checked_sub(1)?,
                    _ => at + 1,
                };
                self.set("wifi-place", to.to_string(), move |w, n| {
                    w.set_place(n, to as u32)
                });
            }
            SHOW_PASSWORD => {
                let o = self.open.as_mut()?;
                if o.password.take().is_none() && self.armed.click(id, win) {
                    self.ask_password();
                }
            }
            COPY_PASSWORD => {
                let p = self.open.as_ref()?.password.clone()?;
                return Some(match clipboard::set_text(win, &p) {
                    Ok(()) => ("Copied".into(), false),
                    Err(e) => (format!("Can't copy: {}", e.message()), true),
                });
            }
            id if id >= OPEN_AWAY => {
                let p = self.away().get(id - OPEN_AWAY)?.clone();
                self.toggle(p);
            }
            id if id >= OPEN => {
                let p = self.networks().get(id - OPEN)?.profile.clone()?;
                self.toggle(p);
            }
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

    fn typed(&mut self, c: char) -> Option<Note> {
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
