//! Programs to open a file with, beyond those that say they can ([`crate::handlers`]): every
//! installed one, and those used for that kind of file before (kept in
//! `%LOCALAPPDATA%\CrowShell\open-with-recent`).
//!
//! <https://learn.microsoft.com/en-us/windows/win32/properties/props-system-link-targetparsingpath>

use std::path::{Path, PathBuf};

use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN_NORMALDISPLAY,
};
use windows::core::Interface;

use crate::handlers::Handler;

/// The installed programs, one after another (slow: worker threads, with COM). Apps from the
/// Store are left out: only those that say they can open something can be given a file.
pub fn installed(mut each: impl FnMut(Handler)) -> crate::Result<()> {
    let mut seen: Vec<String> = Vec::new();
    // SAFETY: COM is initialized on this thread; interfaces are released on drop; the string
    // is ours, read once and freed once.
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut one = [None];
            let mut n = 0;
            if items.Next(&mut one, Some(&mut n)).is_err() || n == 0 {
                return Ok(());
            }
            let Some(item) = one[0].take() else {
                return Ok(());
            };
            let target = item
                .cast::<IShellItem2>()
                .and_then(|i| i.GetString(&PKEY_Link_TargetParsingPath));
            let Ok(target) = target else { continue };
            let path = target.to_string().unwrap_or_default();
            CoTaskMemFree(Some(target.0 as *const _));
            let lower = path.to_lowercase();
            let file = lower.rsplit('\\').next().unwrap_or_default();
            let program = file.ends_with(".exe") && !file.starts_with("unins");
            if !program || seen.contains(&lower) || !Path::new(&path).is_file() {
                continue;
            }
            seen.push(lower);
            if let Some(name) = crate::shell::display_name(&item, SIGDN_NORMALDISPLAY) {
                each(Handler {
                    id: path,
                    name,
                    app: None,
                });
            }
        }
    }
}

/// What a program is called.
pub fn name_of(program: &str) -> String {
    let named = crate::process::file_description(program).filter(|n| !n.trim().is_empty());
    named.unwrap_or_else(|| {
        let stem = Path::new(program).file_stem();
        stem.map_or_else(|| program.into(), |s| s.to_string_lossy().into_owned())
    })
}

/// How many programs are remembered for a kind of file.
const RECENT: usize = 4;

fn list() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join("open-with-recent"))
}

/// Adds a program to what the list says, newest first. (Pure; unit tested.)
fn with(text: &str, assoc: &str, id: &str) -> String {
    let mut out = format!("{assoc}\t{id}\n");
    let mut kept = 1;
    for l in text.lines() {
        match l.split_once('\t') {
            Some((a, i)) if a == assoc => {
                if i.eq_ignore_ascii_case(id) || kept >= RECENT {
                    continue;
                }
                kept += 1;
            }
            None => continue,
            _ => {}
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// The programs (ids) files of a kind (".txt") were opened with lately, newest first.
pub fn recent(assoc: &str) -> Vec<String> {
    let text = list().and_then(|p| std::fs::read_to_string(p).ok());
    let text = text.unwrap_or_default();
    let of = text.lines().filter_map(|l| l.split_once('\t'));
    of.filter(|(a, _)| *a == assoc)
        .map(|(_, id)| id.to_string())
        .collect()
}

/// Remembers that a file of a kind was opened with a program.
pub fn used(assoc: &str, id: &str) {
    if let Some(p) = list() {
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        let _ = std::fs::write(p, with(&text, assoc, id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_programs_newest_first() {
        let mut t = String::new();
        for id in ["a", "b", "c", "d", "e", "B"] {
            t = with(&t, ".txt", id);
            t = with(&t, ".jpg", "x");
        }
        let of = |a| -> Vec<&str> {
            let all = t.lines().filter_map(|l| l.split_once('\t'));
            all.filter(|(k, _)| *k == a).map(|(_, i)| i).collect()
        };
        assert_eq!(of(".txt"), ["B", "e", "d", "c"]);
        assert_eq!(of(".jpg"), ["x"]);
    }

    #[test]
    fn programs_are_installed() {
        let _com = crate::com::init_sta().unwrap();
        let mut n = 0;
        installed(|h| {
            assert!(h.program().is_some());
            n += 1;
        })
        .unwrap();
        assert!(n > 0);
        assert!(!name_of(r"C:\Windows\System32\notepad.exe").is_empty());
    }
}
