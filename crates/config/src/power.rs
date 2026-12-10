//! Power plans that are used by themselves (`power.*`): while something fills the screen,
//! while some apps run, on battery, at times. The dock does it ([`Rules::wanted`] says which,
//! [`step`] what to do about it), and puts the plan there was back afterwards.

use crate::{NightSchedule, parse_bool};

/// Plans are their GUIDs; "" is none.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Rules {
    pub on: bool,
    /// While a window fills its screen.
    pub full_screen: String,
    /// While one of `apps` runs (paths of programs).
    pub apps: Vec<String>,
    pub apps_plan: String,
    pub battery: String,
    /// Between these times.
    pub hours: Option<NightSchedule>,
    pub hours_plan: String,
}

/// Why a plan is wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    App,
    FullScreen,
    Battery,
    Hours,
}

/// How things are.
#[derive(Clone, Copy, Debug, Default)]
pub struct Now<'a> {
    pub full_screen: bool,
    /// The programs that have windows.
    pub apps: &'a [&'a str],
    pub on_battery: bool,
    /// After midnight.
    pub minute: u16,
}

impl Rules {
    /// The plan that is wanted now; the first that applies.
    pub fn wanted(&self, now: &Now<'_>) -> Option<(&str, Why)> {
        if !self.on {
            return None;
        }
        let runs = self
            .apps
            .iter()
            .any(|a| now.apps.iter().any(|b| a.eq_ignore_ascii_case(b)));
        let at = self.hours.is_some_and(|h| h.contains(now.minute));
        let rules = [
            (&self.apps_plan, Why::App, runs),
            (&self.full_screen, Why::FullScreen, now.full_screen),
            (&self.battery, Why::Battery, now.on_battery),
            (&self.hours_plan, Why::Hours, at),
        ];
        rules
            .into_iter()
            .find(|(plan, _, applies)| *applies && !plan.is_empty())
            .map(|(plan, why, _)| (plan.as_str(), why))
    }

    /// Whether one of the rules uses a plan.
    pub fn uses(&self, plan: &str) -> bool {
        let all = [
            &self.full_screen,
            &self.apps_plan,
            &self.battery,
            &self.hours_plan,
        ];
        all.iter().any(|p| p.eq_ignore_ascii_case(plan))
    }

    /// A line of the settings, without its "power."; `None` when it is none of these.
    pub(crate) fn line(&mut self, key: &str, v: &str) -> Option<bool> {
        match key {
            "switch" => return Some(parse_bool(v).map(|b| self.on = b).is_some()),
            "full_screen" => self.full_screen = v.into(),
            "apps" => {
                // No Windows path has a "|" in it.
                let all = v.split('|').map(str::trim).filter(|p| !p.is_empty());
                self.apps = all.map(String::from).collect();
            }
            "apps_plan" => self.apps_plan = v.into(),
            "battery" => self.battery = v.into(),
            "hours" => {
                self.hours = NightSchedule::parse(v);
                return Some(self.hours.is_some());
            }
            "hours_plan" => self.hours_plan = v.into(),
            _ => return None,
        }
        Some(true)
    }

    /// The lines; none while all is as at first.
    pub(crate) fn to_text(&self) -> String {
        let mut out = String::new();
        if *self == Self::default() {
            return out;
        }
        let hours = self.hours.map(NightSchedule::to_text).unwrap_or_default();
        for (k, v) in [
            ("switch", self.on.to_string()),
            ("full_screen", self.full_screen.clone()),
            ("apps", self.apps.join("|")),
            ("apps_plan", self.apps_plan.clone()),
            ("battery", self.battery.clone()),
            ("hours", hours),
            ("hours_plan", self.hours_plan.clone()),
        ] {
            if !v.is_empty() {
                out.push_str(&format!("power.{k} = {v}\n"));
            }
        }
        out
    }
}

/// The plan the dock switched to, and the one there was before.
pub type Held<T> = Option<(T, T)>;

/// What the dock does about the plan: `active` is the one in use, `want` the one that is
/// wanted. Returns the plan to switch to and what is held then. A plan the user chose
/// meanwhile stays.
pub fn step<T: Copy + PartialEq>(
    active: T,
    held: Held<T>,
    want: Option<T>,
) -> (Option<T>, Held<T>) {
    match (want, held) {
        (None, None) => (None, None),
        (Some(w), None) if w == active => (None, None),
        (Some(w), None) => (Some(w), Some((w, active))),
        (Some(w), Some((ours, _))) if ours == w => (None, held),
        (Some(w), Some((ours, before))) => {
            let before = if active == ours { before } else { active };
            match (w == active, w == before) {
                (false, true) => (Some(w), None),
                (true, _) => (None, None),
                _ => (Some(w), Some((w, before))),
            }
        }
        (None, Some((ours, before))) => {
            let back = active == ours && ours != before;
            (back.then_some(before), None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    #[test]
    fn the_first_rule_that_applies() {
        let (s, problems) = Settings::parse(
            "power.switch = on\npower.full_screen = G\npower.apps = C:\\a.exe|D:\\b.exe\n\
             power.apps_plan = A\npower.battery = B\npower.hours = 23:00-07:00\n\
             power.hours_plan = H\npower.other = 1\n",
        );
        assert!(problems.is_empty());
        assert!(s.to_text().contains("power.other = 1"));
        assert_eq!(Settings::parse(&s.to_text()).0, s);
        let want = |now: Now<'_>| s.power.wanted(&now).map(|w| w.0.to_string());
        let plain = Now {
            minute: 12 * 60,
            ..Default::default()
        };
        assert_eq!(want(plain), None);
        let night = Now {
            minute: 30,
            ..plain
        };
        assert_eq!(want(night).as_deref(), Some("H"));
        let full = Now {
            full_screen: true,
            on_battery: true,
            ..plain
        };
        assert_eq!(want(full).as_deref(), Some("G"));
        let apps = ["d:\\B.EXE"];
        assert_eq!(
            want(Now {
                apps: &apps,
                ..full
            })
            .as_deref(),
            Some("A")
        );
        assert!(s.power.uses("a") && !s.power.uses("x"));
        let off = Rules {
            on: false,
            ..s.power.clone()
        };
        assert_eq!(off.wanted(&full), None);
        assert_eq!(Settings::default().to_text().find("power."), None);
    }

    #[test]
    fn the_plan_comes_back() {
        let held = Some(('g', 'b'));
        // A game begins and ends.
        assert_eq!(step('b', None, Some('g')), (Some('g'), held));
        assert_eq!(step('g', held, Some('g')), (None, held));
        assert_eq!(step('g', held, None), (Some('b'), None));
        // It was the one in use.
        assert_eq!(step('g', None, Some('g')), (None, None));
        // Another rule takes over, and back.
        assert_eq!(step('g', held, Some('a')), (Some('a'), Some(('a', 'b'))));
        assert_eq!(step('g', held, Some('b')), (Some('b'), None));
        // The user chose another meanwhile: it stays.
        assert_eq!(step('x', held, None), (None, None));
        assert_eq!(step('x', held, Some('g')), (None, held));
        assert_eq!(step('x', held, Some('a')), (Some('a'), Some(('a', 'x'))));
        assert_eq!(step('a', held, Some('a')), (None, None));
    }
}
