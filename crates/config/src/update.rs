//! Updates of CrowShell from its GitHub releases: what the user chose
//! (`%LOCALAPPDATA%\CrowShell\update.ini`), how versions compare ([`Version`], semver), and what
//! the daily check found, which the dock tells of (`updates\found` and `updates\told`).
//!
//! The version this is, is [`crate::CROWSHELL_VERSION`]. Settings asks GitHub
//! (`apps/settings/src/updater.rs`); the dock only starts that (`crowshell-settings
//! --check-updates`), at most once a day, and only when the user turned it on: CrowShell never
//! goes on the internet unasked.

use std::cmp::Ordering;
use std::path::PathBuf;

/// A day, in seconds.
pub const DAY: u64 = 86_400;

/// The registered message the check posts to the dock when it found a newer version.
pub const FOUND_MESSAGE: &str = "CrowShell.UpdateFound";

/// What the user chose.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Update {
    /// Look once a day (off: only when "Check for updates" is clicked).
    pub daily: bool,
    /// Pre-releases count too.
    pub prereleases: bool,
    /// When GitHub last answered a check, seconds since 1970 (0: never).
    pub last_check: u64,
}

impl Update {
    pub fn path() -> Option<PathBuf> {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(local.join("CrowShell").join("update.ini"))
    }

    /// Reads `key = value` lines; what is missing or wrong stays as it usually is.
    pub fn parse(text: &str) -> Self {
        let mut u = Self::default();
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            let flag = |now: bool| match v {
                "true" => true,
                "false" => false,
                _ => now,
            };
            match k.trim() {
                "daily" => u.daily = flag(u.daily),
                "prereleases" => u.prereleases = flag(u.prereleases),
                "last_check" => u.last_check = v.parse().unwrap_or(u.last_check),
                _ => {}
            }
        }
        u
    }

    pub fn to_text(&self) -> String {
        format!(
            "daily = {}\nprereleases = {}\nlast_check = {}\n",
            self.daily, self.prereleases, self.last_check
        )
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| crate::file::load(&p))
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        crate::file::save(&p, &self.to_text())
    }

    /// Changes what is in the file now (another program may have written it since it was
    /// read here), and saves it.
    pub fn change(f: impl FnOnce(&mut Self)) -> std::io::Result<Self> {
        let mut u = Self::load();
        f(&mut u);
        u.save().map(|()| u)
    }

    /// The daily check is to be done now (pure; unit tested). A clock that was put back does
    /// not wait for the day it was put back from.
    pub fn due(&self, now: u64) -> bool {
        self.daily && (now < self.last_check || now - self.last_check >= DAY)
    }
}

/// Seconds since 1970.
pub fn now() -> u64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    t.map_or(0, |d| d.as_secs())
}

/// Where downloads, logs and what the daily check found are kept:
/// `%LOCALAPPDATA%\CrowShell\updates`.
pub fn folder() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join("updates"))
}

fn read_version(name: &str) -> Option<Version> {
    let text = std::fs::read_to_string(folder()?.join(name)).ok()?;
    Version::parse(&text)
}

fn write_version(name: &str, v: Option<&Version>) -> std::io::Result<()> {
    let dir = folder().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
    let p = dir.join(name);
    match v {
        Some(v) => crate::file::save(&p, &v.to_string()),
        None => match std::fs::remove_file(p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}

/// The newest version the daily check found, newer than the one installed then.
pub fn found() -> Option<Version> {
    read_version("found")
}

pub fn set_found(v: Option<&Version>) -> std::io::Result<()> {
    write_version("found", v)
}

/// The version the dock last told of.
pub fn told() -> Option<Version> {
    read_version("told")
}

pub fn set_told(v: &Version) -> std::io::Result<()> {
    write_version("told", Some(v))
}

/// Whether the dock is to tell of `found` (pure; unit tested): it is newer than what runs,
/// and was not told of yet.
pub fn to_tell(installed: &Version, found: Option<&Version>, told: Option<&Version>) -> bool {
    found.is_some_and(|f| f > installed && Some(f) != told)
}

/// A version as semver has it: "1.2.3", "1.2.3-beta.2"; a "v" before it (a tag) and build
/// data after a "+" are left out. Pre-releases come before their version, and "-alpha" before
/// "-alpha.1" before "-beta" before "-beta.2" before "-beta.11".
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// The pre-release's parts; none for a release.
    pub pre: Vec<String>,
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

impl Version {
    /// (Pure; unit tested.) "0.2" is taken for "0.2.0".
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
        let s = s.split_once('+').map_or(s, |(v, _)| v);
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let mut parts = core.split('.');
        let number = |p: Option<&str>| match p {
            Some(p) if digits(p) => p.parse::<u64>().ok(),
            Some(_) => None,
            None => Some(0),
        };
        let major = number(Some(parts.next()?))?;
        let (minor, patch) = (number(parts.next())?, number(parts.next())?);
        if parts.next().is_some() {
            return None;
        }
        let pre: Vec<String> = match pre {
            None => Vec::new(),
            Some(p) => p.split('.').map(String::from).collect(),
        };
        let fine = |i: &String| {
            let chars = i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
            // Numbers without leading zeros, as semver has them.
            !i.is_empty() && chars && !(digits(i) && i.len() > 1 && i.starts_with('0'))
        };
        pre.iter().all(fine).then_some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn is_pre(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if self.is_pre() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

/// Two parts of pre-releases: numbers by their value, before words, which go by ASCII.
fn part_order(a: &str, b: &str) -> Ordering {
    match (digits(a), digits(b)) {
        // No leading zeros: the longer number is the larger.
        (true, true) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}

impl Ord for Version {
    fn cmp(&self, o: &Self) -> Ordering {
        let core = (self.major, self.minor, self.patch).cmp(&(o.major, o.minor, o.patch));
        core.then_with(|| match (self.is_pre(), o.is_pre()) {
            (false, false) => Ordering::Equal,
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (true, true) => {
                let parts = self.pre.iter().zip(&o.pre);
                let first = parts.map(|(a, b)| part_order(a, b)).find(|c| c.is_ne());
                first.unwrap_or_else(|| self.pre.len().cmp(&o.pre.len()))
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap_or_else(|| panic!("{s}"))
    }

    #[test]
    fn versions_read() {
        assert_eq!(v("v0.2.0").to_string(), "0.2.0");
        assert_eq!(v(" V1.2.3-beta.2+build.5 \n").to_string(), "1.2.3-beta.2");
        assert_eq!(v("0.2"), v("0.2.0"));
        assert_eq!(v("3"), v("3.0.0"));
        assert_eq!(
            v(crate::CROWSHELL_VERSION).to_string(),
            crate::CROWSHELL_VERSION
        );
        for bad in [
            "",
            "v",
            "x.1.2",
            "1.2.3.4",
            "1..2",
            "1.2.3-",
            "1.2.3-a..b",
            "1.2.3-01",
            "1.2.3-a_b",
            "-1.2.3",
            "1.2.x",
            "99999999999999999999.0.0",
            "CrowShell 1.0",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn versions_compare_as_semver_says() {
        // semver.org, 11.4.
        let order = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "1.0.1",
            "1.1.0",
            "1.10.0",
            "2.0.0-0",
            "2.0.0",
        ];
        for w in order.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
            assert!(v(w[1]) > v(w[0]));
        }
        assert_eq!(v("v1.0.0").cmp(&v("1.0.0+other")), Ordering::Equal);
        assert!(v("0.0.1") < v("v0.2.0"));
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0-12345678901234567890") > v("1.0.0-9"));
    }

    #[test]
    fn tells_once_of_what_is_newer() {
        let (now, new, newer) = (v("0.1.0"), v("0.2.0"), v("0.3.0"));
        assert!(to_tell(&now, Some(&new), None));
        assert!(!to_tell(&now, Some(&new), Some(&new)));
        assert!(to_tell(&now, Some(&newer), Some(&new)));
        assert!(!to_tell(&newer, Some(&new), None));
        assert!(!to_tell(&new, Some(&new), None));
        assert!(!to_tell(&now, None, None));
    }

    #[test]
    fn once_a_day_and_only_when_wanted() {
        let mut u = Update::default();
        assert!(!u.due(1_000_000));
        u.daily = true;
        assert!(u.due(1_000_000));
        u.last_check = 1_000_000;
        assert!(!u.due(1_000_000 + DAY - 1));
        assert!(u.due(1_000_000 + DAY));
        // The clock was put back.
        assert!(u.due(5));
    }

    #[test]
    fn reads_what_it_writes_and_survives_the_rest() {
        let u = Update {
            daily: true,
            prereleases: true,
            last_check: 1_765_000_000,
        };
        assert_eq!(Update::parse(&u.to_text()), u);
        let bad = "daily = yes\nlast_check = soon\n\u{FEFF}prereleases\n=\nprereleases = true";
        assert_eq!(
            Update::parse(bad),
            Update {
                prereleases: true,
                ..Default::default()
            }
        );
        // Off unless the user turns it on.
        assert_eq!(Update::parse(""), Update::default());
        assert!(!Update::default().daily && !Update::default().prereleases);
    }
}
