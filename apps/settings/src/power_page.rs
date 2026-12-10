//! Settings > Power: power status, the power plan, when the screen turns off and the PC
//! sleeps, what the power buttons do, what else saves power, and the session's power actions
//! (signing out, restarting and shutting down need a second click).

use crow_win32::power::{self, Plan, Setting, Status};
use crow_win32::{Win, session};

use crate::page::{Armed, Group, Note, Row, Source, Tone, choice};

/// Choices for timeouts, seconds (0: never).
const TIMES: [(u32, &str); 7] = [
    (60, "1 min"),
    (300, "5 min"),
    (600, "10 min"),
    (900, "15 min"),
    (1800, "30 min"),
    (3600, "1 hour"),
    (0, "Never"),
];
const BUTTON: [(u32, &str); 5] = [
    (0, "Nothing"),
    (4, "Screen off"),
    (1, "Sleep"),
    (2, "Hibernate"),
    (3, "Shut down"),
];
const LID: [(u32, &str); 4] = [
    (0, "Nothing"),
    (1, "Sleep"),
    (2, "Hibernate"),
    (3, "Shut down"),
];
const WAKE: [(u32, &str); 3] = [(0, "Never"), (2, "Important ones"), (1, "Any")];
const ON_OFF: [(u32, &str); 2] = [(1, "On"), (0, "Off")];
const LINK: [(u32, &str); 3] = [(0, "Off"), (1, "Some"), (2, "Most")];
const MOST: [(u32, &str); 4] = [(50, "50%"), (80, "80%"), (99, "99%"), (100, "100%")];
const COOLING: [(u32, &str); 2] = [(1, "Faster fans"), (0, "Slower processor")];

struct Line {
    setting: Setting,
    glyph: char,
    title: &'static str,
    sub: &'static str,
    /// Empty for a time.
    choices: &'static [(u32, &'static str)],
}

const fn line(
    setting: Setting,
    glyph: char,
    title: &'static str,
    sub: &'static str,
    choices: &'static [(u32, &'static str)],
) -> Line {
    Line {
        setting,
        glyph,
        title,
        sub,
        choices,
    }
}

const LINES: [Line; 11] = [
    line(
        Setting::Screen,
        '\u{E7F4}',
        "Turn off the screen after",
        "",
        &[],
    ),
    line(
        Setting::Sleep,
        '\u{E708}',
        "Put the PC to sleep after",
        "",
        &[],
    ),
    line(Setting::Hibernate, '\u{E7E8}', "Hibernate after", "", &[]),
    line(
        Setting::PowerButton,
        '\u{E7E8}',
        "The power button",
        "What pressing it does",
        &BUTTON,
    ),
    line(
        Setting::SleepButton,
        '\u{E708}',
        "The sleep button",
        "What the key on the keyboard does",
        &LID,
    ),
    line(
        Setting::Lid,
        '\u{E7F8}',
        "Closing the lid",
        "What it does",
        &LID,
    ),
    line(
        Setting::WakeTimers,
        '\u{E823}',
        "Wake from sleep",
        "For alarms and scheduled tasks",
        &WAKE,
    ),
    line(Setting::Disk, '\u{EDA2}', "Stop hard disks after", "", &[]),
    line(
        Setting::UsbSuspend,
        '\u{E88E}',
        "USB sleeps when idle",
        "Off if a USB device drops out",
        &ON_OFF,
    ),
    line(
        Setting::PcieSaving,
        '\u{E950}',
        "PCI Express saves power",
        "Off if a card stutters",
        &LINK,
    ),
    line(
        Setting::CpuMost,
        '\u{E9D9}',
        "Processor at most",
        "Under 100% it does not boost, and stays cooler",
        &MOST,
    ),
];
/// The processor's cooling shows only where there is a battery to spare.
const COOLING_LINE: Line = line(
    Setting::Cooling,
    '\u{E9CA}',
    "When it gets hot",
    "Fans turn faster first, or the processor slows down first",
    &COOLING,
);

#[derive(Clone, Copy)]
enum Action {
    Lock,
    SignOut,
    Sleep,
    Hibernate,
    Restart,
    ShutDown,
}

const ACTIONS: [(Action, &str); 6] = [
    (Action::Lock, "Lock"),
    (Action::SignOut, "Sign out"),
    (Action::Sleep, "Sleep"),
    (Action::Hibernate, "Hibernate"),
    (Action::Restart, "Restart"),
    (Action::ShutDown, "Shut down"),
];

const ACTION: usize = 1;
const PLAN: usize = 50;
/// Choice `c` of line `l`, plugged in or on battery: `CHOICE + (2 * l + battery) * 20 + c`.
const CHOICE: usize = 100;

/// A line as it is shown.
struct Shown {
    line: &'static Line,
    /// Whether these are the values on battery.
    battery: bool,
    now: u32,
    choices: Vec<(u32, String)>,
}

pub struct PowerPage {
    status: Status,
    plans: Vec<Plan>,
    can: power::Can,
    shown: Vec<Shown>,
    armed: Armed,
}

fn duration_text(s: u32) -> String {
    match s {
        0 => "Never".into(),
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s if s >= 60 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// The choices of a line, with what is set now among them.
fn choices(l: &Line, now: u32) -> Vec<(u32, String)> {
    let times = l.choices.is_empty();
    let all = if times { &TIMES[..] } else { l.choices };
    let mut v: Vec<(u32, String)> = all.iter().map(|(s, l)| (*s, l.to_string())).collect();
    if !v.iter().any(|(s, _)| *s == now) {
        if times {
            // In order, "Never" last.
            let at = v.iter().position(|(s, _)| *s == 0 || *s > now);
            v.insert(at.unwrap_or(v.len()), (now, duration_text(now)));
        } else if matches!(l.setting, Setting::CpuMost) {
            let at = v.iter().position(|(s, _)| *s > now);
            v.insert(at.unwrap_or(v.len()), (now, format!("{now}%")));
        }
    }
    v
}

impl PowerPage {
    pub fn new() -> Self {
        let mut p = Self {
            status: Status::default(),
            plans: Vec::new(),
            can: power::can(),
            shown: Vec::new(),
            armed: Armed::default(),
        };
        p.refresh();
        p
    }

    fn lines(&self) -> Vec<&'static Line> {
        let shows = |l: &&Line| match l.setting {
            Setting::Lid => self.can.lid,
            Setting::SleepButton => self.can.sleep_button,
            Setting::Hibernate => self.can.hibernate,
            _ => true,
        };
        let mut v: Vec<&Line> = LINES.iter().filter(shows).collect();
        if self.status.has_battery {
            v.push(&COOLING_LINE);
        }
        v
    }

    fn rows(&self, wanted: impl Fn(Setting) -> bool) -> Vec<Row> {
        let rows = self.shown.iter().enumerate();
        rows.filter(|(_, s)| wanted(s.line.setting))
            .map(|(i, s)| {
                let l = s.line;
                let sub = match (l.sub, self.status.has_battery, s.battery) {
                    ("", true, true) => "On battery",
                    ("", true, false) => "Plugged in",
                    (sub, _, _) => sub,
                };
                let buttons = s
                    .choices
                    .iter()
                    .enumerate()
                    .filter(|(_, (v, _))| self.can.hibernate || !is_hibernate(l.setting, *v))
                    .map(|(c, (v, label))| choice(label, *v == s.now, CHOICE + i * 20 + c))
                    .collect();
                Row::new(l.glyph, l.title, sub).with(buttons)
            })
            .collect()
    }
}

fn is_hibernate(s: Setting, value: u32) -> bool {
    matches!(
        s,
        Setting::PowerButton | Setting::SleepButton | Setting::Lid
    ) && value == 2
}

fn status_row(s: &Status) -> Row {
    let (glyph, title, sub) = match (s.has_battery, s.on_ac) {
        (true, ac) => {
            let charging = if s.charging { " \u{B7} charging" } else { "" };
            (
                if ac == Some(true) {
                    '\u{E83E}'
                } else {
                    '\u{E859}'
                },
                format!("Battery {}%{charging}", s.battery.unwrap_or(0)),
                match ac {
                    Some(true) => "Plugged in",
                    _ => "On battery",
                },
            )
        }
        _ => (
            '\u{E945}',
            "Plugged in".to_string(),
            "This PC has no battery",
        ),
    };
    let saver = if s.saver {
        " \u{B7} battery saver on"
    } else {
        ""
    };
    Row::new(glyph, title, format!("{sub}{saver}")).tone(Tone::Good)
}

impl Source for PowerPage {
    fn refresh(&mut self) {
        self.status = power::status();
        self.plans = power::plans();
        let sides = if self.status.has_battery { 2 } else { 1 };
        let mut shown = Vec::new();
        for line in self.lines() {
            let Some((ac, dc)) = power::read(line.setting) else {
                continue;
            };
            // What is the same for both sides is one line, except the times.
            let sides = if line.sub.is_empty() { sides } else { 1 };
            for battery in [false, true].into_iter().take(sides) {
                let now = if battery { dc } else { ac };
                shown.push(Shown {
                    line,
                    battery,
                    now,
                    choices: choices(line, now),
                });
            }
        }
        self.shown = shown;
    }

    fn groups(&mut self) -> Vec<Group> {
        let actions = ACTIONS
            .iter()
            .enumerate()
            .filter(|(_, a)| !matches!(a.0, Action::Hibernate) || self.can.hibernate)
            .map(|(i, (_, label))| self.armed.button(label, ACTION + i))
            .collect();
        let plans = self
            .plans
            .iter()
            .enumerate()
            .map(|(i, p)| Row::pick(&p.name, p.active, PLAN + i))
            .collect();
        let sleeps = |s| matches!(s, Setting::Screen | Setting::Sleep | Setting::Hibernate);
        let presses = |s| {
            matches!(
                s,
                Setting::PowerButton | Setting::SleepButton | Setting::Lid
            )
        };
        vec![
            Group::new("", vec![status_row(&self.status).with(actions)]),
            Group::new("Power plan", plans),
            Group::new("Screen and sleep", self.rows(sleeps)),
            Group::new("Buttons", self.rows(presses)),
            Group::new("Saving power", self.rows(|s| !sleeps(s) && !presses(s))),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let r = if id >= CHOICE {
            let (i, c) = ((id - CHOICE) / 20, (id - CHOICE) % 20);
            let s = self.shown.get(i)?;
            let value = s.choices.get(c)?.0;
            if s.line.sub.is_empty() {
                power::write(s.line.setting, s.battery, value)
            } else {
                power::write(s.line.setting, false, value)
                    .and_then(|()| power::write(s.line.setting, true, value))
            }
        } else if id >= PLAN {
            power::set_plan(&self.plans.get(id - PLAN)?.guid)
        } else {
            let a = ACTIONS.get(id.checked_sub(ACTION)?)?.0;
            let twice = matches!(
                a,
                Action::SignOut | Action::Restart | Action::ShutDown | Action::Hibernate
            );
            if twice && !self.armed.click(id, win) {
                return None;
            }
            match a {
                Action::Lock => session::lock(),
                Action::SignOut => session::sign_out(),
                Action::Sleep => session::sleep(),
                Action::Hibernate => session::hibernate(),
                Action::Restart => session::restart(),
                Action::ShutDown => session::shut_down(),
            }
        };
        self.refresh();
        r.err()
            .map(|e| (format!("Can't do that: {}", e.message()), true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_set_is_among_the_choices() {
        let has = |v: Vec<(u32, String)>| v.iter().map(|x| x.0).collect::<Vec<_>>();
        let time = &LINES[0];
        assert_eq!(has(choices(time, 600)).len(), TIMES.len());
        assert_eq!(has(choices(time, 120))[..3], [60, 120, 300]);
        assert_eq!(has(choices(time, 7200))[5..], [3600, 7200, 0]);
        let cpu = LINES.iter().find(|l| l.title == "Processor at most");
        assert_eq!(has(choices(cpu.unwrap(), 70)), [50, 70, 80, 99, 100]);
    }
}
