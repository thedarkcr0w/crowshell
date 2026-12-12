//! Settings > Bluetooth & devices: Bluetooth on or off, adding a device (what is nearby is
//! listed here, and the PIN is asked for here), the paired devices and removing one.
//!
//! The WinRT calls wait for the radio and the devices, so they run off this thread.

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use crow_win32::bluetooth::{self, Device};
use crow_win32::pairing::{self, Answer, Near, Search, Seen, Wants};
use crow_win32::{Win, ownpage};

use crate::page::{
    Armed, Form, Group, Note, Reply, Row, Source, Tone, Typed, Worker, button, primary, reply,
};

const RADIO: usize = 1;
const ADD: usize = 2;
const YES: usize = 3;
const NO: usize = 4;
const PIN: usize = 5;
const PRINTERS: usize = 6;
const SEND: usize = 7;
const RECEIVE: usize = 8;
const QUICK: usize = 9;
/// Device nearby `i` is `NEAR + i`, paired device `i` is `PAIRED + i`.
const NEAR: usize = 100;
const PAIRED: usize = 1000;

/// A question is not waited for longer than this.
const PATIENCE: Duration = Duration::from_secs(90);

struct State {
    radio: Result<Option<bool>, String>,
    devices: Result<Vec<Device>, String>,
}

/// From the search and from pairing.
enum Event {
    Seen(Seen),
    Asked(Wants),
}

enum Msg {
    Read(State),
    Note(Note),
}

/// A device being paired.
struct Pairing {
    name: String,
    wants: Option<Wants>,
    answer: Sender<Answer>,
}

pub struct BluetoothPage {
    state: Option<State>,
    worker: Worker<Msg>,
    armed: Armed,
    /// Looking for devices; `None` while nothing is added.
    search: Option<Search>,
    near: Vec<Near>,
    pairing: Option<Pairing>,
    pin: Form<1>,
    events: (Reply<Event>, Receiver<Event>),
}

fn read() -> State {
    State {
        radio: bluetooth::radio_on().map_err(|e| e.message()),
        devices: bluetooth::paired().map_err(|e| e.message()),
    }
}

impl BluetoothPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            state: None,
            worker: Worker::new(win),
            armed: Armed::default(),
            search: None,
            near: Vec::new(),
            pairing: None,
            pin: Form::default(),
            events: reply(win),
        };
        p.refresh();
        p
    }

    /// For snapshots: devices nearby, one of which asks something.
    pub fn demo(&mut self, wants: Wants) {
        self.pairing = Some(Pairing {
            name: "Crow Headphones".into(),
            wants: Some(wants),
            answer: channel().0,
        });
        self.pin.focus = Some(0);
    }

    /// Runs `change`, then reads everything again.
    fn after(&mut self, change: impl FnOnce() -> Note + Send + 'static) {
        self.worker.then(move |r| {
            let note = change();
            r.send(Msg::Read(read()));
            r.send(Msg::Note(note));
        });
    }

    fn devices(&self) -> &[Device] {
        match &self.state {
            Some(State { devices: Ok(v), .. }) => v,
            _ => &[],
        }
    }

    fn radio(&self) -> Option<bool> {
        self.state.as_ref()?.radio.as_ref().ok().copied()?
    }

    fn look(&mut self) -> Note {
        self.near.clear();
        let to = self.events.0.clone();
        match Search::start(move |s| to.send(Event::Seen(s))) {
            Ok(s) => {
                self.search = Some(s);
                None
            }
            Err(e) => Some((format!("Can't look for devices: {}", e.message()), true)),
        }
    }

    fn pair(&mut self, i: usize) {
        let Some(device) = self.near.get(i).cloned() else {
            return;
        };
        if self.pairing.is_some() {
            return;
        }
        // Looking and pairing at once disturb each other.
        self.search = None;
        let (tx, rx) = channel();
        self.pairing = Some(Pairing {
            name: shown_name(&device),
            wants: None,
            answer: tx,
        });
        let name = shown_name(&device);
        let events = self.events.0.clone();
        let answers = Mutex::new(rx);
        self.after(move || {
            let done = pairing::pair(&device, move |wants| {
                let told = matches!(wants, Wants::TypeThere(_));
                events.send(Event::Asked(wants));
                if told {
                    return Answer::Yes;
                }
                let Ok(rx) = answers.lock() else {
                    return Answer::No;
                };
                rx.recv_timeout(PATIENCE).unwrap_or(Answer::No)
            });
            Some(match done {
                Ok(()) => (format!("{name} was added"), false),
                Err(e) => (format!("{name} was not added: {e}"), true),
            })
        });
    }

    fn answer(&mut self, yes: bool) {
        let Some(p) = &mut self.pairing else { return };
        let a = match (yes, p.wants.take()) {
            (false, _) => Answer::No,
            (true, Some(Wants::Pin)) => Answer::Pin(self.pin.get(0).trim().into()),
            (true, _) => Answer::Yes,
        };
        self.pin.clear();
        let _ = p.answer.send(a);
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(s) => self.state = Some(s),
                Msg::Note(n) => {
                    if self.pairing.take().is_some() {
                        self.near.clear();
                    }
                    note = n;
                }
            }
        }
        for e in self.events.1.try_iter() {
            match e {
                Event::Asked(w) => {
                    if w == Wants::Pin {
                        self.pin.focus = Some(0);
                    }
                    if let Some(p) = &mut self.pairing {
                        p.wants = Some(w);
                    }
                }
                Event::Seen(s) => seen(&mut self.near, s),
            }
        }
        note
    }

    fn add_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        if let Some(p) = &self.pairing {
            let name = &p.name;
            rows.push(match &p.wants {
                None => Row::new(
                    '\u{E702}',
                    format!("Adding {name}"),
                    "Waiting for it\u{2026}",
                ),
                Some(Wants::Yes) => Row::new(
                    '\u{E702}',
                    format!("Add {name}?"),
                    "It can then connect whenever Bluetooth is on",
                )
                .with(vec![button("Cancel", NO), primary("Add", YES)]),
                Some(Wants::SamePin(pin)) => Row::new(
                    '\u{E702}',
                    format!("Does {name} show {pin}?"),
                    "Say yes there too, if it asks",
                )
                .with(vec![button("No", NO), primary("Yes", YES)]),
                Some(Wants::TypeThere(pin)) => Row::new(
                    '\u{E702}',
                    format!("Type {pin} on {name}, then Enter"),
                    "That shows it is yours",
                ),
                Some(Wants::Pin) => {
                    let field = self.pin.field(0, "PIN", PIN, 140.0);
                    Row::new(
                        '\u{E702}',
                        format!("The PIN of {name}"),
                        "It shows one, or it is in its manual (often 0000)",
                    )
                    .field(field)
                    .with(vec![button("Cancel", NO), primary("Add", YES)])
                }
            });
            return rows;
        }
        let looking = self.search.is_some();
        let (sub, b) = if looking {
            let sub = "Looking\u{2026} Put the device in pairing mode: it shows up below";
            (sub, button("Stop", ADD))
        } else {
            let sub = "Headphones, a controller, a keyboard, a phone\u{2026}";
            (sub, primary("Add device", ADD))
        };
        let mut add = Row::new('\u{E710}', "Add a device", sub);
        if self.radio() == Some(true) {
            add = add.with(vec![b]);
        } else {
            add.sub = "Turn Bluetooth on first".into();
        }
        rows.push(add);
        for (i, d) in self.near.iter().enumerate() {
            // Nameless ones are beacons and the like.
            if d.name.is_empty() {
                continue;
            }
            let kind = if d.low_energy {
                "Bluetooth Low Energy"
            } else {
                "Bluetooth"
            };
            rows.push(Row::new('\u{E702}', &d.name, kind).with(vec![primary("Pair", NEAR + i)]));
        }
        rows
    }
}

fn shown_name(d: &Near) -> String {
    if d.name.is_empty() {
        "the device".into()
    } else {
        d.name.clone()
    }
}

/// Keeps the list of devices nearby. One that speaks both kinds of Bluetooth is listed once,
/// as the classic one.
fn seen(near: &mut Vec<Near>, s: Seen) {
    match s {
        Seen::Found(d) => {
            let same = |n: &Near| !n.name.is_empty() && n.name == d.name;
            match near.iter_mut().find(|n| n.id == d.id || same(n)) {
                Some(n) if n.low_energy => *n = d,
                Some(_) => {}
                None => near.push(d),
            }
        }
        Seen::Named(id, name) => {
            if let Some(n) = near.iter_mut().find(|n| n.id == id) {
                n.name = name;
            }
        }
        Seen::Gone(id) => near.retain(|n| n.id != id),
        Seen::Done => {}
    }
}

impl Source for BluetoothPage {
    fn refresh(&mut self) {
        if self.pairing.is_none() {
            self.worker.run(|r| r.send(Msg::Read(read())));
        }
    }

    // A device that is being paired asks here.
    fn busy(&self) -> bool {
        self.pairing.is_some()
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn groups(&mut self) -> Vec<Group> {
        let (sub, tone) = match self.state.as_ref().map(|s| &s.radio) {
            None => ("Reading\u{2026}".to_string(), Tone::Plain),
            Some(Ok(Some(true))) => ("On: devices can connect".into(), Tone::Plain),
            Some(Ok(Some(false))) => ("Off".into(), Tone::Plain),
            Some(Ok(None)) => ("This PC has no Bluetooth".into(), Tone::Plain),
            Some(Err(e)) => (format!("Can't be read: {e}"), Tone::Danger),
        };
        let mut radio = Row::new('\u{E702}', "Bluetooth", sub).tone(tone);
        if let Some(on) = self.radio() {
            radio = radio.switched(on, RADIO);
        }
        let mut top = vec![radio];
        top.extend(self.add_rows());

        let mut rows: Vec<Row> = self
            .devices()
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let (status, tone) = match d.connected {
                    Some(true) => ("Connected", Tone::Good),
                    Some(false) => ("Paired, not connected", Tone::Plain),
                    None => ("Paired", Tone::Plain),
                };
                let glyph = if d.low_energy { '\u{E8EA}' } else { '\u{E702}' };
                Row::new(glyph, &d.name, status)
                    .tone(tone)
                    .with(vec![self.armed.button("Remove", PAIRED + i)])
            })
            .collect();
        if rows.is_empty() {
            let (title, sub) = match &self.state {
                None => ("Reading\u{2026}", String::new()),
                Some(State {
                    devices: Err(e), ..
                }) => ("Paired devices can't be read", e.clone()),
                _ => ("None yet", String::new()),
            };
            rows.push(Row::new('\u{E702}', title, sub));
        }
        let printers = Row::new('\u{E749}', "Printers", "Add one, see what is being printed");
        vec![
            Group::new("", top),
            Group::new("Paired devices", rows),
            Group::new(
                "Other devices",
                vec![
                    Row::new(
                        '\u{E702}',
                        "Files by Bluetooth",
                        "To or from a phone, in Windows' own window",
                    )
                    .with(vec![button("Send", SEND), button("Receive", RECEIVE)]),
                    printers.with(vec![button("Printers", PRINTERS)]),
                    Row::new(
                        '\u{E7E7}',
                        "Offer devices that are near",
                        "A notification when a device nearby is ready to pair (Swift Pair)",
                    )
                    .switched(ownpage::QUICK_PAIR.on(), QUICK),
                ],
            ),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            RADIO => {
                let on = !self.radio()?;
                self.search = None;
                self.after(move || {
                    let e = bluetooth::set_radio(on).err()?;
                    Some((format!("Bluetooth stays as it is: {}", e.message()), true))
                });
            }
            ADD if self.search.is_some() => self.search = None,
            ADD => return self.look(),
            YES => self.answer(true),
            NO => self.answer(false),
            PIN => self.pin.focus = Some(0),
            PRINTERS => crate::go(win, crate::SEC_PRINTERS),
            QUICK => return crate::owned::said(ownpage::QUICK_PAIR.flip()),
            SEND | RECEIVE => {
                let exe = crow_win32::elevated::system32("fsquirt.exe");
                let args = if id == SEND { "-send" } else { "-receive" };
                let e = crow_win32::shell::run(&exe, args).err()?;
                return Some((format!("Can't open it: {}", e.message()), true));
            }
            id if id >= PAIRED => {
                let d = self.devices().get(id - PAIRED)?.clone();
                if self.armed.click(id, win) {
                    self.after(move || {
                        Some(match bluetooth::unpair(&d.id) {
                            Ok(true) => (format!("Removed {}", d.name), false),
                            Ok(false) => (format!("Windows didn't remove {}", d.name), true),
                            Err(e) => {
                                (format!("{} was not removed: {}", d.name, e.message()), true)
                            }
                        })
                    });
                }
            }
            id => self.pair(id.checked_sub(NEAR)?),
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.pin.typed(c) {
            Typed::Nothing => return None,
            Typed::Changed => {}
            Typed::Done => self.answer(true),
            Typed::Left => self.answer(false),
        }
        Some(None)
    }

    fn pasted(&mut self, text: &str) {
        self.pin.pasted(text);
    }
}

impl Drop for BluetoothPage {
    fn drop(&mut self) {
        // The page is left: the device is not kept waiting.
        self.answer(false);
    }
}
