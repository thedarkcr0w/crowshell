//! Folders that other programs open ("Show in folder", "Open folder") opening in CrowShell's
//! Files: this user's own "open" command for folders and drives, which comes before Windows'.
//! Written only when the user asks for it; what was there before is kept in
//! `%LOCALAPPDATA%\CrowShell\folders-before` and put back when it is turned off.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/context>
//! - <https://learn.microsoft.com/en-us/windows/win32/sysinfo/hkey-classes-root-key>
//!
//! What this does not cover: programs that name Explorer itself (`explorer.exe /select,...`)
//! or have the shell select a file in a folder (`SHOpenFolderAndSelectItems`) go on starting
//! it, and nothing that is documented changes that; nor does it cover what is no folder of
//! the file system (the Recycle Bin, libraries), which is of the class `Folder`. The dock
//! takes care of those when Explorer is off (`apps/shell`, `foreign.rs`).

use std::path::PathBuf;

use crate::registry::{self, Key, Kind, Root, Value};

const CLASSES: &str = r"Software\Classes";
/// Files and folders of the file system, and drives.
const KINDS: [&str; 2] = ["Directory", "Drive"];

fn saved() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join("folders-before"))
}

fn files() -> crate::Result<String> {
    crate::filesapp::companion("crowshell-files.exe")
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| {
            let e = windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
            e.to_hresult().into()
        })
}

/// The command for a kind of folder. A drive is told with a backslash at its end, which
/// would escape the quotation mark.
fn command(kind: &str, files: &str) -> String {
    match kind {
        "Drive" => format!("\"{files}\" \"%1\\\""),
        _ => format!("\"{files}\" \"%1\""),
    }
}

/// The values that are set: key below Classes, value name, text (`None`: it must not be
/// there).
fn wanted(files: &str) -> Vec<(String, &'static str, Option<String>)> {
    let mut v = Vec::new();
    for k in KINDS {
        let verb = format!(r"{k}\shell\open\command");
        v.push((format!(r"{k}\shell"), "", Some("open".to_string())));
        v.push((verb.clone(), "", Some(command(k, files))));
        // It would come before the command.
        v.push((verb, "DelegateExecute", None));
        // Some programs ask for this one.
        let verb = format!(r"{k}\shell\explore\command");
        v.push((verb.clone(), "", Some(command(k, files))));
        v.push((verb, "DelegateExecute", None));
    }
    v
}

fn read(base: &Key, sub: &str, name: &str) -> Option<Value> {
    let key = Key::new(base.root, &format!(r"{}\{sub}", base.path));
    registry::value(&key, name).ok().flatten()
}

/// Makes a key and those it is in: which ones were not there, outermost first.
fn make(base: &Key, sub: &str) -> crate::Result<Vec<String>> {
    let mut made = Vec::new();
    let mut key = base.clone();
    let mut path = String::new();
    for part in sub.split('\\') {
        key = key.child(part);
        path = match path.is_empty() {
            true => part.to_string(),
            false => format!(r"{path}\{part}"),
        };
        if registry::keys(&key).is_err() {
            registry::create_key(&key)?;
            made.push(path.clone());
        }
    }
    Ok(made)
}

fn put(base: &Key, sub: &str, name: &str, text: Option<&str>) -> crate::Result<()> {
    let key = Key::new(base.root, &format!(r"{}\{sub}", base.path));
    match text {
        Some(t) => {
            let v = Value::parse(name, Kind::Text, t).map_err(|_| crate::Error::empty())?;
            registry::set(&key, &v)
        }
        None if registry::value(&key, name).ok().flatten().is_some() => {
            registry::delete_value(&key, name)
        }
        None => Ok(()),
    }
}

/// Sets them in `base`; what there was before, as [`undo`] takes it.
fn set(base: &Key, wanted: &[(String, &str, Option<String>)]) -> crate::Result<String> {
    let mut before = String::new();
    for (sub, name, text) in wanted {
        for m in make(base, sub)? {
            before.push_str(&format!("made\t{m}\n"));
        }
        let was = match read(base, sub, name) {
            Some(v) => {
                let hex: String = v.data.iter().map(|b| format!("{b:02x}")).collect();
                let kind = if v.kind == Kind::Expand { 2 } else { 1 };
                format!("{kind}{hex}")
            }
            None => "none".into(),
        };
        before.push_str(&format!("value\t{sub}\t{name}\t{was}\n"));
        put(base, sub, name, text.as_deref())?;
    }
    Ok(before)
}

/// Puts back what [`set`] found.
fn undo(base: &Key, before: &str) -> crate::Result<()> {
    let mut first = Ok(());
    for line in before.lines().rev() {
        let parts: Vec<&str> = line.split('\t').collect();
        let r = match parts[..] {
            // Only keys that are empty again.
            ["made", sub] => {
                let key = Key::new(base.root, &format!(r"{}\{sub}", base.path));
                let empty = registry::keys(&key).is_ok_and(|k| k.is_empty())
                    && registry::values(&key).is_ok_and(|v| v.is_empty());
                match empty {
                    true => registry::delete_key(&key),
                    false => Ok(()),
                }
            }
            ["value", sub, name, "none"] => put(base, sub, name, None),
            ["value", sub, name, was] if was.is_ascii() && !was.is_empty() => {
                let (kind, hex) = was.split_at(1);
                let data = (0..hex.len())
                    .step_by(2)
                    .filter_map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
                    .collect();
                let key = Key::new(base.root, &format!(r"{}\{sub}", base.path));
                registry::set(
                    &key,
                    &Value {
                        name: name.to_string(),
                        kind: if kind == "2" {
                            Kind::Expand
                        } else {
                            Kind::Text
                        },
                        data,
                    },
                )
            }
            _ => Ok(()),
        };
        if first.is_ok() {
            first = r;
        }
    }
    first
}

fn base() -> Key {
    Key::new(Root::CurrentUser, CLASSES)
}

/// Folders that other programs open do in Files.
pub fn is_on() -> bool {
    let Ok(files) = files() else { return false };
    KINDS.iter().all(|k| {
        read(&base(), &format!(r"{k}\shell\open\command"), "")
            .is_some_and(|v| v.text().eq_ignore_ascii_case(&command(k, &files)))
            && read(&base(), &format!(r"{k}\shell"), "").is_some_and(|v| v.text() == "open")
    })
}

/// What turning it off goes by.
pub fn turn_on() -> crate::Result<()> {
    let file = saved().ok_or_else(crate::Error::empty)?;
    let before = set(&base(), &wanted(&files()?))?;
    // What was there before CrowShell's own, when it was never turned off.
    if !file.exists() {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if std::fs::write(&file, &before).is_err() {
            // What can't be taken back is not done.
            undo(&base(), &before)?;
            return Err(crate::Error::empty());
        }
    }
    tell();
    Ok(())
}

pub fn turn_off() -> crate::Result<()> {
    let file = saved().ok_or_else(crate::Error::empty)?;
    let before = match std::fs::read_to_string(&file) {
        Ok(b) => b,
        // Ours alone: it just goes.
        Err(_) => KINDS
            .iter()
            .flat_map(|k| {
                [
                    format!("made\t{k}\n"),
                    format!("made\t{k}\\shell\n"),
                    format!("value\t{k}\\shell\t\tnone\n"),
                    format!("made\t{k}\\shell\\open\n"),
                    format!("made\t{k}\\shell\\open\\command\n"),
                    format!("value\t{k}\\shell\\open\\command\t\tnone\n"),
                    format!("made\t{k}\\shell\\explore\n"),
                    format!("made\t{k}\\shell\\explore\\command\n"),
                    format!("value\t{k}\\shell\\explore\\command\t\tnone\n"),
                ]
            })
            .collect(),
    };
    undo(&base(), &before)?;
    let _ = std::fs::remove_file(file);
    tell();
    Ok(())
}

/// Programs that run hear of it.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shchangenotify>
fn tell() {
    use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
    // SAFETY: the event takes no items.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_keeps_its_backslash() {
        assert_eq!(command("Directory", r"C:\f.exe"), r#""C:\f.exe" "%1""#);
        assert_eq!(command("Drive", r"C:\f.exe"), r#""C:\f.exe" "%1\""#);
        let v = wanted("f");
        assert_eq!(v.len(), 10);
        assert!(v.iter().all(|w| !w.0.contains(['\t', '\n'])));
    }
}
