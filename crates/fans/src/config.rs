//! The saved settings: `%LOCALAPPDATA%\CrowShell\fans.ini`, in the style of `crow-config`
//! (key = value, unknown lines kept, bad values fall back to Automatic, written whole).
//!
//! ```text
//! on = true
//! all = automatic
//! group.1.name = Front Intake
//! group.1.fans = ite-2e-fan1, ite-2e-fan2
//! group.1.do = curve gpu0-core normal 35:30 50:40 65:60 80:100
//! fan.gpu0-fan0.name = Graphics card, left
//! fan.gpu0-fan0.do = fixed 45
//! fan.ite-2e-fan4.hidden = true
//! ```

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::curve::Curve;
use crate::{FLOOR, Fan};

/// What a fan, or several, should do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Plan {
    /// The BIOS or the graphics driver decides.
    #[default]
    Automatic,
    /// Percent.
    Fixed(u8),
    Curve(Curve),
}

impl Plan {
    pub fn parse(s: &str) -> Option<Self> {
        let (kind, rest) = s.split_once(' ').unwrap_or((s, ""));
        match kind {
            "automatic" => Some(Self::Automatic),
            "fixed" => {
                let p: u8 = rest.trim().parse().ok()?;
                (p <= 100).then_some(Self::Fixed(p))
            }
            "curve" => Curve::parse(rest).map(Self::Curve),
            _ => None,
        }
    }

    pub fn to_text(&self) -> String {
        match self {
            Self::Automatic => "automatic".into(),
            Self::Fixed(p) => format!("fixed {p}"),
            Self::Curve(c) => format!("curve {}", c.to_text()),
        }
    }
}

/// Fans the user put together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    id: u32,
    pub name: String,
    /// Their ids.
    pub fans: Vec<String>,
    /// `None`: what all fans do.
    pub plan: Option<Plan>,
}

/// What is set for one fan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Own {
    pub name: Option<String>,
    /// Not shown: nothing is connected there.
    pub hidden: bool,
    /// The user lets it stand still.
    pub stops: bool,
    /// `None`: what its group does.
    pub plan: Option<Plan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Off: everything is automatic, whatever else is set.
    pub on: bool,
    /// The case's and the processor's fans too where the board's firmware doesn't give them,
    /// through a driver the user installed. Off: nothing looks for it.
    pub board: bool,
    pub all: Plan,
    pub groups: Vec<Group>,
    fans: BTreeMap<String, Own>,
    extra: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            on: false,
            board: false,
            all: Plan::Automatic,
            groups: Vec::new(),
            fans: BTreeMap::new(),
            extra: Vec::new(),
        }
    }
}

/// Longest name of a fan or a group.
const NAME: usize = 40;

/// A name as it is kept: one line, not too long. `None` when nothing is left.
pub fn tidy(name: &str) -> Option<String> {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name: String = name.trim().chars().take(NAME).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_string())
}

fn yes(v: &str) -> bool {
    matches!(v, "true" | "on" | "yes" | "1")
}

impl Config {
    pub fn parse(text: &str) -> Self {
        let mut c = Self::default();
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let l = line.trim();
            if l.is_empty() {
                continue;
            }
            let known = l
                .split_once('=')
                .is_some_and(|(k, v)| c.take(k.trim(), v.trim()));
            if !known {
                c.extra.push(line.to_string());
            }
        }
        // A fan is in one group.
        let mut seen: Vec<String> = Vec::new();
        for g in &mut c.groups {
            g.fans.retain(|f| {
                let new = !seen.contains(f);
                if new {
                    seen.push(f.clone());
                }
                new
            });
            if g.name.is_empty() {
                g.name = format!("Group {}", g.id);
            }
        }
        c
    }

    /// One line of the file; whether it is known.
    fn take(&mut self, key: &str, v: &str) -> bool {
        match key {
            "on" => self.on = yes(v),
            "board" => self.board = yes(v),
            "all" => self.all = Plan::parse(v).unwrap_or_default(),
            _ => {
                let mut parts = key.splitn(3, '.');
                let (Some(kind), Some(id), Some(what)) = (parts.next(), parts.next(), parts.next())
                else {
                    return false;
                };
                return match kind {
                    "group" => id
                        .parse()
                        .is_ok_and(|id| Self::take_group(self.group_of(id), what, v)),
                    "fan" => Self::take_fan(self.fans.entry(id.into()).or_default(), what, v),
                    _ => false,
                };
            }
        }
        true
    }

    fn group_of(&mut self, id: u32) -> &mut Group {
        let at = match self.groups.iter().position(|g| g.id == id) {
            Some(i) => i,
            None => {
                self.groups.push(Group {
                    id,
                    ..Group::default()
                });
                self.groups.len() - 1
            }
        };
        &mut self.groups[at]
    }

    fn take_group(g: &mut Group, what: &str, v: &str) -> bool {
        match what {
            "name" => g.name = tidy(v).unwrap_or_default(),
            "fans" => {
                let ids = v.split(',').map(str::trim).filter(|i| !i.is_empty());
                g.fans = ids.map(String::from).collect();
            }
            // Nonsense is no speed to run at.
            "do" => g.plan = Some(Plan::parse(v).unwrap_or_default()),
            _ => return false,
        }
        true
    }

    fn take_fan(f: &mut Own, what: &str, v: &str) -> bool {
        match what {
            "name" => f.name = tidy(v),
            "hidden" => f.hidden = yes(v),
            "stops" => f.stops = yes(v),
            "do" => f.plan = Some(Plan::parse(v).unwrap_or_default()),
            _ => return false,
        }
        true
    }

    pub fn to_text(&self) -> String {
        let mut out = format!(
            "on = {}\nboard = {}\nall = {}\n",
            self.on,
            self.board,
            self.all.to_text()
        );
        for g in &self.groups {
            let id = g.id;
            out.push_str(&format!("group.{id}.name = {}\n", g.name));
            out.push_str(&format!("group.{id}.fans = {}\n", g.fans.join(", ")));
            if let Some(p) = &g.plan {
                out.push_str(&format!("group.{id}.do = {}\n", p.to_text()));
            }
        }
        for (id, f) in &self.fans {
            if let Some(n) = &f.name {
                out.push_str(&format!("fan.{id}.name = {n}\n"));
            }
            for (what, on) in [("hidden", f.hidden), ("stops", f.stops)] {
                if on {
                    out.push_str(&format!("fan.{id}.{what} = true\n"));
                }
            }
            if let Some(p) = &f.plan {
                out.push_str(&format!("fan.{id}.do = {}\n", p.to_text()));
            }
        }
        for l in &self.extra {
            out.push_str(l);
            out.push('\n');
        }
        out
    }

    pub fn path() -> Option<PathBuf> {
        Some(crate::folder()?.join("fans.ini"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        crate::write(&p, &self.to_text())
    }

    /// Something has to be kept: the worker should run.
    pub fn wants(&self) -> bool {
        let kept = |p: &Plan| *p != Plan::Automatic;
        self.on
            && (kept(&self.all)
                || self
                    .groups
                    .iter()
                    .filter(|g| !g.fans.is_empty())
                    .filter_map(|g| g.plan.as_ref())
                    .any(kept)
                || self.fans.values().filter_map(|f| f.plan.as_ref()).any(kept))
    }

    /// What is set for a fan.
    pub fn own(&self, id: &str) -> Own {
        self.fans.get(id).cloned().unwrap_or_default()
    }

    pub fn change(&mut self, id: &str, f: impl FnOnce(&mut Own)) {
        let own = self.fans.entry(id.into()).or_default();
        f(own);
        if *own == Own::default() {
            self.fans.remove(id);
        }
    }

    /// What a fan is called.
    pub fn name(&self, fan: &Fan) -> String {
        self.own(&fan.id).name.unwrap_or_else(|| fan.name.clone())
    }

    /// The group a fan is in.
    pub fn group(&self, id: &str) -> Option<usize> {
        self.groups
            .iter()
            .position(|g| g.fans.iter().any(|f| f == id))
    }

    /// What a fan should do: its own plan, or its group's, or that of all fans.
    pub fn plan(&self, id: &str) -> Plan {
        if !self.on {
            return Plan::Automatic;
        }
        let own = self.fans.get(id).and_then(|f| f.plan.clone());
        own.or_else(|| self.groups.get(self.group(id)?)?.plan.clone())
            .unwrap_or_else(|| self.all.clone())
    }

    /// A new group; which one it is.
    pub fn add_group(&mut self, name: &str) -> Option<usize> {
        let name = tidy(name)?;
        let id = self.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
        self.groups.push(Group {
            id,
            name,
            ..Group::default()
        });
        Some(self.groups.len() - 1)
    }

    /// Puts a fan into a group, or (`None`) into none.
    pub fn put(&mut self, fan: &str, group: Option<usize>) {
        for g in &mut self.groups {
            g.fans.retain(|f| f != fan);
        }
        if let Some(g) = group.and_then(|g| self.groups.get_mut(g)) {
            g.fans.push(fan.into());
        }
    }

    /// The speed `want` as a fan may be set to it: never below its floor, unless the user
    /// lets it stand still and it can.
    pub fn clamp(&self, fan: &Fan, want: u8) -> u8 {
        if want == 0 && fan.may_stop && self.own(&fan.id).stops {
            return 0;
        }
        want.clamp(fan.floor.clamp(FLOOR, 100), 100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Can;
    use crate::curve::Preset;

    fn fan(id: &str, floor: u8, may_stop: bool) -> Fan {
        Fan {
            id: id.into(),
            name: format!("Fan {id}"),
            via: "",
            can: Can::Yes,
            floor,
            may_stop,
        }
    }

    #[test]
    fn round_trips_and_keeps_unknown_lines() {
        let mut c = Config::default();
        assert!(!c.on && !c.board && !c.wants());
        c.on = true;
        let g = c.add_group("  Front Intake\r\n").unwrap();
        assert_eq!(c.groups[g].name, "Front Intake");
        assert_eq!(c.add_group(" \t"), None);
        c.put("a", Some(g));
        c.put("b", Some(g));
        c.groups[g].plan = Some(Plan::Curve(Curve::new("gpu0-core", Preset::Quiet)));
        c.change("a", |f| {
            f.name = Some("Left = the big one".into());
            f.hidden = true;
        });
        c.change("c", |f| f.plan = Some(Plan::Fixed(45)));
        c.change("d", |f| f.hidden = true);
        c.change("d", |f| f.hidden = false);
        c.extra.push("# mine".into());
        let text = c.to_text();
        assert_eq!(Config::parse(&text), c);
        assert!(!text.contains("fan.d"), "nothing to say about it");
        assert!(c.wants());
        c.on = false;
        assert!(!c.wants());
    }

    #[test]
    fn nonsense_is_automatic() {
        let c = Config::parse(
            "\u{FEFF}on = true\nall = fixed 300\nfan.a.do = curve gpu0 normal 80:10 20:90\n\
             group.1.do = warp\ngroup.1.fans = a, b\ngroup.2.fans = b, c\nfan.a.odd = 1\n\
             group.x.name = y\n",
        );
        assert_eq!(c.all, Plan::Automatic);
        for id in ["a", "b", "c", "z"] {
            assert_eq!(c.plan(id), Plan::Automatic);
        }
        assert!(!c.wants());
        assert_eq!((c.group("b"), c.group("c")), (Some(0), Some(1)));
        assert_eq!(c.groups[0].name, "Group 1");
        assert!(c.to_text().contains("fan.a.odd = 1"));
        assert!(c.to_text().contains("group.x.name = y"));
    }

    #[test]
    fn who_does_what() {
        let mut c = Config {
            on: true,
            all: Plan::Fixed(40),
            ..Config::default()
        };
        assert_eq!(c.plan("a"), Plan::Fixed(40));
        let front = c.add_group("Front").unwrap();
        let back = c.add_group("Back").unwrap();
        c.put("a", Some(front));
        assert_eq!(c.plan("a"), Plan::Fixed(40), "as all fans");
        c.groups[front].plan = Some(Plan::Fixed(60));
        c.groups[back].plan = Some(Plan::Automatic);
        assert_eq!(c.plan("a"), Plan::Fixed(60));
        c.put("a", Some(back));
        assert_eq!(c.group("a"), Some(back));
        assert_eq!(c.plan("a"), Plan::Automatic);
        c.change("a", |f| f.plan = Some(Plan::Fixed(80)));
        assert_eq!(c.plan("a"), Plan::Fixed(80));
        c.put("a", None);
        assert_eq!(c.group("a"), None);
        c.on = false;
        assert_eq!(c.plan("a"), Plan::Automatic);
        let f = fan("a", 25, false);
        assert_eq!(c.name(&f), "Fan a");
    }

    #[test]
    fn floors_hold() {
        let mut c = Config::default();
        assert_eq!(c.clamp(&fan("a", 25, false), 0), 25);
        assert_eq!(c.clamp(&fan("a", 60, true), 10), 60);
        assert_eq!(c.clamp(&fan("a", 30, true), 0), 30, "not asked for");
        c.change("a", |f| f.stops = true);
        assert_eq!(c.clamp(&fan("a", 30, true), 0), 0);
        assert_eq!(c.clamp(&fan("a", 30, true), 5), 30);
        assert_eq!(c.clamp(&fan("a", 30, false), 0), 30, "it can't stand still");
        assert_eq!(c.clamp(&fan("a", 30, true), 255), 100);
    }
}
