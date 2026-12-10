//! Environment variables, as they are kept for this user and for the whole PC.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/procthread/environment-variables>
//! - <https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-settingchange>

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Environment::SetEnvironmentVariableW;
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::{PCWSTR, w};

use crate::registry::{self, Key, Kind, Root, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    /// Only this user's programs.
    User,
    /// Everyone's; administrators change them.
    System,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Variable {
    pub name: String,
    pub value: String,
    /// Other variables in it (%SystemRoot%) are filled in.
    pub expand: bool,
}

fn key(scope: Scope) -> Key {
    match scope {
        Scope::User => Key::new(Root::CurrentUser, "Environment"),
        Scope::System => Key::new(
            Root::LocalMachine,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
    }
}

/// The variables of a scope, by name.
pub fn list(scope: Scope) -> crate::Result<Vec<Variable>> {
    Ok(registry::values(&key(scope))?
        .into_iter()
        .filter(|v| !v.name.is_empty() && matches!(v.kind, Kind::Text | Kind::Expand))
        .map(|v| Variable {
            value: v.text(),
            expand: v.kind == Kind::Expand,
            name: v.name,
        })
        .collect())
}

/// Writes a variable. Running programs keep what they have until [`announce`] tells those
/// that listen.
pub fn set(scope: Scope, v: &Variable) -> crate::Result<()> {
    use windows::Win32::Foundation::E_INVALIDARG;
    let kind = if v.expand { Kind::Expand } else { Kind::Text };
    if v.name.is_empty() || v.name.contains('=') {
        return Err(E_INVALIDARG.into());
    }
    let value = Value::parse(&v.name, kind, &v.value).map_err(|_| E_INVALIDARG)?;
    registry::set(&key(scope), &value)
}

pub fn delete(scope: Scope, name: &str) -> crate::Result<()> {
    registry::delete_value(&key(scope), name)
}

/// Tells every window that the environment changed, so that programs started from the
/// ones that listen (the Start menu, terminals' settings) get the new one. It waits for each
/// window, though not for those that hang and for others only briefly: **worker threads
/// only**. (The message carries a pointer, so it cannot be sent without waiting.)
pub fn announce() {
    // SAFETY: the string is static; Windows copies it to the other processes.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(w!("Environment").0 as isize),
            SMTO_ABORTIFHUNG,
            300,
            None,
        );
    }
}

/// Takes the kept variables over into this process, for the programs it will start. A
/// shell does this when it hears that the environment changed. Paths are the PC's and
/// then the user's, as at sign-in.
pub fn reload() {
    let mut all: Vec<Variable> = list(Scope::System).unwrap_or_default();
    for mut v in list(Scope::User).unwrap_or_default() {
        match all
            .iter_mut()
            .find(|a| a.name.eq_ignore_ascii_case(&v.name))
        {
            Some(a) if v.name.eq_ignore_ascii_case("path") => {
                a.value = format!("{};{}", a.value.trim_end_matches(';'), v.value);
                a.expand |= v.expand;
            }
            Some(a) => {
                // Keeps the PC's spelling of the name.
                v.name = a.name.clone();
                *a = v;
            }
            None => all.push(v),
        }
    }
    // The user's name, not the one services run as.
    let keep = |n: &str| ["username", "userprofile"].contains(&n.to_lowercase().as_str());
    for v in all.iter().filter(|v| !keep(&v.name)) {
        let value = if v.expand {
            crate::startup::expand_env(&v.value)
        } else {
            v.value.clone()
        };
        let (n, value) = (crate::wide(&v.name), crate::wide(&value));
        // SAFETY: NUL-terminated strings that outlive the call, which is thread safe.
        let _ = unsafe { SetEnvironmentVariableW(PCWSTR(n.as_ptr()), PCWSTR(value.as_ptr())) };
    }
}

/// The parts of a PATH-like value.
pub fn split(value: &str) -> Vec<String> {
    value
        .split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_split() {
        assert_eq!(split(r"C:\a; C:\b ;;"), [r"C:\a", r"C:\b"]);
        assert!(split("").is_empty());
    }

    /// Reading changes nothing; the PC has a PATH.
    #[test]
    fn lists_variables() {
        let all = list(Scope::System).unwrap();
        assert!(all.iter().any(|v| v.name.eq_ignore_ascii_case("path")));
        list(Scope::User).unwrap();
    }

    #[test]
    fn names_are_checked() {
        let v = Variable {
            name: "A=B".into(),
            value: String::new(),
            expand: false,
        };
        assert!(set(Scope::User, &v).is_err());
    }
}
