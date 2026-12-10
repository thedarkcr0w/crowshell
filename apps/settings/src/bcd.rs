//! How Windows starts: what `bcdedit` lists, read without knowing Windows' language (only the
//! headings and the word for "identifier" are translated), and the few changes made with it.
//! All of it needs an administrator: the functions that run it are called elevated.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/bcdedit--enum>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/bcdedit--bootsequence>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/bcdedit--set>

use crate::job;

const BCDEDIT: &str = "bcdedit.exe";
pub const MANAGER: &str = "{bootmgr}";

/// One system that can be started, or the menu they are chosen from.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Entry {
    pub id: String,
    values: Vec<(String, String)>,
}

impl Entry {
    pub fn get(&self, name: &str) -> Option<&str> {
        let found = self.values.iter().find(|(k, _)| k == name);
        found.map(|(_, v)| v.as_str())
    }
}

/// What `bcdedit /enum` printed (pure; unit tested).
pub fn parse<S: AsRef<str>>(lines: &[S]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut head = false;
    let mut last = String::new();
    for l in lines {
        let l = l.as_ref();
        if l.len() > 3 && l.chars().all(|c| c == '-') {
            // Under a heading: the next line is the identifier, whatever it is called.
            head = true;
            continue;
        }
        let Some((name, value)) = l.trim_end().split_once(char::is_whitespace) else {
            continue;
        };
        let value = value.trim();
        if head {
            // Some languages have a space in the word for it.
            let id = value.rsplit(char::is_whitespace).next().unwrap_or(value);
            if id.starts_with('{') {
                out.push(Entry {
                    id: id.to_string(),
                    values: Vec::new(),
                });
            }
            head = false;
        } else if let Some(e) = out.last_mut() {
            // A line that begins with spaces goes on with the one before.
            let name = if name.is_empty() {
                last.clone()
            } else {
                name.to_lowercase()
            };
            if value.is_empty() {
                continue;
            }
            e.values.push((name.clone(), value.to_string()));
            last = name;
        }
    }
    out
}

/// An id `bcdedit` takes, and nothing else.
pub fn is_id(s: &str) -> bool {
    let inner = s.strip_prefix('{').and_then(|s| s.strip_suffix('}'));
    inner.is_some_and(|i| {
        !i.is_empty() && i.len() <= 36 && i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// The id in a line such as "The entry was successfully copied to {...}.".
fn id_in(line: &str) -> Option<&str> {
    let from = line.find('{')?;
    let to = from + line[from..].find('}')?;
    Some(&line[from..=to]).filter(|i| is_id(i))
}

pub fn list() -> Vec<Entry> {
    job::output(BCDEDIT, "/enum")
        .map(|(lines, _)| parse(&lines))
        .unwrap_or_default()
}

pub fn set(args: &str) -> u32 {
    job::done(BCDEDIT, args)
}

/// Starts in safe mode the next time, and only then: not the usual entry is changed but a
/// copy of it made, which is started once. What comes after is a normal start by itself.
/// `Err` is an exit code.
pub fn safe_once(network: bool) -> Result<String, u32> {
    const NAME: &str = "Windows, safe mode (made by CrowShell)";
    // The copy made the last time does again.
    let before = job::output(BCDEDIT, "/enum osloader")
        .map(|(lines, _)| parse(&lines))
        .unwrap_or_default();
    let before = before
        .into_iter()
        .find(|e| e.get("description") == Some(NAME));
    let id = match before {
        Some(e) => e.id,
        None => {
            let (lines, code) = job::output(BCDEDIT, &format!("/copy {{current}} /d \"{NAME}\""))
                .map_err(|_| job::FAILED)?;
            let id = lines.iter().find_map(|l| id_in(l)).map(str::to_string);
            id.filter(|_| code == 0).ok_or(job::FAILED)?
        }
    };
    let kind = if network { "network" } else { "minimal" };
    let ok = |code: u32| if code == 0 { Ok(()) } else { Err(code) };
    ok(set(&format!("/set {id} safeboot {kind}")))?;
    // Not in the menu at each start.
    set(&format!("/displayorder {id} /remove"));
    ok(set(&format!("/bootsequence {id}")))?;
    Ok(id)
}

/// Starts normally from now on, whatever was set before, here or in Windows' msconfig.
pub fn normal(made: Option<&str>) -> u32 {
    let mut code = 0;
    for e in list() {
        if e.get("safeboot").is_some() && is_id(&e.id) {
            let r = set(&format!("/deletevalue {} safeboot", e.id));
            set(&format!("/deletevalue {} safebootalternateshell", e.id));
            code = code.max(r);
        }
    }
    // Both fail when there is nothing of the kind, which is as good.
    set(&format!("/deletevalue {MANAGER} bootsequence"));
    if let Some(id) = made.filter(|i| is_id(i) && i.len() == 38) {
        set(&format!("/delete {id}"));
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENGLISH: &str = r"
Windows Boot Manager
--------------------
identifier              {bootmgr}
device                  partition=\Device\HarddiskVolume1
description             Windows Boot Manager
default                 {current}
displayorder            {current}
                        {180df036-6d7e-11f1-85db-ff0e8261558e}
timeout                 30

Windows Boot Loader
-------------------
identifier              {current}
description             Windows 11
safeboot                Minimal
";

    const GERMAN: &str = r"
Windows-Startladeprogramm
-------------------------
Bezeichner              {current}
device                  partition=C:
description             Windows 11
";

    fn read(t: &str) -> Vec<Entry> {
        parse(&t.lines().collect::<Vec<_>>())
    }

    #[test]
    fn reads_what_bcdedit_lists() {
        let v = read(ENGLISH);
        assert_eq!(v.len(), 2);
        assert_eq!(
            (v[0].id.as_str(), v[0].get("timeout")),
            (MANAGER, Some("30"))
        );
        assert_eq!(v[0].get("default"), Some("{current}"));
        assert_eq!(
            v[0].values.iter().filter(|x| x.0 == "displayorder").count(),
            2
        );
        assert_eq!(v[1].get("safeboot"), Some("Minimal"));
        let v = read(GERMAN);
        assert_eq!(
            (v[0].id.as_str(), v[0].get("safeboot")),
            ("{current}", None)
        );
        assert_eq!(v[0].get("description"), Some("Windows 11"));
    }

    #[test]
    fn ids_only() {
        let id = "{180df036-6d7e-11f1-85db-ff0e8261558e}";
        assert_eq!(id_in(&format!("It was copied to {id}.")), Some(id));
        assert_eq!(id_in("The operation failed"), None);
        assert!(is_id("{current}") && is_id("{memdiag}"));
        for bad in ["current", "{a b}", "{} & calc", "{a}\" x", "{}"] {
            assert!(!is_id(bad), "{bad}");
        }
    }
}
