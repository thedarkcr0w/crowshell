//! What is below the devices and apps of Settings > Sound, and was in Windows' Sound window:
//! each device in detail (also those that are unplugged or turned off), what other sounds do
//! during calls, and the apps that listen.

use crow_win32::Win;
use crow_win32::endpoints::{self, Ear, Endpoint, Level, State};
use crow_win32::{elevated, sound};

use crate::page::{
    Armed, Form, Group, Note, Row, Slider, Source, Tone, Typed, Worker, as_administrator, button,
    choice,
};

const RENAME: usize = 1;
const NAME: usize = 2;
const BALANCE: usize = 3;
const LISTEN: usize = 4;
const EFFECTS: usize = 5;
const WINDOW: usize = 6;
const OFF: usize = 7;
const ON: usize = 8;
const RESET: usize = 9;
const DB: usize = 10;
const DUCK: usize = 20;
const SPEAKER: usize = 30;
const TEST: usize = 40;
const BOOST: usize = 50;
const OPEN: usize = 100;

const TICK_MS: u32 = 80;

/// Windows' numbers for what other sounds do during a call.
const DUCKS: [(u32, &str); 4] = [
    (3, "Stay as they are"),
    (2, "Half as loud"),
    (1, "Nearly silent"),
    (0, "Silent"),
];

/// What takes a moment to find out about a device.
struct Detail {
    id: String,
    formats: Vec<(u16, u32)>,
    spatial: Option<&'static str>,
    boosts: Vec<Level>,
}

enum Found {
    All(Vec<Endpoint>, Vec<String>),
    Detail(Detail),
    Done(Note),
}

pub struct More {
    list: Vec<Endpoint>,
    listening: Vec<String>,
    /// The device that is open.
    open: Option<String>,
    detail: Option<Detail>,
    name: Form<1>,
    ear: Option<Ear>,
    /// How loud it was a moment ago.
    peak: f32,
    armed: Armed,
    worker: Worker<Found>,
    win: Option<Win>,
}

fn failed(what: &str, e: crow_win32::Error) -> Note {
    Some((format!("{what}: {}", e.message()), true))
}

/// "16 or 24 bit at 44.1, 48 or 96 kHz".
fn formats_text(all: &[(u16, u32)]) -> String {
    let mut bits: Vec<String> = Vec::new();
    let mut rates: Vec<String> = Vec::new();
    for (b, r) in all {
        let (b, r) = (b.to_string(), (f64::from(*r) / 1000.0).to_string());
        if !bits.contains(&b) {
            bits.push(b);
        }
        if !rates.contains(&r) {
            rates.push(r);
        }
    }
    let or = |v: &[String]| match v {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} or {last}", first.join(", ")),
    };
    bits.sort_by_key(|b| b.parse::<u16>().unwrap_or(0));
    rates.sort_by(|a, b| {
        let n = |s: &str| s.parse::<f64>().unwrap_or(0.0);
        n(a).total_cmp(&n(b))
    });
    format!("{} bit at {} kHz", or(&bits), or(&rates))
}

fn balance_text(b: f32) -> String {
    let p = (b.abs() * 100.0).round();
    match () {
        _ if p == 0.0 => "Middle".into(),
        _ if b < 0.0 => format!("{p}% left"),
        _ => format!("{p}% right"),
    }
}

fn db_text(db: f32) -> String {
    format!("{db:.1} dB")
}

impl More {
    pub fn new(win: Option<Win>) -> Self {
        let mut m = Self {
            list: Vec::new(),
            listening: Vec::new(),
            open: None,
            detail: None,
            name: Form::default(),
            ear: None,
            peak: 0.0,
            armed: Armed::default(),
            worker: Worker::new(win),
            win,
        };
        m.refresh();
        m
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for f in self.worker.take() {
            match f {
                Found::All(list, listening) => {
                    self.list = list;
                    self.listening = listening;
                }
                Found::Detail(d) => self.detail = Some(d),
                Found::Done(n) => note = n.or(note),
            }
        }
        note
    }

    fn device(&self) -> Option<&Endpoint> {
        let id = self.open.as_ref()?;
        self.list.iter().find(|e| e.id == *id)
    }

    /// Opens a device's rows, or closes them.
    pub fn toggle(&mut self, i: usize) {
        let Some(e) = self.list.get(i) else { return };
        let id = e.id.clone();
        self.ear = None;
        self.detail = None;
        self.name.clear();
        if self.open.take().as_ref() == Some(&id) {
            return;
        }
        self.name.text[0].0 = e.short.clone();
        let (ready, output) = (e.state == State::Ready, e.output);
        self.open = Some(id.clone());
        self.hear(false);
        if ready {
            self.worker.then(move |r| {
                r.send(Found::Detail(Detail {
                    formats: endpoints::formats(&id).unwrap_or_default(),
                    spatial: output.then(|| endpoints::spatial(&id)).flatten(),
                    boosts: match output {
                        true => Vec::new(),
                        false => endpoints::levels_inside(&id),
                    },
                    id,
                }));
            });
        }
    }

    /// Looks at how loud the open microphone is.
    fn hear(&mut self, listen: bool) {
        self.ear = None;
        let Some(e) = self.device() else { return };
        if e.output || e.state != State::Ready {
            return;
        }
        // A picture of the page opens nothing.
        let Some(win) = self.win else { return };
        self.ear = Ear::new(&e.id, listen);
        self.peak = 0.0;
        win.set_timer(crate::TIMER_PAGE, TICK_MS);
    }

    /// One thing as an administrator, then reads the devices again.
    fn change(&mut self, what: &'static str, id: &str, value: &str, good: &'static str) {
        let q = elevated::quoted;
        let args = format!("--sound-device {what} {} {}", q(id), q(value));
        self.worker.then(move |r| {
            r.send(Found::Done(as_administrator(&args, good)));
            r.send(read());
        });
    }

    fn rename(&mut self) -> Note {
        let name = self.name.get(0).trim().to_string();
        let e = self.device()?;
        if name.is_empty() || name == e.short {
            return None;
        }
        let id = e.id.clone();
        self.name.focus = None;
        self.change("name", &id, &name, "The device was renamed");
        None
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (i, e) in self.list.iter().enumerate() {
            let open = self.open.as_ref() == Some(&e.id);
            let mut sub = match e.state {
                State::Ready if e.default => "In use".to_string(),
                State::Ready => "Ready".into(),
                State::Unplugged => "Nothing is plugged in".into(),
                State::Off => "Turned off".into(),
            };
            if let (Some((rate, bits, n)), State::Ready) = (e.format, e.state) {
                sub = format!("{sub} \u{B7} {}", sound::format_text(bits, rate, n));
            }
            let glyph = if e.output { '\u{E767}' } else { '\u{E720}' };
            let label = if open { "Close" } else { "Change" };
            let row = Row::new(glyph, &e.name, sub).with(vec![button(label, OPEN + i)]);
            rows.push(match e.state {
                State::Off => row.tone(Tone::Warning),
                _ => row,
            });
            if open {
                rows.extend(self.device_rows(e));
            }
        }
        if rows.is_empty() {
            rows.push(Row::new('\u{E767}', "No sound device", ""));
        }
        rows
    }

    fn device_rows(&self, e: &Endpoint) -> Vec<Row> {
        let mut rows = vec![
            Row::new('\u{E8AC}', "Name", "As apps show it")
                .field(self.name.field(0, "Name", NAME, 240.0))
                .with(vec![button("Rename", RENAME)]),
        ];
        let d = self.detail.as_ref().filter(|d| d.id == e.id);
        if e.state == State::Ready {
            self.level_rows(e, d, &mut rows);
        }
        if let Some(on) = e.effects {
            let sub = "What the sound card's maker added: bass, loudness, echo";
            rows.push(Row::new('\u{E9E9}', "Effects", sub).switched(on, EFFECTS));
        }
        if let Some(s) = d.and_then(|d| d.spatial) {
            let sub = format!("{s}. Windows lets only its own Settings change it");
            rows.push(Row::new('\u{E7F6}', "Spatial sound", sub));
        }
        if let Some((rate, bits, n)) = e.format {
            let sub = sound::format_text(bits, rate, n);
            let takes = match d {
                Some(d) if !d.formats.is_empty() => {
                    format!("The device takes {}", formats_text(&d.formats))
                }
                _ => "Programs can't change it; Windows' Sound window can".into(),
            };
            let title = match e.output {
                true => "Format and exclusive use",
                false => "Format, exclusive use, and hearing it on the speakers",
            };
            let row = Row::new('\u{E9D9}', title, sub).detail(takes);
            rows.push(row.with(vec![button("Windows' window", WINDOW)]));
        }
        rows.push(match e.state {
            State::Off if endpoints::can_turn_on(&e.id) => Row::new(
                '\u{E7E8}',
                "Use this device",
                "No app can use it while it is off",
            )
            .with(vec![button("Turn on", ON)]),
            State::Off => Row::new(
                '\u{E7E8}',
                "Use this device",
                "It was turned off in Windows' Sound window, which has to turn it on again",
            )
            .with(vec![button("Windows' window", WINDOW)]),
            _ => Row::new(
                '\u{E7E8}',
                "Use this device",
                "Turned off, it goes from every app's list of devices",
            )
            .with(vec![self.armed.button("Turn off", OFF)]),
        });
        rows
    }

    fn level_rows(&self, e: &Endpoint, d: Option<&Detail>, rows: &mut Vec<Row>) {
        let off = e.volume.is_some_and(|v| v.1);
        if let (Some((level, _)), Some((db, least, most))) = (e.volume, e.db) {
            let mut s = Slider::new(level, db_text(db), DB);
            s.off = off;
            let sub = format!("{least:.0} to {most:.0} dB");
            rows.push(Row::new('\u{E995}', "Level", sub).slider(s));
        }
        match e.channels.as_slice() {
            [] | [_] => {}
            [l, r] => {
                let b = endpoints::balance_of(*l, *r);
                let s = Slider::new((b + 1.0) / 2.0, balance_text(b), BALANCE);
                rows.push(Row::new('\u{E8AB}', "Balance", "Left and right").slider(s));
            }
            all => {
                for (i, v) in all.iter().enumerate() {
                    let name = endpoints::speaker(i, all.len());
                    let text = format!("{:.0}%", v * 100.0);
                    rows.push(Row::new('\u{E7F5}', name, "").slider(Slider::new(
                        *v,
                        text,
                        SPEAKER + i,
                    )));
                }
            }
        }
        if e.output {
            let n = e.format.map_or(2, |f| usize::from(f.2)).clamp(1, 8);
            let buttons = (0..n)
                .map(|i| button(endpoints::speaker(i, n), TEST + i))
                .collect();
            let sub = "Plays a short tone";
            rows.push(Row::new('\u{E768}', "Test", sub).with(buttons));
        } else {
            let ear = self.ear.as_ref();
            let listens = ear.is_some_and(|e| e.listens);
            let sub = match listens {
                true => "Say something. Windows shows that the microphone is in use",
                false => "Moves while some app listens",
            };
            let mut s = Slider::new(self.peak.sqrt(), "", 0);
            s.meter = true;
            let label = if listens { "Stop" } else { "Try it" };
            rows.push(
                Row::new('\u{E720}', "How loud it is now", sub)
                    .slider(s)
                    .with(vec![choice(label, listens, LISTEN)]),
            );
        }
        for (i, b) in d.iter().flat_map(|d| &d.boosts).enumerate() {
            let at = (b.now - b.least) / (b.most - b.least);
            let s = Slider::new(at, db_text(b.now), BOOST + i);
            let sub = "Louder in the sound card, with its noise";
            rows.push(Row::new('\u{E9CE}', &b.name, sub).slider(s));
        }
    }
}

fn read() -> Found {
    Found::All(endpoints::all().unwrap_or_default(), endpoints::listening())
}

impl Source for More {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(read()));
        if self.open.is_some() && self.ear.is_none() {
            self.hear(false);
        }
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn busy(&self) -> bool {
        false
    }

    fn groups(&mut self) -> Vec<Group> {
        let now = endpoints::ducking();
        let ducks = DUCKS
            .iter()
            .enumerate()
            .map(|(i, (v, l))| choice(*l, now == *v, DUCK + i))
            .collect();
        let who = match self.listening.as_slice() {
            [] => "No app".to_string(),
            all => all.join(", "),
        };
        let apps = vec![
            Row::new('\u{E717}', "During a call, other sounds", "").with(ducks),
            Row::new('\u{E720}', "Using a microphone now", who),
            Row::new(
                '\u{E72C}',
                "Every app at full volume again",
                "Windows gives no way to send one app's sound to another device: look in the app",
            )
            .with(vec![button("Reset", RESET)]),
        ];
        vec![
            Group::new("Devices in detail", self.rows()),
            Group::new("Apps and calls", apps),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            id if id >= OPEN => self.toggle(id - OPEN),
            id if (BOOST..OPEN).contains(&id) || (SPEAKER..TEST).contains(&id) => {}
            id if id >= TEST => {
                let e = self.device()?.id.clone();
                self.worker.then(move |r| {
                    if let Err(e) = endpoints::tone(&e, id - TEST) {
                        r.send(Found::Done(failed("Can't play it", e)));
                    }
                });
            }
            id if id >= DUCK => {
                let v = DUCKS.get(id - DUCK)?.0;
                let e = endpoints::set_ducking(v).err()?;
                return failed("Not changed", e);
            }
            RENAME => return self.rename(),
            NAME => self.name.focus = Some(0),
            LISTEN => {
                let on = self.ear.as_ref().is_some_and(|e| e.listens);
                self.hear(!on);
            }
            EFFECTS => {
                let e = self.device()?;
                let to = if e.effects == Some(true) { "off" } else { "on" };
                let id = e.id.clone();
                let good = "Changed, for what plays from now on";
                self.change("effects", &id, to, good);
            }
            WINDOW => {
                let page = match self.device()?.output {
                    true => "mmsys.cpl",
                    false => "mmsys.cpl,,1",
                };
                let e = crow_win32::shell::control_panel(page).err()?;
                return failed("Can't open it", e);
            }
            OFF => {
                if self.armed.click(id, win) {
                    let id = self.device()?.id.clone();
                    self.ear = None;
                    self.change("use", &id, "off", "The device was turned off");
                }
            }
            ON => {
                let id = self.device()?.id.clone();
                self.change("use", &id, "on", "The device was turned on");
            }
            RESET => {
                return match sound::reset_sessions() {
                    Ok(()) => Some(("Every app is at full volume".into(), false)),
                    Err(e) => failed("Not changed", e),
                };
            }
            _ => {}
        }
        None
    }

    fn slide(&mut self, id: usize, value: f32, done: bool) -> Note {
        let mut e = self.device()?.clone();
        let r = match id {
            DB => {
                let r = sound::set_level(&e.id, value);
                if let Some(v) = &mut e.volume {
                    v.0 = value;
                }
                r
            }
            BALANCE => {
                // It stays in the middle easily.
                let b = value * 2.0 - 1.0;
                let b = if b.abs() < 0.04 { 0.0 } else { b };
                let level = e.channels.iter().copied().fold(0.0, f32::max);
                let (l, r) = endpoints::balanced(level, b);
                e.channels = vec![l, r];
                endpoints::set_balance(&e.id, level, b)
            }
            id if (SPEAKER..TEST).contains(&id) => {
                let i = id - SPEAKER;
                *e.channels.get_mut(i)? = value;
                endpoints::set_channel(&e.id, i as u32, value)
            }
            id => {
                // The driver is asked once, where it was let go.
                let b = self
                    .detail
                    .as_mut()?
                    .boosts
                    .get_mut(id.checked_sub(BOOST)?)?;
                let raw = b.least + (b.most - b.least) * value;
                let step = b.step.max(0.1);
                b.now = (b.least + ((raw - b.least) / step).round() * step).min(b.most);
                if !done {
                    return None;
                }
                let (name, db) = (b.name.clone(), b.now);
                self.worker.then(move |r| {
                    if let Err(x) = endpoints::set_level_inside(&e.id, &name, db) {
                        r.send(Found::Done(failed("Not changed", x)));
                    }
                });
                return None;
            }
        };
        if let Some(at) = self.list.iter_mut().find(|x| x.id == e.id) {
            *at = e;
        }
        if done {
            self.worker.run(|r| r.send(read()));
        }
        r.err().and_then(|e| failed("Not changed", e))
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.name.typed(c) {
            Typed::Nothing => None,
            Typed::Done => Some(self.rename()),
            _ => Some(None),
        }
    }

    fn pasted(&mut self, text: &str) {
        self.name.pasted(text);
    }

    fn window(&mut self, win: Win) {
        self.win = Some(win);
    }

    fn ticking(&self) -> bool {
        self.ear.is_some()
    }

    fn tick(&mut self) -> Note {
        // Nobody looks: until the window is back ([`Source::refresh`]).
        let unseen = |w: Win| w.hwnd().is_minimized() || !w.hwnd().is_visible();
        if self.win.is_some_and(unseen) {
            self.ear = None;
            return None;
        }
        let ear = self.ear.as_ref()?;
        if ear.ended() {
            let listened = ear.listens;
            self.ear = None;
            return listened.then(|| ("The microphone can't be heard".into(), true));
        }
        self.peak = ear.peak().max(self.peak * 0.8);
        None
    }
}

/// `--sound-device WHAT ID VALUE`, run elevated: the exit code.
pub fn command(what: &str, id: &str, value: &str) -> u32 {
    let r = match what {
        "name" => endpoints::rename(id, value),
        "effects" => endpoints::set_effects(id, value == "on"),
        "use" => endpoints::set_on(id, value == "on"),
        _ => return 87, // ERROR_INVALID_PARAMETER
    };
    elevated::code_of(&r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_formats_and_balance() {
        let all = [(24, 48_000), (16, 44_100), (16, 48_000), (24, 96_000)];
        assert_eq!(formats_text(&all), "16 or 24 bit at 44.1, 48 or 96 kHz");
        assert_eq!(formats_text(&[(16, 48_000)]), "16 bit at 48 kHz");
        assert_eq!(balance_text(0.0), "Middle");
        assert_eq!(balance_text(-0.304), "30% left");
        assert_eq!(command("x", "y", "z"), 87);
    }
}
