//! The saved settings: `%LOCALAPPDATA%\CrowShell\lighting.ini`, in the style of
//! `crow-config` (key = value, unknown lines kept, bad values fall back, written whole).
//!
//! ```text
//! on = true
//! all = breathing, #0a84ff, 100, 50
//! recent = #0a84ff, #ff453a
//! device.hid-048d-5711 = solid, #ff0000, 80, 50
//! device.goxlr-s210 = leave
//! allow.gpu-10de-2684-1043-889c = true
//! ```

use std::path::PathBuf;

use crate::effect::Look;
use crate::{Info, Rgb};

/// How many colors are remembered.
const RECENT: usize = 8;

/// What one device does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// What all devices do.
    Follow,
    Own(Look),
    /// Not touched.
    Leave,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Config {
    /// CrowShell controls the lights. Off at first.
    pub on: bool,
    /// What devices do that have nothing of their own.
    pub all: Look,
    /// Colors chosen lately, newest first.
    pub recent: Vec<Rgb>,
    devices: Vec<(String, Mode)>,
    /// Devices that are only touched because the user said yes to them.
    allowed: Vec<String>,
    extra: Vec<String>,
}

impl Config {
    pub fn parse(text: &str) -> Self {
        let mut c = Self::default();
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let l = line.trim();
            if l.is_empty() {
                continue;
            }
            let known = match l.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                Some(("on", v)) => {
                    c.on = matches!(v, "true" | "on" | "yes" | "1");
                    true
                }
                Some(("all", v)) => {
                    c.all = Look::parse(v).unwrap_or_default();
                    true
                }
                Some(("recent", v)) => {
                    c.recent = v.split(',').filter_map(Rgb::parse).take(RECENT).collect();
                    true
                }
                Some((k, v)) if k.starts_with("allow.") => {
                    c.allow(&k["allow.".len()..], v == "true");
                    true
                }
                Some((k, v)) => match k.strip_prefix("device.") {
                    Some(id) => {
                        let m = match v {
                            "leave" => Some(Mode::Leave),
                            "follow" => Some(Mode::Follow),
                            v => Look::parse(v).map(Mode::Own),
                        };
                        if let Some(m) = m {
                            c.set_mode(id, m);
                        }
                        true
                    }
                    None => false,
                },
                None => false,
            };
            if !known {
                c.extra.push(line.to_string());
            }
        }
        c
    }

    pub fn to_text(&self) -> String {
        let recent: Vec<String> = self.recent.iter().map(|c| c.hex()).collect();
        let mut out = format!(
            "on = {}\nall = {}\nrecent = {}\n",
            self.on,
            self.all.to_text(),
            recent.join(", ")
        );
        for (id, m) in &self.devices {
            let v = match m {
                Mode::Follow => "follow".into(),
                Mode::Leave => "leave".into(),
                Mode::Own(l) => l.to_text(),
            };
            out.push_str(&format!("device.{id} = {v}\n"));
        }
        for id in &self.allowed {
            out.push_str(&format!("allow.{id} = true\n"));
        }
        for l in &self.extra {
            out.push_str(l);
            out.push('\n');
        }
        out
    }

    pub fn path() -> Option<PathBuf> {
        Some(
            PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                .join("CrowShell")
                .join("lighting.ini"),
        )
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Write then rename, so a crash never leaves a half-written file.
        let tmp = p.with_extension("ini.tmp");
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(&tmp, &p)
    }

    pub fn mode(&self, d: &Info) -> Mode {
        match self.devices.iter().find(|(id, _)| *id == d.id) {
            Some((_, m)) => *m,
            None if d.left_alone_at_first() => Mode::Leave,
            None => Mode::Follow,
        }
    }

    pub fn set_mode(&mut self, id: &str, m: Mode) {
        match self.devices.iter_mut().find(|(i, _)| i == id) {
            Some((_, old)) => *old = m,
            None => self.devices.push((id.to_string(), m)),
        }
    }

    /// The user says yes to a device that is not touched otherwise, or takes it back.
    pub fn allow(&mut self, id: &str, yes: bool) {
        self.allowed.retain(|a| a != id);
        if yes {
            self.allowed.push(id.to_string());
        }
    }

    pub fn allowed(&self, id: &str) -> bool {
        self.allowed.iter().any(|a| a == id)
    }

    pub fn any_allowed(&self) -> bool {
        !self.allowed.is_empty()
    }

    /// What a device shows; `None`: it is not touched.
    pub fn look(&self, d: &Info) -> Option<Look> {
        if !self.on || d.consent && !self.allowed(&d.id) {
            return None;
        }
        match self.mode(d) {
            Mode::Follow => Some(self.all),
            Mode::Own(l) => Some(l),
            Mode::Leave => None,
        }
    }

    /// Puts a color at the front of the remembered ones.
    pub fn remember(&mut self, c: Rgb) {
        self.recent.retain(|&r| r != c);
        self.recent.insert(0, c);
        self.recent.truncate(RECENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Effect, Kind};

    fn device(id: &str, kind: Kind) -> Info {
        Info {
            id: id.into(),
            name: id.into(),
            kind,
            lights: vec![0.0],
            via: "",
            note: String::new(),
            windows_too: false,
            consent: false,
        }
    }

    #[test]
    fn round_trips_and_keeps_unknown_lines() {
        let mut c = Config {
            on: true,
            ..Config::default()
        };
        c.all.effect = Effect::Rainbow;
        c.remember(Rgb(1, 2, 3));
        c.remember(Rgb(4, 5, 6));
        c.remember(Rgb(1, 2, 3));
        assert_eq!(c.recent, [Rgb(1, 2, 3), Rgb(4, 5, 6)]);
        c.set_mode("a", Mode::Own(Look::default()));
        c.set_mode("b", Mode::Leave);
        c.set_mode("c", Mode::Follow);
        c.allow("card", true);
        c.extra.push("# mine".into());
        assert_eq!(Config::parse(&c.to_text()), c);
    }

    #[test]
    fn bad_values_fall_back() {
        let c = Config::parse("\u{FEFF}on = maybe\nall = disco\ndevice.a = nonsense\nx = y\n");
        assert!(!c.on);
        assert_eq!(c.all, Look::default());
        assert_eq!(c.mode(&device("a", Kind::Mouse)), Mode::Follow);
        assert!(c.to_text().contains("x = y"));
    }

    #[test]
    fn some_are_only_touched_when_the_user_said_yes() {
        let mut c = Config {
            on: true,
            ..Config::default()
        };
        let card = Info {
            consent: true,
            ..device("card", Kind::Gpu)
        };
        c.set_mode("card", Mode::Own(Look::default()));
        assert_eq!(c.look(&card), None);
        assert!(!c.any_allowed());
        c.allow("card", true);
        c.allow("card", true);
        assert_eq!(c.look(&card), Some(Look::default()));
        c.allow("card", false);
        assert_eq!(c.look(&card), None);
        for no in ["allow.card = false", "allow.card", "allow.other = true"] {
            assert!(!Config::parse(no).allowed("card"), "{no}");
        }
    }

    #[test]
    fn who_shows_what() {
        let mut c = Config::default();
        let (mouse, mixer) = (device("m", Kind::Mouse), device("x", Kind::Mixer));
        assert_eq!(c.look(&mouse), None);
        c.on = true;
        assert_eq!(c.look(&mouse), Some(c.all));
        // A mixer's colors mean something: only when asked.
        assert_eq!(c.look(&mixer), None);
        c.set_mode("x", Mode::Follow);
        assert_eq!(c.look(&mixer), Some(c.all));
        let own = Look {
            effect: Effect::Dark,
            ..Look::default()
        };
        c.set_mode("m", Mode::Own(own));
        assert_eq!(c.look(&mouse), Some(own));
        c.set_mode("m", Mode::Leave);
        assert_eq!(c.look(&mouse), None);
    }
}
