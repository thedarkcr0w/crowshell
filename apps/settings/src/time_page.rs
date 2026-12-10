//! Settings > Date & time: the time and date now, setting them (or letting a time server do
//! it), the time zone (with Windows' whole list to pick from) and the automatic daylight
//! saving adjustment (`crow_win32::timezone`). Setting the clock needs an administrator: this
//! program runs itself elevated for it (`--set-clock`, `--sync-clock`).

use crow_win32::timezone::{self, Zone};
use crow_win32::{Win, clock, elevated, services};

use crate::page::{Form, Group, Note, Row, Source, TextBox, Typed, Worker, button, primary};

const SET: usize = 1;
const SYNC: usize = 2;
const CANCEL: usize = 3;
const SAVE: usize = 4;
const ZONES: usize = 5;
const DST: usize = 6;
const REGION: usize = 7;
const BOX: usize = 10;
const ZONE: usize = 100;

const TIME: usize = 0;
const DATE: usize = 1;

pub struct TimePage {
    zones: Vec<Zone>,
    current: Option<(String, bool)>,
    open: bool,
    search: TextBox,
    setting: bool,
    form: Form<2>,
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

    fn zone_rows(&self) -> Vec<Row> {
        let key = self.current.as_ref().map(|c| c.0.as_str());
        let now = self.zones.iter().find(|z| Some(z.key.as_str()) == key);
        let mut sub = now.map_or("Windows doesn't say", |z| &z.display).to_string();
        if self.open {
            sub = match self.search.0.as_str() {
                "" => "Type to search".into(),
                q => format!("\u{201C}{q}\u{201D}"),
            };
        }
        let label = if self.open { "Close" } else { "Change" };
        let mut rows =
            vec![Row::new('\u{E774}', "Time zone", sub).with(vec![button(label, ZONES)])];
        if self.open {
            let q = self.search.0.to_lowercase();
            rows.extend(
                self.zones
                    .iter()
                    .enumerate()
                    .filter(|(_, z)| z.display.to_lowercase().contains(&q))
                    .map(|(i, z)| {
                        Row::pick(&z.display, Some(z.key.as_str()) == key, ZONE + i)
                    }),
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
    }

    fn woke(&mut self) -> Note {
        self.worker.take().pop()?
    }

    fn groups(&mut self) -> Vec<Group> {
        let now = clock::now();
        let time = String::from_utf16_lossy(&now.time_short());
        let date = String::from_utf16_lossy(&now.date_picture("dddd, MMMM d, yyyy"));
        let mut rows = vec![Row::new('\u{E823}', time, date).large().with(vec![
            button("Get it from the internet", SYNC),
            button("Set", SET),
        ])];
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
                vec![region.with(vec![button("Language & region", REGION)])],
            ),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            SET => {
                let n = clock::now();
                self.setting = true;
                self.form.text[TIME].0 = format!("{:02}:{:02}", n.hour(), n.minute());
                self.form.text[DATE].0 =
                    format!("{}-{:02}-{:02}", n.year(), n.month(), n.day());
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
            id if id >= ZONE => {
                let z = self.zones.get(id - ZONE)?.clone();
                let auto = self.current.as_ref().is_none_or(|c| c.1);
                self.open = false;
                let note = self.set_zone(&z.key, auto);
                return note.or(Some((format!("Time zone: {}", z.display), false)));
            }
            id => self.form.focus = id.checked_sub(BOX),
        }
        None
    }

    fn typed(&mut self, c: char, _: Win) -> Option<Note> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
