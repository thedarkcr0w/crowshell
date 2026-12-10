//! Programs that are to be started once, at the next sign-in: the `RunOnce` registry keys,
//! which installers that ask for a restart finish with. Explorer runs them where it is the
//! shell.
//!
//! An entry is deleted before its command is run, so that one that goes wrong is not run
//! again and again; a `!` in front of its name has it deleted afterwards. In safe mode only
//! those with a `*` are run. Those for all users are run one after the other, by an
//! administrator.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getsystemmetrics> (`SM_CLEANBOOT`)

use std::time::Duration;

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CLEANBOOT};

use crate::registry::{self, Key, Root};

const USUAL: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";
const OLD: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\RunOnce";
/// None is waited for longer than this.
const PATIENCE: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// For all users.
    Machine,
    /// The same, of 32-bit programs.
    Machine32,
    User,
}

impl Place {
    /// It takes an administrator.
    pub fn all_users(self) -> bool {
        self != Place::User
    }

    fn key(self) -> Key {
        match self {
            Place::Machine => Key::new(Root::LocalMachine, USUAL),
            Place::Machine32 => Key::new(Root::LocalMachine, OLD),
            Place::User => Key::new(Root::CurrentUser, USUAL),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Once {
    pub place: Place,
    /// Its value's name, with what is in front of it.
    pub name: String,
    pub command: String,
}

/// All there are, as they are run. Only reads.
pub fn list() -> Vec<Once> {
    let mut out = Vec::new();
    for (place, root, sub) in [
        (Place::Machine, HKEY_LOCAL_MACHINE, USUAL),
        (Place::Machine32, HKEY_LOCAL_MACHINE, OLD),
        (Place::User, HKEY_CURRENT_USER, USUAL),
    ] {
        for (name, command) in crate::startup::string_values(root, sub) {
            out.push(Once {
                place,
                name,
                command,
            });
        }
    }
    // SAFETY: a plain query.
    let safe_mode = unsafe { GetSystemMetrics(SM_CLEANBOOT) } != 0;
    out.retain(|o| wanted(o, safe_mode));
    out
}

/// What is in front of a name.
fn marks(name: &str) -> &str {
    &name[..name.len() - name.trim_start_matches(['!', '*']).len()]
}

/// (Pure; unit tested.)
fn wanted(o: &Once, safe_mode: bool) -> bool {
    let nothing = o.command.trim().is_empty() || o.name.is_empty();
    !nothing && (!safe_mode || marks(&o.name).contains('*'))
}

/// Runs one: `delete` deletes its entry, `start` starts its command and waits for it if it
/// is told to. (Pure otherwise; unit tested.)
fn run_one(
    o: &Once,
    delete: &mut dyn FnMut(&Once) -> crate::Result<()>,
    start: &mut dyn FnMut(&Once, bool) -> crate::Result<()>,
) -> crate::Result<()> {
    let later = marks(&o.name).contains('!');
    if !later {
        // One that stays would be run at every sign-in.
        delete(o)?;
    }
    start(o, later || o.place.all_users())?;
    match later {
        true => delete(o),
        false => Ok(()),
    }
}

/// Runs those for all users (an administrator must), or the user's own. Blocks, as long as
/// installers take. `said` hears what was done.
pub fn run(all_users: bool, said: &mut dyn FnMut(&Once, crate::Result<()>)) {
    let mut delete = |o: &Once| registry::delete_value(&o.place.key(), &o.name);
    let mut start = |o: &Once, wait| {
        let command = crate::startup::expand_env(&o.command);
        let (program, args) = crate::installed::split_command(&command);
        match wait {
            true => crate::shell::run_and_wait(&program, &args, PATIENCE),
            false => crate::shell::run(&program, &args),
        }
    };
    for o in list() {
        if o.place.all_users() == all_users {
            let r = run_one(&o, &mut delete, &mut start);
            said(&o, r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn once(place: Place, name: &str) -> Once {
        Once {
            place,
            name: name.into(),
            command: "x.exe".into(),
        }
    }

    /// What is done for an entry, in order. Nothing is run and no registry is touched.
    fn done(o: &Once, deletes: bool, starts: bool) -> (Vec<&'static str>, bool) {
        let log = RefCell::new(Vec::new());
        let answer = |yes: bool| match yes {
            true => Ok(()),
            false => Err(crate::Error::empty()),
        };
        let r = run_one(
            o,
            &mut |_| {
                log.borrow_mut().push("delete");
                answer(deletes)
            },
            &mut |_, wait| {
                log.borrow_mut().push(if wait { "wait" } else { "start" });
                answer(starts)
            },
        );
        let ok = r.is_ok();
        (log.into_inner(), ok)
    }

    #[test]
    fn entries_are_deleted_before_they_run() {
        let user = once(Place::User, "Setup");
        assert_eq!(done(&user, true, true), (vec!["delete", "start"], true));
        // Never run when it would come again.
        assert_eq!(done(&user, false, true), (vec!["delete"], false));
        assert_eq!(done(&user, true, false), (vec!["delete", "start"], false));
        let all = once(Place::Machine, "Setup");
        assert_eq!(done(&all, true, true), (vec!["delete", "wait"], true));
    }

    #[test]
    fn some_are_deleted_afterwards() {
        for name in ["!Setup", "*!Setup", "!*Setup"] {
            let o = once(Place::User, name);
            assert_eq!(done(&o, true, true), (vec!["wait", "delete"], true));
            // It didn't run: it stays.
            assert_eq!(done(&o, true, false), (vec!["wait"], false));
        }
        let o = once(Place::User, "Set!up");
        assert_eq!(done(&o, true, true).0, ["delete", "start"]);
    }

    #[test]
    fn in_safe_mode_only_some_run() {
        let is = |name: &str, safe| wanted(&once(Place::User, name), safe);
        assert!(is("a", false) && !is("a", true));
        assert!(is("*a", true) && is("!*a", true) && !is("a*", true));
        let mut o = once(Place::User, "a");
        o.command = "  ".into();
        assert!(!wanted(&o, false));
    }

    /// Reads only.
    #[test]
    fn reads_the_keys() {
        for o in list() {
            assert!(!o.name.is_empty());
        }
    }
}
