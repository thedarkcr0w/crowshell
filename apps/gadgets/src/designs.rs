//! Everything the gallery offers: the gadgets, and those that come in several designs once
//! for each. A design is a gadget with some of its settings already made; which one it is,
//! is the setting "design".

use crate::gadget::{Gadget, Kind, Kit};
use crate::store::{Item, Opts};

/// The gallery's tabs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Clocks,
    Music,
    Calendars,
    System,
    More,
}

impl Group {
    pub const ALL: [Group; 5] = [
        Group::Clocks,
        Group::Music,
        Group::Calendars,
        Group::System,
        Group::More,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Group::Clocks => "Clocks",
            Group::Music => "Music",
            Group::Calendars => "Calendars",
            Group::System => "This PC",
            Group::More => "More",
        }
    }
}

pub struct Design {
    pub kind: Kind,
    /// "" when the gadget has only one.
    pub design: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    pub group: Group,
    /// Settings it begins with, beside the design.
    pub opts: &'static [(&'static str, &'static str)],
}

const fn only(kind: Kind, group: Group) -> Design {
    Design {
        kind,
        design: "",
        name: "",
        about: "",
        group,
        opts: &[],
    }
}

const fn of(
    kind: Kind,
    group: Group,
    design: &'static str,
    name: &'static str,
    about: &'static str,
    opts: &'static [(&'static str, &'static str)],
) -> Design {
    Design {
        kind,
        design,
        name,
        about,
        group,
        opts,
    }
}

use Group::{Calendars, Clocks, More, Music, System};

static LIST: &[Design] = &[
    only(Kind::Clock, Clocks),
    of(
        Kind::Time,
        Clocks,
        "thin",
        "Thin Time",
        "Large and light, with the day above and the date below.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "horizon",
        "Horizon",
        "The day in wide letters, the date and time small below it.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "ghost",
        "Ghost",
        "The time across a huge, faint day of the week.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "tower",
        "Tower",
        "Hours above minutes, as tall as they get.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "words",
        "In Words",
        "\u{201C}Twenty past nine.\u{201D}",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "flip",
        "Flip Clock",
        "Cards that fall over, as at the airport.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "hands",
        "Just Hands",
        "Hands and ticks, without a face.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "rings",
        "Rings",
        "Hours, minutes and seconds as rings that fill.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "ruler",
        "Ruler",
        "The day moves past a mark that is now.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "dots",
        "Binary",
        "For those who count in twos.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "neon",
        "Neon",
        "Digits of glowing tubes.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "progress",
        "How Far",
        "How much of the day, week, month and year is over.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "dual",
        "Two Places",
        "The time here, and somewhere else.",
        &[],
    ),
    of(
        Kind::Time,
        Clocks,
        "sky",
        "Sky",
        "A card in the colors of the hour.",
        &[],
    ),
    of(
        Kind::Visual,
        Music,
        "bars",
        "Bars",
        "Rounded bars that dance to what this PC plays.",
        &[],
    ),
    of(
        Kind::Visual,
        Music,
        "mirror",
        "Mirror",
        "Bars up and down from the middle.",
        &[],
    ),
    of(
        Kind::Visual,
        Music,
        "circle",
        "Circle",
        "Bars around the cover.",
        &[],
    ),
    of(
        Kind::Visual,
        Music,
        "wave",
        "Wave",
        "The sound as a soft line.",
        &[],
    ),
    of(
        Kind::Visual,
        Music,
        "dots",
        "Dots",
        "Columns of dots, as on old stereos.",
        &[],
    ),
    of(
        Kind::Visual,
        Music,
        "stage",
        "Stage",
        "Bars over the cover, the title and the artist.",
        &[],
    ),
    of(
        Kind::Visual,
        Music,
        "edge",
        "Edge",
        "Along the bottom of the display. Clicks go through it: change it with Edit layout.",
        &[("through", "yes")],
    ),
    only(Kind::Playing, Music),
    only(Kind::Mixer, Music),
    of(
        Kind::Song,
        Music,
        "card",
        "Song",
        "The cover with the title, artist and buttons, and nothing else.",
        &[],
    ),
    of(
        Kind::Song,
        Music,
        "vinyl",
        "Record",
        "It turns while it plays.",
        &[],
    ),
    of(
        Kind::Song,
        Music,
        "wide",
        "Song Bar",
        "One long line: cover, title and buttons.",
        &[],
    ),
    of(
        Kind::Song,
        Music,
        "cover",
        "Cover",
        "Only the cover; the buttons come with the mouse.",
        &[],
    ),
    only(Kind::Calendar, Calendars),
    of(
        Kind::Month,
        Calendars,
        "grid",
        "Month",
        "The month in plain type.",
        &[],
    ),
    of(
        Kind::Month,
        Calendars,
        "week",
        "Week",
        "This week, with today marked.",
        &[],
    ),
    of(
        Kind::Month,
        Calendars,
        "date",
        "Big Date",
        "The day's number, as large as it gets.",
        &[],
    ),
    of(
        Kind::Month,
        Calendars,
        "dots",
        "Month in Dots",
        "A dot for every day, full when it is over.",
        &[],
    ),
    of(
        Kind::Month,
        Calendars,
        "agenda",
        "Dates",
        "Your own dates, and how far away they are.",
        &[],
    ),
    of(
        Kind::Month,
        Calendars,
        "panel",
        "Clock and Calendar",
        "The time with the month beside it.",
        &[],
    ),
    only(Kind::System, System),
    only(Kind::Cpu, System),
    only(Kind::Gpu, System),
    only(Kind::Memory, System),
    only(Kind::Disk, System),
    only(Kind::Network, System),
    only(Kind::Sensors, System),
    only(Kind::Programs, System),
    only(Kind::Batteries, System),
    only(Kind::Pc, System),
    only(Kind::Meter, System),
    only(Kind::Drives, System),
    only(Kind::Bin, System),
    only(Kind::Strip, System),
    only(Kind::Note, More),
    only(Kind::Slides, More),
    only(Kind::Frame, More),
    only(Kind::Puzzle, More),
    only(Kind::Launcher, More),
    of(
        Kind::Words,
        More,
        "greeting",
        "Greeting",
        "\u{201C}Good evening.\u{201D}",
        &[],
    ),
    of(
        Kind::Words,
        More,
        "quote",
        "Words",
        "A line of your own, set large.",
        &[],
    ),
    of(
        Kind::Words,
        More,
        "countdown",
        "Countdown",
        "How many days until something.",
        &[],
    ),
    of(
        Kind::Words,
        More,
        "label",
        "Label",
        "A heading for a part of the desktop.",
        &[],
    ),
    of(Kind::Words, More, "line", "Divider", "A thin line.", &[]),
];

/// All of them, and gadgets that are in no list.
pub fn all() -> &'static [Design] {
    static ALL: std::sync::OnceLock<Vec<Design>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let rest = Kind::ALL.into_iter();
        let rest = rest.filter(|k| LIST.iter().all(|d| d.kind != *k));
        let mut v: Vec<Design> = LIST
            .iter()
            .map(|d| of(d.kind, d.group, d.design, d.name, d.about, d.opts))
            .collect();
        let at = v.iter().position(|d| d.kind == Kind::Strip).unwrap_or(0);
        for k in rest {
            v.insert(at, only(k, System));
        }
        v
    })
}

impl Design {
    pub fn name(&self) -> &'static str {
        match self.name {
            "" => self.kind.name(),
            n => n,
        }
    }

    pub fn about(&self) -> &'static str {
        match self.about {
            "" => self.kind.about(),
            a => a,
        }
    }

    /// Its settings.
    pub fn opts(&self) -> Opts {
        let mut o = Opts::default();
        if !self.design.is_empty() {
            o.set("design", self.design);
        }
        for (k, v) in self.opts {
            o.set(k, *v);
        }
        o
    }

    pub fn item(&self) -> Item {
        let mut i = Item::new(self.kind);
        i.opts = self.opts();
        i
    }

    /// One to look at.
    pub fn sample(&self, kit: &Kit) -> Box<dyn Gadget> {
        self.kind.sample(kit, &self.opts())
    }

    /// Its name on the command line: "clock", "time:thin".
    pub fn key(&self) -> String {
        match self.design {
            "" => self.kind.key().to_string(),
            d => format!("{}:{d}", self.kind.key()),
        }
    }
}

/// The designs of a gadget.
pub fn of_kind(kind: Kind) -> Vec<&'static Design> {
    all().iter().filter(|d| d.kind == kind).collect()
}

/// A gadget's design by its name; the gadget's first one, if it has none by that name.
pub fn find(kind: Kind, design: Option<&str>) -> Option<&'static Design> {
    let of = || all().iter().filter(|d| d.kind == kind);
    design
        .and_then(|n| of().find(|d| d.design == n))
        .or_else(|| of().next())
}

/// Where in [`all`] the design of that name on the command line is.
pub fn by_key(key: &str) -> Option<usize> {
    let exact = all().iter().position(|d| d.key() == key);
    exact.or_else(|| all().iter().position(|d| d.kind.key() == key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_gadget_is_offered() {
        for k in Kind::ALL {
            assert!(!of_kind(k).is_empty(), "{}", k.name());
        }
        for (i, d) in all().iter().enumerate() {
            assert_eq!(by_key(&d.key()), Some(i), "{}", d.key());
        }
        assert_eq!(by_key("time").map(|i| all()[i].design), Some("thin"));
        assert_eq!(by_key("no such thing"), None);
    }
}
