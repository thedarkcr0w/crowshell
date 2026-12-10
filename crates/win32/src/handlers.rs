//! The programs that can open a kind of file or link, and which of them CrowShell uses. Only
//! Windows may change its own defaults, in a window of its own that needs Explorer; so the
//! user's choice for what is opened from CrowShell (Files, the desktop, the launcher) is kept
//! in `%LOCALAPPDATA%\CrowShell\open-with`, and [`crate::shell::open`] goes by it. Windows'
//! defaults are never written.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-shassocenumhandlers>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-iassochandler>
//!
//! Needs a COM apartment.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
use windows::Win32::UI::Shell::{
    ASSOC_FILTER_RECOMMENDED, BHID_DataObject, IAssocHandler, IEnumAssocHandlers, IShellItem,
    SHAssocEnumHandlers, SHAssocEnumHandlersForProtocolByApplication, SHCreateItemFromParsingName,
};
use windows::core::{PCWSTR, PWSTR};

/// CrowShell's picture viewer, and what it opens.
const PHOTOS: &str = "crowshell-photos.exe";
const PICTURES: [&str; 10] = [
    ".jpg", ".jpeg", ".png", ".gif", ".bmp", ".webp", ".tif", ".tiff", ".heic", ".avif",
];

/// CrowShell's player of music and films.
const PLAYER: &str = "crowshell-player.exe";
const SOUNDS: [&str; 16] = [
    ".mp3", ".m4a", ".aac", ".flac", ".wma", ".wav", ".ogg", ".opus", ".mp4", ".m4v", ".mkv",
    ".avi", ".wmv", ".mov", ".webm", ".mpg",
];

/// CrowShell's Files shows archives as folders; Windows' own program for them is Explorer.
const FILES: &str = "crowshell-files.exe";
/// CrowShell's page for a font's file (Windows' is `fontview.exe`).
const FONTS: &str = "crowshell-charmap.exe";
const FONT_FILES: [&str; 4] = [".ttf", ".otf", ".ttc", ".otc"];

/// A program that opens something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handler {
    /// What it is known by: its program's path, or a packaged app's id.
    pub id: String,
    pub name: String,
}

impl Handler {
    /// Its program, for its icon.
    pub fn program(&self) -> Option<&str> {
        Path::new(&self.id).is_file().then_some(&self.id)
    }
}

fn take(p: crate::Result<PWSTR>) -> Option<String> {
    let p = p.ok()?;
    // SAFETY: a string the shell allocated, read once and freed once.
    unsafe {
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty())
    }
}

/// Windows' handlers of an extension (".jpg") or a protocol ("http").
fn windows(assoc: &str) -> Vec<IAssocHandler> {
    let w = crate::wide(assoc);
    let w = PCWSTR(w.as_ptr());
    let mut out = Vec::new();
    // SAFETY: COM is initialized on this thread; a NUL-terminated name; interfaces are
    // released on drop.
    unsafe {
        let list: crate::Result<IEnumAssocHandlers> = if assoc.starts_with('.') {
            SHAssocEnumHandlers(w, ASSOC_FILTER_RECOMMENDED)
        } else {
            SHAssocEnumHandlersForProtocolByApplication(w)
        };
        let Ok(list) = list else { return out };
        loop {
            let mut one = [None];
            let mut n = 0;
            if list.Next(&mut one, Some(&mut n)).is_err() || n == 0 {
                break;
            }
            out.extend(one[0].take());
        }
    }
    out
}

fn id_of(h: &IAssocHandler) -> Option<String> {
    // SAFETY: a live interface.
    take(unsafe { h.GetName() })
}

/// CrowShell's own program for it, when it is next to this one.
fn ours(assoc: &str) -> Option<Handler> {
    let (exe, name) = match assoc {
        a if PICTURES.contains(&a) => (PHOTOS, "Photos (CrowShell)"),
        a if SOUNDS.contains(&a) => (PLAYER, "Player (CrowShell)"),
        a if crate::explorerless::ARCHIVES.contains(&a) => (FILES, "Files (CrowShell)"),
        a if FONT_FILES.contains(&a) => (FONTS, "Font viewer (CrowShell)"),
        _ => return None,
    };
    let exe = std::env::current_exe().ok()?.parent()?.join(exe);
    exe.is_file().then(|| Handler {
        id: exe.to_string_lossy().into_owned(),
        name: name.into(),
    })
}

/// The programs that open `assoc`, CrowShell's first.
pub fn list(assoc: &str) -> Vec<Handler> {
    let mut v: Vec<Handler> = ours(assoc).into_iter().collect();
    for h in windows(assoc) {
        // SAFETY: a live interface.
        let (Some(id), Some(name)) = (id_of(&h), take(unsafe { h.GetUIName() })) else {
            continue;
        };
        // Explorer is not to be started.
        let explorer = id.to_ascii_lowercase().ends_with(r"\explorer.exe");
        if !explorer && !v.iter().any(|o| o.id.eq_ignore_ascii_case(&id)) {
            v.push(Handler { id, name });
        }
    }
    v
}

/// Every kind of file this PC knows: ".jpg" and so on.
pub fn known() -> Vec<String> {
    use windows::Win32::System::Registry::HKEY_CLASSES_ROOT;
    let mut v = crate::installed::subkeys(HKEY_CLASSES_ROOT, "");
    v.retain(|k| k.len() > 1 && k.starts_with('.') && !k.contains(' '));
    v.iter_mut().for_each(|k| *k = k.to_lowercase());
    v.sort();
    v.dedup();
    v
}

/// Opens a file or link with the program that has this id.
pub fn open(target: &str, id: &str) -> crate::Result<()> {
    let assoc = assoc_of(target).ok_or_else(crate::Error::empty)?;
    if crate::explorerless::is_explorer(id) {
        // Chosen before that was known: what would start it opens in Files.
        return crate::shell::run(id, &format!("\"{target}\""));
    }
    let is_file = assoc.starts_with('.');
    let program = Path::new(id).is_file();
    // A link, or CrowShell's own program: just told what to open.
    if program && (!is_file || ours(&assoc).is_some_and(|o| o.id == id)) {
        return crate::shell::run(id, &format!("\"{}\"", target.replace('"', "%22")));
    }
    let h = windows(&assoc)
        .into_iter()
        .find(|h| id_of(h).is_some_and(|i| i.eq_ignore_ascii_case(id)));
    let h = match h {
        Some(h) => h,
        // Any program may be chosen, also one that doesn't say it can.
        None if program => return crate::shell::run(id, &format!("\"{target}\"")),
        None => return Err(crate::Error::empty()),
    };
    let w = crate::wide(target);
    // SAFETY: as in `windows`; a NUL-terminated path.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None)?;
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
        h.Invoke(&data)
    }
}

/// ".jpg" of a file, "http" of a web link.
fn assoc_of(target: &str) -> Option<String> {
    let lower = target.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some("http".into());
    }
    if lower.starts_with("mailto:") {
        return Some("mailto".into());
    }
    let local = target.get(1..3) == Some(":\\") || target.starts_with("\\\\");
    let ext = Path::new(&lower)
        .extension()?
        .to_string_lossy()
        .into_owned();
    local.then(|| format!(".{ext}"))
}

// --- The user's choice ------------------------------------------------------------------------

type Choices = BTreeMap<String, String>;

fn path() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join("open-with"))
}

fn parse(text: &str) -> Choices {
    let line = |l: &str| {
        let (k, v) = l.split_once('=')?;
        Some((k.trim().to_lowercase(), v.trim().to_string()))
    };
    text.lines().filter_map(line).collect()
}

fn choices() -> Choices {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse(&t))
        .unwrap_or_default()
}

/// The id of the program chosen for `assoc`; `None` leaves it to Windows.
pub fn chosen(assoc: &str) -> Option<String> {
    choices().remove(assoc)
}

/// Chooses the program for `assoc`, or leaves it to Windows.
pub fn choose(assoc: &str, id: Option<&str>) -> std::io::Result<()> {
    let mut all = choices();
    match id {
        Some(id) => all.insert(assoc.to_lowercase(), id.into()),
        None => all.remove(assoc),
    };
    let p = path().ok_or_else(|| std::io::Error::other("no folder for it"))?;
    let text: String = all.iter().map(|(k, v)| format!("{k} = {v}\n")).collect();
    std::fs::write(p, text)
}

/// Opens `target` with the program chosen for its kind: `false` when there is none, or it
/// didn't work, and Windows is to open it.
pub(crate) fn open_chosen(target: &str) -> bool {
    // Fonts open in CrowShell's page for them, if nothing else was chosen.
    let font = |a: &str| ours(a).filter(|_| FONT_FILES.contains(&a)).map(|h| h.id);
    let id = assoc_of(target).and_then(|a| chosen(&a).or_else(|| font(&a)));
    let Some(id) = id else {
        return false;
    };
    match open(target, &id) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("{id} didn't open {target}: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_of_things() {
        let of = |t| assoc_of(t);
        assert_eq!(of(r"C:\a\B.JPG").as_deref(), Some(".jpg"));
        assert_eq!(of("https://example.com/a.jpg").as_deref(), Some("http"));
        assert_eq!(of("notepad.exe"), None);
        assert_eq!(of("shell:AppsFolder\\x.y"), None);
        assert_eq!(of(r"C:\folder"), None);
    }

    #[test]
    fn choices_are_lines() {
        let c = parse(".JPG = C:\\a=b.exe\njunk\n");
        assert_eq!(c.get(".jpg").map(String::as_str), Some(r"C:\a=b.exe"));
        assert_eq!(c.len(), 1);
    }

    /// Reads only.
    #[test]
    fn lists_programs() {
        let _com = crate::com::init_sta().unwrap();
        assert!(!list(".txt").is_empty());
        println!("{:?}", list("http"));
    }
}
