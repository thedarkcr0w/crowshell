//! What is on the dock beside the apps, and how (`bar.*` in the settings file). All of it is
//! as it always was until the user wants it otherwise.

named! {
    /// A card at the dock's end, in the order they are in by themselves.
    Card {
        Media = "media",
        /// The background apps' chevron.
        Tray = "tray",
        /// The icons of background apps that always show (`dock.tray_apps`).
        Icons = "icons",
        /// Download and upload speed.
        Speed = "speed",
        /// The numbers about the PC ([`Meter`]); `dock.pc_info` switches them.
        Pc = "pc",
        /// The batteries of mouse, keyboard, headset and so on.
        Batteries = "batteries",
        Uptime = "uptime",
        /// Caps Lock and Num Lock.
        Locks = "locks",
        /// A timer to work by.
        Focus = "focus",
        /// The microphone or the camera, while a program uses it.
        InUse = "in_use",
        /// The keyboard's language; `dock.language` switches it.
        Language = "language",
        /// Network and volume.
        #[default]
        Status = "status",
        Hdr = "hdr",
        Date = "date",
        Clock = "clock",
    }
}

impl Card {
    /// Not there until it is wanted.
    pub fn extra(self) -> bool {
        use Card::*;
        matches!(self, Speed | Batteries | Uptime | Locks | Focus | InUse)
    }
}

/// Which cards are shown, and in which order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cards(Vec<(Card, bool)>);

impl Default for Cards {
    fn default() -> Self {
        Self(Card::ALL.iter().map(|c| (*c, !c.extra())).collect())
    }
}

impl Cards {
    /// "media, -tray, speed": the cards in their order, those that aren't shown with a "-".
    /// What isn't named is as it is by itself, after the card it usually comes after.
    fn parse(v: &str) -> Option<Self> {
        let mut named: Vec<(Card, bool)> = Vec::new();
        for n in v.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            let (n, on) = match n.strip_prefix('-') {
                Some(n) => (n.trim(), false),
                None => (n, true),
            };
            let card = Card::parse(n)?;
            if named.iter().all(|(c, _)| *c != card) {
                named.push((card, on));
            }
        }
        for (i, card) in Card::ALL.iter().enumerate() {
            if named.iter().any(|(c, _)| c == card) {
                continue;
            }
            let before = i.checked_sub(1).map(|b| Card::ALL[b]);
            let at = before.and_then(|b| named.iter().position(|(c, _)| *c == b));
            named.insert(at.map_or(0, |a| a + 1), (*card, !card.extra()));
        }
        Some(Self(named))
    }

    fn to_text(&self) -> String {
        let name = |(c, on): &(Card, bool)| match on {
            true => c.name().to_string(),
            false => format!("-{}", c.name()),
        };
        self.0.iter().map(name).collect::<Vec<_>>().join(", ")
    }

    pub fn shows(&self, card: Card) -> bool {
        self.0.iter().any(|(c, on)| *c == card && *on)
    }

    pub fn show(&mut self, card: Card, on: bool) {
        if let Some(c) = self.0.iter_mut().find(|(c, _)| *c == card) {
            c.1 = on;
        }
    }

    /// All of them, in their order.
    pub fn order(&self) -> impl Iterator<Item = Card> + '_ {
        self.0.iter().map(|(c, _)| *c)
    }

    /// Moves a card a place toward the apps (`back`), or away from them: past the next one
    /// that is `there` as well.
    pub fn shift(&mut self, card: Card, back: bool, there: impl Fn(Card) -> bool) {
        let Some(at) = self.0.iter().position(|(c, _)| *c == card) else {
            return;
        };
        let to = match back {
            true => (0..at).rev().find(|i| there(self.0[*i].0)),
            false => (at + 1..self.0.len()).find(|i| there(self.0[*i].0)),
        };
        if let Some(to) = to {
            let moved = self.0.remove(at);
            self.0.insert(to, moved);
        }
    }
}

named! {
    /// A number about the PC.
    Meter {
        #[default]
        Cpu = "cpu",
        Ram = "ram",
        Gpu = "gpu",
        /// The processor's temperature where Windows says it, else the graphics card's.
        Temp = "temp",
        CpuTemp = "cpu_temp",
        GpuTemp = "gpu_temp",
        Vram = "vram",
        Disk = "disk",
        GpuFan = "gpu_fan",
    }
}

named! {
    /// How they are shown.
    MeterLook {
        #[default]
        Bars = "bars",
        Text = "text",
        Graphs = "graphs",
    }
}

named! {
    /// How long the names beside apps may get.
    NameWidth {
        Short = "short",
        #[default]
        Medium = "medium",
        Long = "long",
    }
}

named! {
    /// The space between apps.
    Spacing {
        #[default]
        Close = "close",
        Normal = "normal",
        Wide = "wide",
    }
}

named! {
    /// What the clock shows.
    ClockLook {
        /// The date under the time.
        #[default]
        Both = "both",
        /// One beside the other.
        Line = "line",
        /// Only the time.
        Time = "time",
    }
}

/// How often numbers on the dock are read, in seconds.
pub const SECONDS: [u8; 3] = [1, 2, 5];
/// How long the focus timer runs, in minutes.
pub const FOCUS: std::ops::RangeInclusive<u8> = 5..=120;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bar {
    pub cards: Cards,
    /// The extra cards are on the docks of other displays as well.
    pub everywhere: bool,
    pub meters: Vec<Meter>,
    pub meter_look: MeterLook,
    pub seconds: u8,
    /// The network's speed in bits.
    pub bits: bool,
    pub speed_graph: bool,
    /// Devices (their names) whose battery isn't shown.
    pub battery_hidden: Vec<String>,
    /// Only batteries that are low.
    pub battery_low: bool,
    /// The app's name beside its icon, where it would be the window's title (`dock.labels`).
    pub app_names: bool,
    /// Pinned apps have their name too while they are not open.
    pub pinned_names: bool,
    pub name_width: NameWidth,
    pub spacing: Spacing,
    /// A line between pinned and other apps.
    pub split: bool,
    /// Pinned apps that are not open are dimmed.
    pub dim: bool,
    pub start: bool,
    /// A place to search, beside Start.
    pub search: bool,
    pub network_icon: bool,
    pub volume_icon: bool,
    /// Previous and next on the media card.
    pub media_buttons: bool,
    pub clock_look: ClockLook,
    /// Pictures as `GetDateFormatEx` and `GetTimeFormatEx` know them; empty: as Windows has it.
    pub clock_date: String,
    pub clock_time: String,
    pub focus_minutes: u8,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            cards: Cards::default(),
            everywhere: false,
            meters: vec![Meter::Cpu, Meter::Ram, Meter::Gpu, Meter::Temp],
            meter_look: MeterLook::default(),
            seconds: 2,
            bits: false,
            speed_graph: false,
            battery_hidden: Vec::new(),
            battery_low: false,
            app_names: false,
            pinned_names: false,
            name_width: NameWidth::default(),
            spacing: Spacing::default(),
            split: false,
            dim: false,
            start: true,
            search: false,
            network_icon: true,
            volume_icon: true,
            media_buttons: false,
            clock_look: ClockLook::default(),
            clock_date: String::new(),
            clock_time: String::new(),
            focus_minutes: 25,
        }
    }
}

fn set<T>(to: &mut T, v: Option<T>) -> bool {
    v.map(|v| *to = v).is_some()
}

fn meters(v: &str) -> Option<Vec<Meter>> {
    let mut out: Vec<Meter> = Vec::new();
    for n in v.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        let m = Meter::parse(n)?;
        if !out.contains(&m) {
            out.push(m);
        }
    }
    Some(out)
}

impl Bar {
    /// Takes a line of the settings file: whether its value was a good one. `None`: it isn't
    /// about the bar.
    pub(crate) fn set(&mut self, key: &str, v: &str) -> Option<bool> {
        let b = crate::parse_bool;
        Some(match key {
            "bar.cards" => set(&mut self.cards, Cards::parse(v)),
            "bar.everywhere" => set(&mut self.everywhere, b(v)),
            "bar.meters" => set(&mut self.meters, meters(v)),
            "bar.meter_look" => set(&mut self.meter_look, MeterLook::parse(v)),
            "bar.seconds" => {
                let n = v.parse().ok().filter(|n| SECONDS.contains(n));
                set(&mut self.seconds, n)
            }
            "bar.bits" => set(&mut self.bits, b(v)),
            "bar.speed_graph" => set(&mut self.speed_graph, b(v)),
            "bar.battery_hidden" => {
                self.battery_hidden = crate::ids(v);
                true
            }
            "bar.battery_low" => set(&mut self.battery_low, b(v)),
            "bar.app_names" => set(&mut self.app_names, b(v)),
            "bar.pinned_names" => set(&mut self.pinned_names, b(v)),
            "bar.name_width" => set(&mut self.name_width, NameWidth::parse(v)),
            "bar.spacing" => set(&mut self.spacing, Spacing::parse(v)),
            "bar.split" => set(&mut self.split, b(v)),
            "bar.dim" => set(&mut self.dim, b(v)),
            "bar.start" => set(&mut self.start, b(v)),
            "bar.search" => set(&mut self.search, b(v)),
            "bar.network_icon" => set(&mut self.network_icon, b(v)),
            "bar.volume_icon" => set(&mut self.volume_icon, b(v)),
            "bar.media_buttons" => set(&mut self.media_buttons, b(v)),
            "bar.clock_look" => set(&mut self.clock_look, ClockLook::parse(v)),
            "bar.clock_date" => {
                self.clock_date = v.to_string();
                true
            }
            "bar.clock_time" => {
                self.clock_time = v.to_string();
                true
            }
            "bar.focus_minutes" => {
                let n = v.parse().ok().filter(|n| FOCUS.contains(n));
                set(&mut self.focus_minutes, n)
            }
            _ => return None,
        })
    }

    fn lines(&self) -> [(&'static str, String); 24] {
        let meters: Vec<&str> = self.meters.iter().map(|m| m.name()).collect();
        [
            ("cards", self.cards.to_text()),
            ("everywhere", self.everywhere.to_string()),
            ("meters", meters.join(", ")),
            ("meter_look", self.meter_look.name().into()),
            ("seconds", self.seconds.to_string()),
            ("bits", self.bits.to_string()),
            ("speed_graph", self.speed_graph.to_string()),
            ("battery_hidden", self.battery_hidden.join("; ")),
            ("battery_low", self.battery_low.to_string()),
            ("app_names", self.app_names.to_string()),
            ("pinned_names", self.pinned_names.to_string()),
            ("name_width", self.name_width.name().into()),
            ("spacing", self.spacing.name().into()),
            ("split", self.split.to_string()),
            ("dim", self.dim.to_string()),
            ("start", self.start.to_string()),
            ("search", self.search.to_string()),
            ("network_icon", self.network_icon.to_string()),
            ("volume_icon", self.volume_icon.to_string()),
            ("media_buttons", self.media_buttons.to_string()),
            ("clock_look", self.clock_look.name().into()),
            ("clock_date", self.clock_date.clone()),
            ("clock_time", self.clock_time.clone()),
            ("focus_minutes", self.focus_minutes.to_string()),
        ]
    }

    /// The lines of the settings file: those that differ from how it is by itself.
    pub(crate) fn to_text(&self) -> String {
        let usual = Self::default().lines();
        self.lines()
            .into_iter()
            .zip(usual)
            .filter(|(a, b)| a != b)
            .map(|((k, v), _)| format!("bar.{k} = {v}\n"))
            .collect()
    }

    /// The card is on the dock: an extra one only on the main dock, unless it is to be on all.
    pub fn card(&self, card: Card, other_display: bool) -> bool {
        self.cards.shows(card) && !(card.extra() && other_display && !self.everywhere)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    #[test]
    fn nothing_is_said_about_the_usual() {
        assert_eq!(Bar::default().to_text(), "");
        let s = Settings::parse("bar.seconds = 3\nbar.cards = nonsense\n");
        assert_eq!(s.0.bar, Bar::default());
        assert_eq!(s.1.len(), 2);
        // What a later version may know is kept.
        let (s, _) = Settings::parse("bar.later = 1\n");
        assert!(s.to_text().contains("bar.later = 1"));
    }

    #[test]
    fn everything_comes_back() {
        let (s, problems) = Settings::parse(
            "bar.cards = clock, -hdr, speed, media\nbar.meters = gpu, vram, gpu\n\
             bar.meter_look = graphs\nbar.seconds = 5\nbar.battery_hidden = A; B c\n\
             bar.clock_date = ddd d\nbar.focus_minutes = 50\nbar.start = no\n",
        );
        assert!(problems.is_empty());
        let b = &s.bar;
        assert!(b.cards.shows(Card::Speed) && !b.cards.shows(Card::Hdr));
        assert!(b.cards.shows(Card::Tray) && !b.cards.shows(Card::Uptime));
        assert_eq!(b.cards.order().next(), Some(Card::Clock));
        assert_eq!(b.cards.order().count(), Card::ALL.len());
        assert_eq!(b.meters, [Meter::Gpu, Meter::Vram]);
        assert_eq!(b.battery_hidden, ["A", "B c"]);
        assert!(!b.start && b.focus_minutes == 50);
        assert_eq!(Settings::parse(&s.to_text()).0, s);
        let (none, _) = Settings::parse("bar.meters =\n");
        assert!(none.bar.meters.is_empty());
        assert_eq!(Settings::parse(&none.to_text()).0, none);
    }

    #[test]
    fn cards_move_past_those_that_are_there() {
        let mut c = Cards::default();
        let there = |c: Card| !c.extra() && !matches!(c, Card::Icons | Card::Language);
        let order = |c: &Cards| c.order().filter(|c| there(*c)).collect::<Vec<_>>();
        c.shift(Card::Status, true, there); // past the batteries and all, to before the PC card
        use Card::*;
        assert_eq!(order(&c), [Media, Tray, Status, Pc, Hdr, Date, Clock]);
        let before = c.clone();
        c.shift(Card::Media, true, there);
        c.shift(Card::Clock, false, there);
        assert_eq!(c, before);
        c.shift(Card::Status, false, there);
        assert_eq!(order(&c), order(&Cards::default()));
    }

    #[test]
    fn extras_are_on_the_main_dock() {
        let mut b = Bar::default();
        assert!(!b.card(Card::Speed, false));
        b.cards.show(Card::Speed, true);
        assert!(b.card(Card::Speed, false) && !b.card(Card::Speed, true));
        assert!(b.card(Card::Date, true));
        b.everywhere = true;
        assert!(b.card(Card::Speed, true));
    }
}
