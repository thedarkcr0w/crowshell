//! Settings > Date & time: the time and date now, setting them (or letting a time server do
//! it), the time zone (with Windows' whole list to pick from) and the automatic daylight
//! saving adjustment (`crow_win32::timezone`), and the internet's server the clock is set from.
//! Setting the clock needs an administrator: this program runs itself elevated for it
//! (`--set-clock`, `--sync-clock`, `--time-server`, `--zone-by-itself`).

use crow_win32::timezone::{self, Source as From, Zone};
use crow_win32::{Win, clock, elevated, services};

use crate::page::{
    Form, Group, Note, Row, Source, TextBox, Typed, Worker, asks, button, choice, primary,
};

const SET: usize = 1;
const SYNC: usize = 2;
const CANCEL: usize = 3;
const SAVE: usize = 4;
const ZONES: usize = 5;
const DST: usize = 6;
const REGION: usize = 7;
const AUTO: usize = 8;
const OWN: usize = 9;
const DOCK: usize = 13;
const ZONE_AUTO: usize = 14;
const PERMISSIONS: usize = 15;
const BOX: usize = 10;
const SERVER: usize = 20;
const ZONE: usize = 100;

const TIME: usize = 0;
const DATE: usize = 1;
/// The box for another time server.
const OTHER: usize = 2;

/// Windows' service that sets the time zone from where the PC is ("Set time zone
/// automatically"): Windows' page lets it start when needed (manual, by its triggers), or turns
/// it off. <https://learn.microsoft.com/en-us/windows-server/security/windows-services/security-guidelines-for-disabling-system-services-in-windows-server>
const ZONE_SERVICE: &str = "tzautoupdate";

/// Whether the time zone is set by itself; `None` where the service isn't there or can't be
/// read. (Pure; unit tested.)
fn zone_by_itself(start: Option<services::StartType>) -> Option<bool> {
    use services::StartType as S;
    match start? {
        S::Manual | S::Automatic | S::AutomaticDelayed => Some(true),
        S::Disabled => Some(false),
        _ => None,
    }
}

fn read_zone_by_itself() -> Option<bool> {
    zone_by_itself(services::config(ZONE_SERVICE).ok()?.start)
}

/// Time servers to choose from.
const SERVERS: [(&str, &str); 3] = [
    ("Windows", "time.windows.com"),
    ("NTP Pool", "pool.ntp.org"),
    ("Cloudflare", "time.cloudflare.com"),
];

pub struct TimePage {
    zones: Vec<Zone>,
    current: Option<(String, bool)>,
    open: bool,
    search: TextBox,
    setting: bool,
    form: Form<3>,
    from: Option<From>,
    /// The time zone is set by itself.
    zone_auto: Option<bool>,
    worker: Worker<Note>,
}

/// "14:05", "2:05 pm" or "2 pm".
fn parse_time(s: &str) -> Option<(u16, u16)> {
    let s = s.trim().to_lowercase();
    let (t, pm) = match (s.strip_suffix("pm"), s.strip_suffix("am")) {
        (Some(t), _) => (t, Some(true)),
        (_, Some(t)) => (t, Some(false)),
        _ => (s.as_str(), None),
    };
    let (h, m) = t.trim().split_once(':').unwrap_or((t.trim(), "0"));
    let (h, m): (u16, u16) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    let h = match pm {
        None => h,
        Some(_) if !(1..=12).contains(&h) => return None,
        Some(pm) => h % 12 + if pm { 12 } else { 0 },
    };
    (h < 24 && m < 60).then_some((h, m))
}

/// "2026-03-09".
fn parse_date(s: &str) -> Option<(u16, u16, u16)> {
    let mut it = s.trim().split(['-', '.', '/']).map(str::parse::<u16>);
    let (y, m, d) = (it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?);
    let fits = it.next().is_none()
        && (1980..2200).contains(&y)
        && (1..=12).contains(&m)
        && (1..=clock::days_in_month(y, m)).contains(&d);
    fits.then_some((y, m, d))
}

impl TimePage {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            zones: timezone::zones(),
            current: timezone::current(),
            open: false,
            search: TextBox::default(),
            setting: false,
            form: Form::default(),
            from: timezone::source(),
            zone_auto: read_zone_by_itself(),
            worker: Worker::new(win),
        }
    }

    fn save(&mut self) -> Note {
        let (Some(t), Some(d)) = (
            parse_time(self.form.get(TIME)),
            parse_date(self.form.get(DATE)),
        ) else {
            let m = "Write the time as 14:05 (or 2:05 pm) and the date as 2026-03-09";
            return Some((m.into(), true));
        };
        self.setting = false;
        self.form.clear();
        let args = format!("--set-clock {}-{}-{} {}:{}", d.0, d.1, d.2, t.0, t.1);
        self.run(args, "The clock was set");
        None
    }

    /// Runs this program as an administrator.
    fn run(&mut self, args: String, good: &'static str) {
        self.worker.then(move |r| {
            let done = elevated::this()
                .and_then(|p| elevated::run(&p, &args))
                .and_then(elevated::error_of);
            r.send(Some(match done {
                Ok(()) => (good.into(), false),
                Err(e) if elevated::cancelled(&e) => ("Nothing was changed".into(), false),
                Err(e) => (format!("It didn't work: {}", e.message()), true),
            }));
        });
    }

    /// Sets the clock from a server from now on; none: from nowhere.
    fn set_server(&mut self, server: &str) -> Note {
        if !server.is_empty() && !timezone::is_server(server) {
            let m = "Write a server's name, as time.windows.com";
            return Some((m.into(), true));
        }
        self.form.clear();
        let args = format!("--time-server {}", elevated::quoted(server));
        self.run(args, "Changed");
        None
    }

    fn internet_rows(&self) -> Vec<Row> {
        let (on, sub) = match &self.from {
            Some(From::Server(s)) => (true, format!("From {s}")),
            Some(From::Nowhere) => (false, "Only when you set it".into()),
            Some(From::Domain) => (true, "From the network this PC belongs to".into()),
            None => (false, "Windows doesn't say".into()),
        };
        let row = Row::new('\u{E774}', "Set the clock by itself", sub);
        let mut rows = match self.from {
            Some(From::Domain) | None => vec![row],
            _ => vec![row.switched(on, AUTO)],
        };
        if let Some(From::Server(now)) = &self.from {
            let mut buttons: Vec<_> = SERVERS
                .iter()
                .enumerate()
                .map(|(i, (l, s))| choice(*l, s.eq_ignore_ascii_case(now), SERVER + i))
                .collect();
            buttons.push(button("Set", OWN));
            rows.push(
                Row::new('\u{E968}', "Time server", "")
                    .field(self.form.field(OTHER, "Another one", BOX + OTHER, 180.0))
                    .with(buttons),
            );
        }
        rows
    }

    fn zone_rows(&self) -> Vec<Row> {
        let key = self.current.as_ref().map(|c| c.0.as_str());
        let now = self.zones.iter().find(|z| Some(z.key.as_str()) == key);
        let mut sub = now
            .map_or("Windows doesn't say", |z| &z.display)
            .to_string();
        if self.open {
            sub = match self.search.0.as_str() {
                "" => "Type to search".into(),
                q => format!("\u{201C}{q}\u{201D}"),
            };
        }
        let label = if self.open { "Close" } else { "Change" };
        let mut rows = Vec::new();
        if let Some(on) = self.zone_auto {
            let row = Row::new(
                '\u{E81D}',
                "Set the time zone by itself",
                "From where this PC is, when the location may be used",
            );
            rows.push(
                row.detail(asks(""))
                    .switched(on, ZONE_AUTO)
                    .with(vec![button("Location", PERMISSIONS)]),
            );
        }
        rows.push(Row::new('\u{E774}', "Time zone", sub).with(vec![button(label, ZONES)]));
        if self.open {
            let q = self.search.0.to_lowercase();
            rows.extend(
                self.zones
                    .iter()
                    .enumerate()
                    .filter(|(_, z)| z.display.to_lowercase().contains(&q))
                    .map(|(i, z)| Row::pick(&z.display, Some(z.key.as_str()) == key, ZONE + i)),
            );
        }
        if let Some((_, auto)) = &self.current {
            let row = Row::new(
                '\u{E706}',
                "Daylight saving",
                "The clock goes an hour forward and back with this zone's summer time",
            );
            rows.push(row.switched(*auto, DST));
        }
        rows
    }

    fn set_zone(&mut self, key: &str, auto: bool) -> Note {
        let r = timezone::set(key, auto);
        self.current = timezone::current();
        let e = r.err()?;
        Some((format!("The time zone stays: {}", e.message()), true))
    }
}

impl Source for TimePage {
    fn refresh(&mut self) {
        self.current = timezone::current();
        self.from = timezone::source();
        self.zone_auto = read_zone_by_itself();
    }

    fn woke(&mut self) -> Note {
        let note = self.worker.take().pop();
        self.from = timezone::source();
        self.zone_auto = read_zone_by_itself();
        self.current = timezone::current();
        note?
    }

    fn groups(&mut self) -> Vec<Group> {
        let now = clock::now();
        let time = String::from_utf16_lossy(&now.time_short());
        let date = String::from_utf16_lossy(&now.date_words("dddd, MMMM d, yyyy"));
        let mut rows = vec![
            Row::new('\u{E823}', time, date)
                .large()
                .detail(asks(""))
                .with(vec![
                    button("Get it from the internet", SYNC),
                    button("Set", SET),
                ]),
        ];
        if self.setting {
            let field = |i, hint| self.form.field(i, hint, BOX + i, 160.0);
            rows.push(Row::new('\u{E823}', "Time", "").field(field(TIME, "14:05")));
            rows.push(
                Row::new('\u{E787}', "Date", "Year, month, day")
                    .field(field(DATE, "2026-03-09"))
                    .with(vec![button("Cancel", CANCEL), primary("Set", SAVE)]),
            );
        }
        let region = Row::new(
            '\u{E775}',
            "How it is written",
            "12 or 24 hours, the order of day and month, the first day of a week",
        );
        vec![
            Group::new("", rows),
            Group::new("Where", self.zone_rows()),
            Group::new(
                "More",
                vec![
                    region.with(vec![button("Language & region", REGION)]),
                    Row::new(
                        '\u{E75B}',
                        "The dock's clock",
                        "Seconds, the numbers of weeks, the time in other places",
                    )
                    .with(vec![button("Dock", DOCK)]),
                ],
            ),
            Group::new("The internet's time", self.internet_rows()).asks(),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            SET => {
                let n = clock::now();
                self.setting = true;
                self.form.text[TIME].0 = format!("{:02}:{:02}", n.hour(), n.minute());
                self.form.text[DATE].0 = format!("{}-{:02}-{:02}", n.year(), n.month(), n.day());
                self.form.focus = Some(TIME);
            }
            SYNC => self.run("--sync-clock".into(), "The clock was set"),
            CANCEL => {
                self.setting = false;
                self.form.clear();
            }
            SAVE => return self.save(),
            ZONES => {
                self.open = !self.open;
                self.search = TextBox::default();
            }
            DST => {
                let (key, auto) = self.current.clone()?;
                return self.set_zone(&key, !auto);
            }
            REGION => crate::go(win, crate::SEC_REGION),
            PERMISSIONS => crate::go(win, crate::SEC_PERMISSIONS),
            ZONE_AUTO => {
                let on = !self.zone_auto?;
                let args = format!("--zone-by-itself {}", if on { "on" } else { "off" });
                let good = match on {
                    true => "Windows sets the time zone from now on",
                    false => "The time zone stays as you set it",
                };
                self.run(args, good);
            }
            DOCK => crate::go(win, crate::SEC_DOCK),
            AUTO => {
                let to = match self.from {
                    Some(From::Server(_)) => "",
                    _ => SERVERS[0].1,
                };
                return self.set_server(to);
            }
            OWN => {
                let name = self.form.get(OTHER).trim().to_string();
                return self.set_server(&name);
            }
            id if (SERVER..SERVER + SERVERS.len()).contains(&id) => {
                return self.set_server(SERVERS[id - SERVER].1);
            }
            id if id >= ZONE => {
                let z = self.zones.get(id - ZONE)?.clone();
                let auto = self.current.as_ref().is_none_or(|c| c.1);
                self.open = false;
                let note = self.set_zone(&z.key, auto);
                return note.or(Some((format!("Time zone: {}", z.display), false)));
            }
            id => {
                let i = id.checked_sub(BOX);
                self.form.focus = i.filter(|i| *i < self.form.text.len());
                self.open = false;
            }
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        if self.open && self.form.focus.is_none() {
            if c == '\u{1b}' {
                self.open = false;
                return Some(None);
            }
            return self.search.type_char(c).then_some(None);
        }
        match self.form.typed(c) {
            Typed::Nothing => return None,
            Typed::Changed => {}
            Typed::Done if self.form.focus == Some(OTHER) => {
                let name = self.form.get(OTHER).trim().to_string();
                return Some(self.set_server(&name));
            }
            Typed::Done => return Some(self.save()),
            Typed::Left => {
                self.setting = false;
                self.form.clear();
            }
        }
        Some(None)
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}

/// `--set-clock DATE TIME`, run elevated: the exit code.
pub fn set_command(date: &str, time: &str) -> u32 {
    match (parse_date(date), parse_time(time)) {
        (Some(d), Some(t)) => elevated::code_of(&clock::set(d, t)),
        _ => 87, // ERROR_INVALID_PARAMETER
    }
}

/// `--sync-clock`, run elevated: Windows' time service asks its server.
/// <https://learn.microsoft.com/en-us/windows-server/networking/windows-time-service/windows-time-service-tools-and-settings>
pub fn sync_command() -> u32 {
    let _ = services::start("W32Time"); // it may run already
    std::thread::sleep(std::time::Duration::from_secs(1));
    match elevated::quietly(&elevated::system32("w32tm.exe"), "/resync /force") {
        Ok(0) => 0,
        // An HRESULT: its Windows error.
        Ok(n) if n >> 16 == 0x8007 => n & 0xFFFF,
        Ok(_) => 31, // ERROR_GEN_FAILURE
        Err(e) => elevated::code_of(&Err(e)),
    }
}

/// `--zone-by-itself on|off`, run elevated: Windows' service that sets the time zone may start
/// when it is needed (and starts now, to look), or is turned off. The exit code.
pub fn zone_command(to: &str) -> u32 {
    use services::StartType as S;
    let r = match to {
        "on" => services::set_start(ZONE_SERVICE, S::Manual).map(|()| {
            let _ = services::start(ZONE_SERVICE); // it may run already
        }),
        "off" => services::set_start(ZONE_SERVICE, S::Disabled).map(|()| {
            let _ = services::stop(ZONE_SERVICE); // it may not run
        }),
        _ => return 87, // ERROR_INVALID_PARAMETER
    };
    elevated::code_of(&r)
}

/// `--time-server NAME`, run elevated: Windows' time service sets the clock from that server,
/// or from none when the name is empty. The exit code.
/// <https://learn.microsoft.com/en-us/windows-server/networking/windows-time-service/windows-time-service-tools-and-settings>
pub fn server_command(name: &str) -> u32 {
    if !name.is_empty() && !timezone::is_server(name) {
        return 87; // ERROR_INVALID_PARAMETER
    }
    let _ = services::start("W32Time"); // it may run already
    std::thread::sleep(std::time::Duration::from_secs(1));
    let args = match name {
        "" => "/config /syncfromflags:NO /update".to_string(),
        n => format!("/config /manualpeerlist:\"{n},0x9\" /syncfromflags:MANUAL /update"),
    };
    match elevated::quietly(&elevated::system32("w32tm.exe"), &args) {
        Ok(0) => 0,
        Ok(n) if n >> 16 == 0x8007 => n & 0xFFFF,
        Ok(_) => 31, // ERROR_GEN_FAILURE
        Err(e) => elevated::code_of(&Err(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_whether_the_zone_is_set_by_itself() {
        use services::StartType as S;
        assert_eq!(zone_by_itself(Some(S::Manual)), Some(true));
        assert_eq!(zone_by_itself(Some(S::Automatic)), Some(true));
        assert_eq!(zone_by_itself(Some(S::Disabled)), Some(false));
        assert_eq!(zone_by_itself(Some(S::Other(9))), None);
        assert_eq!(zone_by_itself(None), None);
    }

    #[test]
    fn reads_times_and_dates() {
        assert_eq!(parse_time("14:05"), Some((14, 5)));
        assert_eq!(parse_time(" 2:05 PM"), Some((14, 5)));
        assert_eq!(parse_time("12 am"), Some((0, 0)));
        assert_eq!(parse_time("12:30pm"), Some((12, 30)));
        assert_eq!(parse_time("25:00"), None);
        assert_eq!(parse_time("13 pm"), None);
        assert_eq!(parse_time("x"), None);
        assert_eq!(parse_date("2026-03-09"), Some((2026, 3, 9)));
        assert_eq!(parse_date("2024.2.29"), Some((2024, 2, 29)));
        assert_eq!(parse_date("2026-02-29"), None);
        assert_eq!(parse_date("2026-03-09-1"), None);
        assert_eq!(set_command("x", "y"), 87);
        assert_eq!(server_command("a b"), 87);
    }
}
