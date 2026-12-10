//! What the pages about people and security have an administrator do (`crow_win32::errand`):
//! each errand is a list of words, the first of which says what it is. Passwords are among
//! them, so they travel through the errand's pipe, never on a command line, and nothing here
//! is ever printed.

use crow_win32::defender::{self, Exclusion, Left, Quarantined};
use crow_win32::errand::{self, Failure};
use crow_win32::power::{self, Setting};
use crow_win32::{bitlocker, people};

use crate::page::Note;

type Done = Result<Vec<String>, String>;

/// Has an administrator do it: what it found. Blocks: workers only.
pub fn ask(words: &[&str]) -> Result<Vec<String>, Failure> {
    errand::run(words, perform)
}

/// The same, for what finds nothing: `good` when it was done, or why not.
pub fn have_done(words: &[&str], good: &str) -> Note {
    Some(match ask(words) {
        Ok(_) => (good.to_string(), false),
        Err(e) => e.note(),
    })
}

/// `--errand PIPE`, run elevated: the exit code.
pub fn serve(pipe: &str) -> u32 {
    errand::serve(pipe, perform)
}

fn perform(words: &[String]) -> Done {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["people", rest @ ..] => of_people(rest).map(|()| Vec::new()),
        ["wake", yes] => ask_on_wake(*yes == "1").map(|()| Vec::new()),
        ["virus", rest @ ..] => of_viruses(rest),
        ["drive", rest @ ..] => of_drives(rest),
        _ => unknown(),
    }
}

fn unknown<T>() -> Result<T, String> {
    Err("That isn't known here".into())
}

fn of_people(words: &[&str]) -> Result<(), String> {
    match *words {
        ["add", name, password, admin] => people::add(name, password, admin == "1"),
        ["admin", name, asker, yes] => people::set_admin(name, asker, yes == "1"),
        ["group", name, asker, group, yes] => people::set_group(name, asker, group, yes == "1"),
        ["rename", name, asker, to] => people::rename(name, asker, to),
        ["full", name, full] => people::set_full_name(name, full),
        ["password", name, asker, password] => people::set_password(name, asker, password),
        ["enable", name, asker, yes] => people::set_enabled(name, asker, yes == "1"),
        ["must-change", name, yes] => people::must_change(name, yes == "1"),
        ["remove", name, asker, files] => people::remove(name, asker, files == "1"),
        _ => unknown(),
    }
}

/// Whether the password is asked for when the PC wakes up, plugged in or not.
pub fn ask_on_wake(yes: bool) -> Result<(), String> {
    for battery in [false, true] {
        power::write(Setting::Password, battery, u32::from(yes))
            .map_err(|e| format!("Not changed: {}", e.message()))?;
    }
    Ok(())
}

fn of_viruses(words: &[&str]) -> Done {
    let win = |r: crow_win32::Result<()>| r.map_err(|e| format!("It didn't work: {}", e.message()));
    let nothing = Vec::new();
    match *words {
        ["found"] => {
            let f = defender::findings().map_err(|e| format!("Can't be read: {}", e.message()))?;
            Ok(f.iter().map(|f| f.pack()).collect())
        }
        ["quarantine"] => {
            let q = defender::quarantine()?;
            Ok(q.into_iter()
                .flat_map(|q| [q.name, q.place, q.when])
                .collect())
        }
        ["restore", name, place] => defender::restore(&Quarantined {
            name: name.into(),
            place: place.into(),
            when: String::new(),
        })
        .map(|()| nothing),
        ["clean"] => win(defender::remove_found()).map(|()| nothing),
        ["offline"] => win(defender::scan_offline()).map(|()| nothing),
        ["exclusions"] => {
            let s = defender::status().map_err(|e| format!("Can't be read: {}", e.message()))?;
            let all = s.exclusions.unwrap_or_default();
            Ok(all
                .into_iter()
                .flat_map(|e| [e.kind.name().to_string(), e.what])
                .collect())
        }
        ["guarded"] => {
            let all = defender::guarded().map_err(|e| format!("Can't be read: {}", e.message()))?;
            Ok(all
                .into_iter()
                .flat_map(|e| [e.kind.name().to_string(), e.what])
                .collect())
        }
        ["exclude", kind, what, yes] => {
            let kind = Left::named(kind).ok_or("That isn't known here")?;
            let e = Exclusion {
                kind,
                what: what.into(),
            };
            win(defender::exclude(&e, yes == "1")).map(|()| nothing)
        }
        _ => unknown(),
    }
}

fn of_drives(words: &[&str]) -> Done {
    if let ["list"] = words {
        return Ok(bitlocker::list()?.iter().map(|d| d.pack()).collect());
    }
    let [what, letter, rest @ ..] = words else {
        return unknown();
    };
    let letter = letter.chars().next().ok_or("Which drive?")?;
    match (*what, rest) {
        ("key", [file]) => bitlocker::save_key(letter, file.as_ref()),
        ("forget-key", []) => bitlocker::forget_key(letter),
        ("on", [password, file]) => bitlocker::turn_on(letter, password, file.as_ref()),
        ("off", []) => bitlocker::turn_off(letter),
        ("suspend", []) => bitlocker::suspend(letter),
        ("resume", []) => bitlocker::resume(letter),
        ("pause", [yes]) => bitlocker::pause(letter, *yes == "1"),
        ("unlock", [secret]) => bitlocker::unlock(letter, secret),
        _ => unknown(),
    }
    .map(|()| Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing that does anything is asked for here.
    #[test]
    fn only_what_is_known() {
        let p = |w: &[&str]| perform(&w.iter().map(|w| w.to_string()).collect::<Vec<_>>());
        for w in [
            &[][..],
            &["people"],
            &["people", "add"],
            &["virus", "exclude", "Everything", "x", "1"],
            &["drive", "on"],
            &["drive", "on", "", "", ""],
            &["format", "C"],
        ] {
            assert!(p(w).is_err(), "{w:?}");
        }
    }
}
