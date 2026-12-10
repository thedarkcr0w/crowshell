//! Settings > Dock: what is on it beside the apps (`crow_config::bar`): the cards and their
//! order, the numbers on them, the batteries, names beside the icons, the clock.

use crow_config::Settings;
use crow_config::bar::{Bar, Card, ClockLook, Meter, MeterLook, NameWidth, SECONDS, Spacing};
use crow_peripherals::{Info, Kind, batteries};
use crow_win32::{Win, clock};

use crate::page::{Button, Form, Group, Row, Typed, Worker, button, choice};

/// Everything here is clicked as one of these numbers.
const MINE: std::ops::Range<usize> = 300..500;
/// A card's switch, and its ways in the order: `+ index` into [`Card::ALL`].
const CARD: usize = 300;
const EARLIER: usize = 320;
const LATER: usize = 340;
/// Into [`Meter::ALL`].
const METER: usize = 360;
const LOOK: usize = 380;
const EVERY: usize = 385;
const UNIT: usize = 390;
/// Into [`SWITCHES`].
const SWITCH: usize = 400;
/// A device that was found.
const DEVICE: usize = 440;
const NAMES: usize = 460;
const WIDTH: usize = 465;
const SPACING: usize = 470;
const FOCUS: usize = 475;
const CLOCK: usize = 480;
const DATE: usize = 485;
const TIME: usize = 492;
const OWN: usize = 497;

const FOCUS_MINUTES: [u8; 4] = [15, 25, 45, 60];
/// Pictures of the date and the time; the first is Windows'.
const DATES: [&str; 5] = ["", "ddd d", "d MMMM", "dddd", "yyyy-MM-dd"];
const TIMES: [&str; 3] = ["", "HH:mm", "h:mm tt"];

struct Switch {
    glyph: char,
    title: &'static str,
    sub: &'static str,
    flag: fn(&mut Bar) -> &mut bool,
}

const EVERYWHERE: usize = 0;
const GRAPH: usize = 1;
const LOW: usize = 2;
const NETWORK: usize = 3;
const VOLUME: usize = 4;
const MEDIA: usize = 5;
const PINNED: usize = 6;
const SPLIT: usize = 7;
const DIM: usize = 8;
const START: usize = 9;
const SEARCH: usize = 10;

const SWITCHES: [Switch; 11] = [
    Switch {
        glyph: '\u{E7F4}',
        title: "On the other displays too",
        sub: "Network speed, batteries and so on, not only on the main dock",
        flag: |b| &mut b.everywhere,
    },
    Switch {
        glyph: '\u{E9D2}',
        title: "Graph of the network speed",
        sub: "",
        flag: |b| &mut b.speed_graph,
    },
    Switch {
        glyph: '\u{E850}',
        title: "Only low batteries",
        sub: "Nothing to see until one needs charging",
        flag: |b| &mut b.battery_low,
    },
    Switch {
        glyph: '\u{E839}',
        title: "Network icon",
        sub: "",
        flag: |b| &mut b.network_icon,
    },
    Switch {
        glyph: '\u{E767}',
        title: "Volume icon",
        sub: "",
        flag: |b| &mut b.volume_icon,
    },
    Switch {
        glyph: '\u{E893}',
        title: "Previous and next",
        sub: "Beside what's playing, which a click pauses",
        flag: |b| &mut b.media_buttons,
    },
    Switch {
        glyph: '\u{E718}',
        title: "Names of pinned apps that aren't open",
        sub: "",
        flag: |b| &mut b.pinned_names,
    },
    Switch {
        glyph: '\u{E784}',
        title: "Line between pinned and other apps",
        sub: "",
        flag: |b| &mut b.split,
    },
    Switch {
        glyph: '\u{E706}',
        title: "Dim apps that aren't open",
        sub: "",
        flag: |b| &mut b.dim,
    },
    Switch {
        glyph: '\u{E80A}',
        title: "Start button",
        sub: "Without it, the Windows key opens Start",
        flag: |b| &mut b.start,
    },
    Switch {
        glyph: '\u{E721}',
        title: "Search on the dock",
        sub: "A place to click that opens the launcher",
        flag: |b| &mut b.search,
    },
];

fn switch(s: &Settings, i: usize) -> Row {
    let w = &SWITCHES[i];
    let on = *(w.flag)(&mut s.bar.clone());
    Row::new(w.glyph, w.title, w.sub).switched(on, SWITCH + i)
}

fn about(card: Card) -> (char, &'static str, &'static str) {
    match card {
        Card::Media => ('\u{E768}', "What's playing", "While something plays"),
        Card::Tray => ('\u{E70E}', "Background apps", "The arrow that shows them"),
        Card::Icons => (
            '\u{E7C4}',
            "Icons of background apps",
            "Those chosen below, always",
        ),
        Card::Language => (
            '\u{E765}',
            "Keyboard language",
            "Where there is more than one keyboard",
        ),
        Card::Speed => ('\u{E896}', "Network speed", "Upload and download, now"),
        Card::Pc => (
            '\u{E9D9}',
            "PC info",
            "How busy the processor, memory and graphics card are",
        ),
        Card::Batteries => (
            '\u{E83F}',
            "Battery levels",
            "Of mouse, keyboard, headset and controller",
        ),
        Card::Uptime => ('\u{E7E8}', "Time since the start", "How long this PC is on"),
        Card::Locks => ('\u{E72E}', "Caps Lock and Num Lock", "Whether they are on"),
        Card::Focus => (
            '\u{E916}',
            "Focus timer",
            "A click starts it; a banner says when it is over",
        ),
        Card::InUse => (
            '\u{E720}',
            "Microphone and camera in use",
            "A sign while a program hears or sees you",
        ),
        Card::Status => ('\u{E767}', "Network and volume", ""),
        Card::Hdr => ('\u{E7F7}', "HDR switch", "On displays that have HDR"),
        Card::Date => ('\u{E787}', "Date", "With the number of new notifications"),
        Card::Clock => ('\u{E823}', "Clock", ""),
    }
}

fn name(m: Meter) -> &'static str {
    match m {
        Meter::Cpu => "CPU",
        Meter::Ram => "Memory",
        Meter::Gpu => "Graphics",
        Meter::Temp => "Temperature",
        Meter::CpuTemp => "CPU °C",
        Meter::GpuTemp => "GPU °C",
        Meter::Vram => "Video memory",
        Meter::Disk => "Disk",
        Meter::GpuFan => "GPU fan",
    }
}

fn shows(s: &Settings, card: Card) -> bool {
    match card {
        Card::Pc => s.pc_info,
        Card::Language => s.language,
        _ => s.bar.cards.shows(card),
    }
}

/// Numbers that are chosen and can be chosen.
fn meters(s: &Settings, some: &[Meter]) -> Vec<Button> {
    let one = |m: &Meter| {
        let at = Meter::ALL.iter().position(|x| x == m).unwrap_or(0);
        choice(name(*m), s.bar.meters.contains(m), METER + at)
    };
    some.iter().map(one).collect()
}

fn glyph(k: Kind) -> char {
    match k {
        Kind::Mouse => '\u{E962}',
        Kind::Keyboard => '\u{E92E}',
        Kind::Headset => '\u{E95B}',
        Kind::Controller => '\u{E7FC}',
        Kind::Battery => '\u{E83F}',
        Kind::Other => '\u{E772}',
    }
}

pub struct Items {
    worker: Worker<Vec<Info>>,
    /// The devices with a battery; `None` until they were read.
    found: Option<Vec<Info>>,
    /// The date and the time as the user writes them.
    own: Form<2>,
}

impl Items {
    pub fn new() -> Self {
        Self {
            worker: Worker::new(None),
            found: None,
            own: Form::default(),
        }
    }

    pub fn window(&mut self, win: Win) {
        self.worker.set_window(win);
    }

    /// The page was opened.
    pub fn refresh(&mut self) {
        self.found = None;
    }

    pub fn woke(&mut self) {
        if let Some(found) = self.worker.take().pop() {
            self.found = Some(found);
        }
    }

    /// Whether a click is for these.
    pub fn mine(id: usize) -> bool {
        MINE.contains(&id)
    }

    /// The names beside apps, how far apart they are.
    pub fn apps(&self, s: &Settings) -> Vec<Row> {
        let names = [
            ("Icons only", !s.labels),
            ("App name", s.labels && s.bar.app_names),
            ("Window title", s.labels && !s.bar.app_names),
        ];
        let names = names.into_iter().enumerate();
        let names = names.map(|(i, (label, on))| choice(label, on, NAMES + i));
        let mut rows = vec![
            Row::new(
                '\u{E8D2}',
                "Beside the icons",
                "Not where the dock stands upright",
            )
            .with(names.collect()),
        ];
        if s.labels {
            let widths = NameWidth::ALL.iter().enumerate().map(|(i, w)| {
                let label = match w {
                    NameWidth::Short => "Short",
                    NameWidth::Medium => "Medium",
                    NameWidth::Long => "Long",
                };
                choice(label, s.bar.name_width == *w, WIDTH + i)
            });
            rows.push(
                Row::new(
                    '\u{E740}',
                    "Length",
                    "They get shorter when the dock is full",
                )
                .with(widths.collect()),
            );
            rows.push(switch(s, PINNED));
        }
        rows
    }

    /// What the other choices about apps are followed by.
    pub fn more_apps(&self, s: &Settings) -> Vec<Row> {
        let spaces = Spacing::ALL.iter().enumerate().map(|(i, w)| {
            let label = match w {
                Spacing::Close => "Close",
                Spacing::Normal => "Normal",
                Spacing::Wide => "Wide",
            };
            choice(label, s.bar.spacing == *w, SPACING + i)
        });
        vec![
            Row::new('\u{E8E4}', "Space between apps", "").with(spaces.collect()),
            switch(s, SPLIT),
            switch(s, DIM),
        ]
    }

    pub fn start(&self, s: &Settings) -> Vec<Row> {
        vec![switch(s, START), switch(s, SEARCH)]
    }

    /// The cards, those that are shown first and in their order; `last` goes after them.
    pub fn cards(&self, s: &Settings, last: Row) -> Group {
        let at = |c: Card| Card::ALL.iter().position(|x| *x == c).unwrap_or(0);
        let (on, off): (Vec<Card>, Vec<Card>) = s.bar.cards.order().partition(|c| shows(s, *c));
        let count = on.len();
        let mut rows = Vec::new();
        for (i, card) in on.into_iter().enumerate() {
            let (glyph, title, mut sub) = about(card);
            if card == Card::Locks && !s.win_key {
                // Who hears the Windows key hears these.
                sub = "Looked at once a minute, while the Windows key opens Windows' Start";
            }
            let mut ways = Vec::new();
            if i > 0 {
                ways.push(button("\u{2191}", EARLIER + at(card)));
            }
            if i + 1 < count {
                ways.push(button("\u{2193}", LATER + at(card)));
            }
            rows.push(
                Row::new(glyph, title, sub)
                    .with(ways)
                    .switched(true, CARD + at(card)),
            );
        }
        for card in off {
            let (glyph, title, sub) = about(card);
            rows.push(Row::new(glyph, title, sub).switched(false, CARD + at(card)));
        }
        rows.push(last);
        if s.all_displays {
            rows.push(switch(s, EVERYWHERE));
        }
        Group::new("Show on the dock", rows)
            .about("The arrows move what is shown toward the apps, or away from them.")
    }

    /// More about the cards that are shown.
    pub fn details(&mut self, s: &Settings) -> Vec<Group> {
        let mut groups = Vec::new();
        let (pc, speed) = (shows(s, Card::Pc), shows(s, Card::Speed));
        let every = |title: &str| {
            let times = SECONDS.iter().enumerate();
            let times =
                times.map(|(i, n)| choice(format!("{n} s"), s.bar.seconds == *n, EVERY + i));
            Row::new('\u{E916}', title, "Not while an app fills the screen").with(times.collect())
        };
        if pc {
            let looks = MeterLook::ALL.iter().enumerate().map(|(i, l)| {
                let label = match l {
                    MeterLook::Bars => "Bars",
                    MeterLook::Text => "Text",
                    MeterLook::Graphs => "Graphs",
                };
                choice(label, s.bar.meter_look == *l, LOOK + i)
            });
            let some = [Meter::Cpu, Meter::Ram, Meter::Gpu, Meter::Temp, Meter::Disk];
            let more = [Meter::CpuTemp, Meter::GpuTemp, Meter::Vram, Meter::GpuFan];
            groups.push(Group::new(
                "PC info",
                vec![
                    Row::new('\u{E9D9}', "Numbers", "In the order you choose them")
                        .with(meters(s, &some)),
                    Row::new('\u{E9CA}', "More numbers", "As far as Windows knows them")
                        .with(meters(s, &more)),
                    Row::new('\u{E9D2}', "Shown as", "").with(looks.collect()),
                    every("Read every"),
                ],
            ));
        }
        if speed {
            let units = [("Bytes", false), ("Bits", true)];
            let units = units.into_iter().enumerate();
            let units = units.map(|(i, (l, bits))| choice(l, s.bar.bits == bits, UNIT + i));
            let mut rows = vec![
                Row::new('\u{E896}', "Speed in", "").with(units.collect()),
                switch(s, GRAPH),
            ];
            if !pc {
                rows.push(every("Read every"));
            }
            groups.push(Group::new("Network speed", rows));
        }
        if shows(s, Card::Batteries) {
            if self.found.is_none() {
                self.worker.run(|r| r.send(batteries::read()));
            }
            let mut rows = vec![switch(s, LOW)];
            match &self.found {
                None => rows.push(Row::new('\u{E83F}', "Looking for devices\u{2026}", "")),
                Some(all) if all.is_empty() => rows.push(Row::new(
                    '\u{E83F}',
                    "Nothing with a battery answers",
                    "Devices that sleep or that have a cable don't",
                )),
                Some(all) => rows.extend(all.iter().enumerate().map(|(i, d)| {
                    let percent = d.battery.map_or(0, |b| b.percent);
                    let on = !s.bar.battery_hidden.contains(&d.name);
                    Row::new(glyph(d.kind), d.name.clone(), format!("{percent} %"))
                        .switched(on, DEVICE + i)
                })),
            }
            groups.push(Group::new("Battery levels", rows));
        }
        let mut rows = Vec::new();
        if shows(s, Card::Media) {
            rows.push(switch(s, MEDIA));
        }
        if shows(s, Card::Status) {
            rows.push(switch(s, NETWORK));
            rows.push(switch(s, VOLUME));
        }
        if shows(s, Card::Focus) {
            let times = FOCUS_MINUTES.iter().enumerate();
            let times = times
                .map(|(i, n)| choice(format!("{n} min"), s.bar.focus_minutes == *n, FOCUS + i));
            rows.push(Row::new('\u{E916}', "Focus timer", "").with(times.collect()));
        }
        if !rows.is_empty() {
            groups.push(Group::new("On the cards", rows));
        }
        groups
    }

    /// How the clock shows the time.
    pub fn clock(&self, s: &Settings) -> Vec<Row> {
        if !shows(s, Card::Clock) {
            return Vec::new();
        }
        let looks = ClockLook::ALL.iter().enumerate().map(|(i, l)| {
            let label = match l {
                ClockLook::Both => "Two lines",
                ClockLook::Line => "One line",
                ClockLook::Time => "Only the time",
            };
            choice(label, s.bar.clock_look == *l, CLOCK + i)
        });
        let now = clock::now();
        let said = |t: Vec<u16>| String::from_utf16_lossy(&t);
        let dates = DATES.iter().enumerate().map(|(i, p)| {
            let label = match p.is_empty() {
                true => said(now.date_short()),
                false => said(now.date_picture(p)),
            };
            choice(label, s.bar.clock_date == *p, DATE + i)
        });
        let times = TIMES.iter().enumerate().map(|(i, p)| {
            let label = match p.is_empty() {
                true => "As Windows".into(),
                false => said(now.time_picture(p)),
            };
            choice(label, s.bar.clock_time == *p, TIME + i)
        });
        let mut rows = vec![Row::new('\u{E823}', "The clock shows", "").with(looks.collect())];
        rows.push(
            Row::new(
                '\u{E823}',
                "Time",
                "Your own: hours H or h, minutes mm, AM or PM tt; then Enter",
            )
            .field(self.field(1, &s.bar.clock_time))
            .with(times.collect()),
        );
        if s.bar.clock_look != ClockLook::Time {
            rows.push(Row::new('\u{E787}', "Date", "").with(dates.collect()));
            rows.push(
                Row::new(
                    '\u{E70F}',
                    "Date as you write it",
                    "Day d or ddd, month M or MMM, year yyyy; then Enter",
                )
                .field(self.field(0, &s.bar.clock_date)),
            );
        }
        rows
    }

    fn field(&self, i: usize, now: &str) -> crate::page::Field {
        let mut f = self.own.field(i, "Your own", OWN + i, 120.0);
        if !f.focus {
            f.text = now.to_string();
        }
        f
    }

    /// A click; whether the settings are another now.
    pub fn click(&mut self, id: usize, s: &mut Settings) -> bool {
        self.own.focus = None;
        let card = |base: usize| Card::ALL.get(id - base).copied();
        match id {
            OWN.. => {
                let i = (id - OWN).min(1);
                let now = [&s.bar.clock_date, &s.bar.clock_time][i].clone();
                self.own.text[i].0 = now;
                self.own.focus = Some(i);
                return false;
            }
            TIME.. => s.bar.clock_time = TIMES.get(id - TIME).map_or("", |p| p).to_string(),
            DATE.. => s.bar.clock_date = DATES.get(id - DATE).map_or("", |p| p).to_string(),
            CLOCK.. => {
                s.bar.clock_look = ClockLook::ALL.get(id - CLOCK).copied().unwrap_or_default()
            }
            FOCUS.. => s.bar.focus_minutes = *FOCUS_MINUTES.get(id - FOCUS).unwrap_or(&25),
            SPACING.. => {
                s.bar.spacing = Spacing::ALL.get(id - SPACING).copied().unwrap_or_default()
            }
            WIDTH.. => {
                s.bar.name_width = NameWidth::ALL.get(id - WIDTH).copied().unwrap_or_default()
            }
            NAMES.. => {
                s.labels = id != NAMES;
                if s.labels {
                    s.bar.app_names = id == NAMES + 1;
                }
            }
            DEVICE.. => {
                let found = self.found.as_deref().unwrap_or_default();
                let Some(d) = found.get(id - DEVICE) else {
                    return false;
                };
                let hidden = &mut s.bar.battery_hidden;
                match hidden.iter().position(|n| *n == d.name) {
                    Some(i) => {
                        hidden.remove(i);
                    }
                    None => hidden.push(d.name.clone()),
                }
            }
            SWITCH.. => {
                let Some(w) = SWITCHES.get(id - SWITCH) else {
                    return false;
                };
                let on = (w.flag)(&mut s.bar);
                *on = !*on;
                // The card goes with the last icon on it, which comes back with it.
                if !s.bar.network_icon && !s.bar.volume_icon {
                    s.bar.cards.show(Card::Status, false);
                    (s.bar.network_icon, s.bar.volume_icon) = (true, true);
                }
            }
            UNIT.. => s.bar.bits = id == UNIT + 1,
            EVERY.. => s.bar.seconds = *SECONDS.get(id - EVERY).unwrap_or(&2),
            LOOK.. => s.bar.meter_look = MeterLook::ALL.get(id - LOOK).copied().unwrap_or_default(),
            METER.. => {
                let Some(m) = Meter::ALL.get(id - METER) else {
                    return false;
                };
                match s.bar.meters.iter().position(|x| x == m) {
                    Some(i) => {
                        s.bar.meters.remove(i);
                    }
                    None => s.bar.meters.push(*m),
                }
            }
            EARLIER.. => {
                let (base, back) = match id {
                    LATER.. => (LATER, false),
                    _ => (EARLIER, true),
                };
                let Some(c) = card(base) else { return false };
                let seen = s.clone();
                s.bar.cards.shift(c, back, |c| shows(&seen, c));
            }
            _ => match card(CARD) {
                Some(Card::Pc) => s.pc_info = !s.pc_info,
                Some(Card::Language) => {
                    s.language = !s.language;
                    s.bar.cards.show(Card::Language, true);
                }
                Some(c) => {
                    let on = !s.bar.cards.shows(c);
                    s.bar.cards.show(c, on);
                }
                None => return false,
            },
        }
        true
    }

    /// A typed character: `None` when nothing is typed here. Enter changes the settings.
    pub fn typed(&mut self, c: char, s: &mut Settings) -> Option<bool> {
        let i = self.own.focus?;
        match self.own.typed(c) {
            Typed::Done => {
                let text = self.own.get(i).trim().to_string();
                match i {
                    0 => s.bar.clock_date = text,
                    _ => s.bar.clock_time = text,
                }
                self.own.focus = None;
                Some(true)
            }
            _ => Some(false),
        }
    }

    pub fn pasted(&mut self, text: &str) {
        self.own.pasted(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_clicked_is_changed() {
        let usual = Settings::default();
        let mut s = usual.clone();
        let mut items = Items::new();
        let at = |c: Card| Card::ALL.iter().position(|x| *x == c).unwrap();
        assert!(items.click(CARD + at(Card::Speed), &mut s));
        assert!(s.bar.cards.shows(Card::Speed));
        assert!(items.click(CARD + at(Card::Pc), &mut s) && !s.pc_info);
        assert!(items.click(CARD + at(Card::Pc), &mut s) && s.pc_info);
        assert!(items.click(CARD + at(Card::Language), &mut s) && !s.language);
        assert!(items.click(CARD + at(Card::Language), &mut s) && s.language);
        assert!(items.click(LATER + at(Card::Speed), &mut s));
        let order: Vec<Card> = s.bar.cards.order().filter(|c| shows(&s, *c)).collect();
        assert_eq!(order[3..5], [Card::Pc, Card::Speed]);
        assert!(items.click(EARLIER + at(Card::Speed), &mut s));
        assert!(items.click(CARD + at(Card::Speed), &mut s));
        assert_eq!(s, usual);
        // Its numbers, in the order chosen.
        assert!(items.click(METER, &mut s) && items.click(METER, &mut s));
        assert_eq!(
            s.bar.meters,
            [Meter::Ram, Meter::Gpu, Meter::Temp, Meter::Cpu]
        );
        assert!(items.click(NAMES + 1, &mut s) && s.labels && s.bar.app_names);
        assert!(items.click(NAMES, &mut s) && !s.labels);
        assert!(!items.click(DEVICE, &mut s));
        assert!(items.click(TIME + 1, &mut s) && s.bar.clock_time == "HH:mm");
    }

    #[test]
    fn every_switch_is_its_own() {
        for (i, w) in SWITCHES.iter().enumerate() {
            let mut s = Settings::default();
            assert!(Items::new().click(SWITCH + i, &mut s));
            assert_ne!(s, Settings::default(), "{}", w.title);
        }
        let mut s = Settings::default();
        let mut items = Items::new();
        assert!(items.click(SWITCH + NETWORK, &mut s) && items.click(SWITCH + VOLUME, &mut s));
        assert!(!s.bar.cards.shows(Card::Status) && s.bar.volume_icon);
    }

    #[test]
    fn a_date_is_written() {
        let mut s = Settings::default();
        let mut items = Items::new();
        assert!(items.typed('d', &mut s).is_none());
        assert!(!items.click(OWN, &mut s));
        for c in "ddd d".chars() {
            assert_eq!(items.typed(c, &mut s), Some(false));
        }
        assert_eq!(items.typed('\r', &mut s), Some(true));
        assert_eq!(s.bar.clock_date, "ddd d");
        assert!(items.typed('x', &mut s).is_none());
    }
}
