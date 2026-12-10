//! Which apps may use the camera, the microphone and the like, and when each did last.
//!
//! Windows keeps the answers of the signed-in user in the registry, and those for everybody
//! on the PC beside them (only read here):
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore`, with
//! a key for each thing, in which `Value` is `Allow` or `Deny`; one for each Store app, by its
//! family name; and `NonPackaged` for all other programs, in which there is one for each that
//! used the thing. **Microsoft documents these settings, but not these values**; they are what
//! the pages of Windows' own Settings write, and the only way to them without Explorer. Values
//! that are not there are left to Windows.
//!
//! - <https://support.microsoft.com/en-us/windows/app-permissions-aea98a7c-b61a-1930-6ed0-47f0ed2ee15c>
//! - <https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-privacy>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.security.authorization.appcapabilityaccess.appcapability>

use crate::registry::{self, Key, Kind, Root, Value};

const STORE: &str =
    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";
const OTHERS: &str = "NonPackaged";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Last {
    Never,
    /// FILETIME (UTC).
    At(u64),
    /// It uses it.
    Now,
}

/// An app that asked for the thing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// A Store app's family name, or a program's path.
    pub name: String,
    pub store: bool,
    /// `None`: it was never decided. For programs: they are decided on together.
    pub may: Option<bool>,
    pub last: Last,
}

/// What Windows keeps about one thing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Thing {
    /// Apps of this user may use it.
    pub may: Option<bool>,
    /// So may programs that are not Store apps.
    pub programs_may: Option<bool>,
    /// Nobody on this PC may.
    pub off_for_all: bool,
    /// The last to use it first.
    pub apps: Vec<App>,
}

fn key(path: &str) -> Key {
    Key::new(Root::CurrentUser, path)
}

fn answer(v: Option<&Value>) -> Option<bool> {
    match v?.text().as_str() {
        "Allow" => Some(true),
        "Deny" => Some(false),
        _ => None, // "Prompt": it asks each time
    }
}

fn value(values: &[Value], name: &str) -> Option<bool> {
    answer(values.iter().find(|v| v.name.eq_ignore_ascii_case(name)))
}

fn number(values: &[Value], name: &str) -> u64 {
    let v = values.iter().find(|v| v.name.eq_ignore_ascii_case(name));
    v.and_then(Value::number).unwrap_or(0)
}

/// When it was used last. `runs`: the app still runs. Without it, one that was cut off would
/// seem to use the microphone for ever. (Pure; unit tested.)
fn last(start: u64, stop: u64, runs: bool) -> Last {
    match (start, stop) {
        (0, 0) => Last::Never,
        (start, 0) if !runs => Last::At(start),
        (_, 0) => Last::Now,
        (_, stop) => Last::At(stop),
    }
}

/// The path a program's key is named by: `\` is written `#`. One that has a `#` in its name
/// reads the same; `exists` tells which. (Pure; unit tested.)
fn program_path(key: &str, exists: impl Fn(&str) -> bool) -> String {
    let plain = key.replace('#', r"\");
    if exists(&plain) || key.matches('#').count() > 12 {
        return plain;
    }
    // One of them may be a real one: never the first, after the drive.
    let at: Vec<usize> = key.match_indices('#').map(|(i, _)| i).skip(1).collect();
    at.iter()
        .map(|&i| {
            let mut s = plain.clone();
            s.replace_range(i..i + 1, "#");
            s
        })
        .find(|p| exists(p))
        .unwrap_or(plain)
}

/// Where Windows keeps what it knows about a thing, below `HKEY_CURRENT_USER`.
pub fn key_of(id: &str) -> String {
    format!(r"{STORE}\{id}")
}

/// What Windows keeps about the thing it calls `id` ("webcam"); nothing when it does not know
/// it.
pub fn read(id: &str) -> Option<Thing> {
    let path = key_of(id);
    let at = key(&path);
    let here = registry::values(&at).ok()?;
    let all = registry::values(&Key::new(Root::LocalMachine, &path)).unwrap_or_default();
    let mut t = Thing {
        may: value(&here, "Value"),
        off_for_all: value(&all, "Value") == Some(false),
        ..Default::default()
    };
    // Only what seems to use it now needs looking for.
    let running = std::cell::OnceCell::new();
    let runs = |path: &str| {
        let all = running.get_or_init(|| crate::procs::snapshot().unwrap_or_default());
        let file = path.rsplit('\\').next().unwrap_or_default();
        all.iter()
            .filter(|p| p.exe.eq_ignore_ascii_case(file))
            .filter_map(|p| crate::process::image_path(p.pid).ok())
            .any(|p| p.eq_ignore_ascii_case(path))
    };
    let used = |values: &[Value], program: Option<&str>| {
        let (start, stop) = (
            number(values, "LastUsedTimeStart"),
            number(values, "LastUsedTimeStop"),
        );
        let unfinished = start != 0 && stop == 0;
        last(start, stop, !unfinished || program.is_none_or(runs))
    };
    for child in registry::keys(&at).ok()? {
        let values = registry::values(&at.child(&child.name)).unwrap_or_default();
        if child.name.eq_ignore_ascii_case(OTHERS) {
            t.programs_may = value(&values, "Value");
            let others = at.child(&child.name);
            for p in registry::keys(&others).unwrap_or_default() {
                let values = registry::values(&others.child(&p.name)).unwrap_or_default();
                let path = program_path(&p.name, |p| std::path::Path::new(p).is_file());
                t.apps.push(App {
                    last: used(&values, Some(&path)),
                    name: path.clone(),
                    store: false,
                    may: None,
                });
            }
            continue;
        }
        t.apps.push(App {
            name: child.name,
            store: true,
            may: value(&values, "Value"),
            last: used(&values, None),
        });
    }
    t.apps.sort_by_key(|a| std::cmp::Reverse(a.last));
    Some(t)
}

/// Whose answer is changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who<'a> {
    /// All apps of this user.
    All,
    /// Programs that are not Store apps.
    Programs,
    /// A Store app, by its family name.
    App(&'a str),
}

/// Lets apps use a thing, or not. Only an answer that Windows has already is changed.
pub fn allow(id: &str, who: Who<'_>, yes: bool) -> crate::Result<()> {
    let path = match who {
        Who::All => format!(r"{STORE}\{id}"),
        Who::Programs => format!(r"{STORE}\{id}\{OTHERS}"),
        Who::App(name) => format!(r"{STORE}\{id}\{name}"),
    };
    let text = if yes { "Allow" } else { "Deny" };
    let v = Value::parse("Value", Kind::Text, text).map_err(|_| crate::Error::empty())?;
    registry::set(&key(&path), &v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_it_was_used() {
        assert_eq!(last(0, 0, true), Last::Never);
        assert_eq!(last(5, 9, true), Last::At(9));
        assert_eq!(last(5, 0, true), Last::Now);
        assert_eq!(last(5, 0, false), Last::At(5));
        assert!(Last::Now > Last::At(u64::MAX) && Last::At(0) > Last::Never);
    }

    #[test]
    fn programs_by_their_keys() {
        let none = |_: &str| false;
        let key = "C:#Program Files#A#a.exe";
        assert_eq!(program_path(key, none), r"C:\Program Files\A\a.exe");
        // A folder with a # in its name.
        let real = r"C:\C# things\b.exe";
        let key = "C:#C# things#b.exe";
        assert_eq!(program_path(key, |p| p == real), real);
    }

    #[test]
    fn answers() {
        let v = |t: &str| Value::parse("Value", Kind::Text, t).unwrap();
        assert_eq!(value(&[v("Allow")], "value"), Some(true));
        assert_eq!(value(&[v("Deny")], "Value"), Some(false));
        assert_eq!(value(&[v("Prompt")], "Value"), None);
        assert_eq!(value(&[], "Value"), None);
        let q = Value::parse("LastUsedTimeStop", Kind::BigNumber, "7").unwrap();
        assert_eq!(number(&[q], "LastUsedTimeStop"), 7);
    }

    /// Counts only: apps are not printed.
    #[test]
    fn reads_the_store() {
        for id in ["webcam", "microphone", "location", "no such thing"] {
            let t = read(id);
            println!(
                "{id}: {:?}, {:?} apps",
                t.as_ref().map(|t| (t.may, t.programs_may, t.off_for_all)),
                t.as_ref().map(|t| t.apps.len())
            );
        }
        assert_eq!(read("no such thing"), None);
    }
}
