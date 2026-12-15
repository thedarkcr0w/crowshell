//! The programs that can open a kind of file or link, and which of them CrowShell uses. Only
//! Windows may change its own defaults, in a window of its own that needs Explorer; so the
//! user's choice for what is opened from CrowShell (Files, the desktop, the launcher) is kept
//! in `%LOCALAPPDATA%\CrowShell\open-with`, and [`crate::shell::open`] goes by it. Windows'
//! defaults are never written.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-shassocenumhandlers>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-iassochandler>
//!
//! Packaged apps that only Explorer can open (a UWP app such as the Store) are left out while
//! it doesn't run ([`crate::storeapps::needs_explorer`]): choosing one would do nothing.
//!
//! Needs a COM apartment.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
use windows::Win32::UI::Shell::{
    ASSOC_FILTER_RECOMMENDED, BHID_DataObject, IAssocHandler, IEnumAssocHandlers,
    IObjectWithAppUserModelID, IShellItem, SHAssocEnumHandlers,
    SHAssocEnumHandlersForProtocolByApplication, SHCreateItemFromParsingName,
};
use windows::core::{Interface, PCWSTR, PWSTR};

/// CrowShell's picture viewer, and what it opens.
const PHOTOS: &str = "crowshell-photos.exe";
const PICTURES: [&str; 26] = [
    ".jpg", ".jpeg", ".png", ".gif", ".bmp", ".webp", ".tif", ".tiff", ".heic", ".avif", ".jpe",
    ".jfif", ".dib", ".ico", ".heif", ".jxr", ".wdp", ".dds", ".jxl", ".cr2", ".cr3", ".nef",
    ".arw", ".dng", ".orf", ".rw2",
];
/// CrowShell's Paint, and what it opens and writes.
const PAINT: &str = "crowshell-paint.exe";
const PAINTED: [&str; 9] = [
    ".png", ".jpg", ".jpeg", ".jpe", ".jfif", ".bmp", ".dib", ".gif", ".tif",
];

/// CrowShell's player of music and films.
const PLAYER: &str = "crowshell-player.exe";
const SOUNDS: [&str; 25] = [
    ".mp3", ".m4a", ".aac", ".flac", ".wma", ".wav", ".ogg", ".opus", ".mp4", ".m4v", ".mkv",
    ".avi", ".wmv", ".mov", ".webm", ".mpg", ".oga", ".mka", ".mpeg", ".m2ts", ".3gp", ".asf",
    ".m3u", ".m3u8", ".wpl",
];

/// CrowShell's films, through FFmpeg.
const VIDEO: &str = "crowshell-video.exe";
const FILMS: [&str; 26] = [
    ".mkv", ".mp4", ".m4v", ".avi", ".mov", ".webm", ".wmv", ".flv", ".ts", ".m2ts", ".mts",
    ".mpg", ".mpeg", ".vob", ".ogv", ".3gp", ".3g2", ".asf", ".divx", ".f4v", ".m2v", ".mxf",
    ".rm", ".rmvb", ".mk3d", ".evo",
];

/// CrowShell's Notepad and Write.
const NOTEPAD: &str = "crowshell-notepad.exe";
const TEXTS: [&str; 14] = [
    ".txt", ".log", ".ini", ".cfg", ".conf", ".inf", ".md", ".csv", ".json", ".xml", ".yml",
    ".yaml", ".nfo", ".srt",
];
const WRITE: &str = "crowshell-write.exe";
const WRITTEN: [&str; 2] = [".rtf", ".txt"];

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
    /// The packaged app it is ("Name_id!App", its `AppUserModelID`), where it is one.
    pub app: Option<String>,
}

impl Handler {
    /// Its program, for its icon.
    pub fn program(&self) -> Option<&str> {
        Path::new(&self.id).is_file().then_some(&self.id)
    }

    /// What its icon is looked up by ([`crate::files::icon`]): its program, else the packaged
    /// app in the shell's Applications folder.
    pub fn icon_path(&self) -> String {
        match (self.program(), &self.app) {
            (None, Some(app)) => format!("shell:AppsFolder\\{app}"),
            _ => self.id.clone(),
        }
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

/// The packaged app ("Name_id!App") a handler is, where it is one: its name is the app's name.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-iobjectwithappusermodelid>
fn app_of(h: &IAssocHandler) -> Option<String> {
    let o: IObjectWithAppUserModelID = h.cast().ok()?;
    // SAFETY: a live interface; the string is the caller's to free (`take`).
    take(unsafe { o.GetAppID() }).filter(|id| id.contains('!'))
}

/// Whether a handler is a packaged app that can't open anything while Explorer doesn't run.
fn cannot_open(h: &IAssocHandler, explorer: bool) -> bool {
    !explorer && app_of(h).is_some_and(|a| crate::storeapps::needs_explorer(&a))
}

/// CrowShell's own programs for it, the one to look at it first.
fn own(assoc: &str) -> impl Iterator<Item = (&'static str, &'static str)> + use<> {
    let all: [(&[&str], _, _); 8] = [
        (&PICTURES, PHOTOS, "Photos (CrowShell)"),
        (&PAINTED, PAINT, "Paint (CrowShell)"),
        (&FILMS, VIDEO, "Video (CrowShell)"),
        (&SOUNDS, PLAYER, "Player (CrowShell)"),
        (&TEXTS, NOTEPAD, "Notepad (CrowShell)"),
        (&WRITTEN, WRITE, "Write (CrowShell)"),
        (crate::explorerless::ARCHIVES, FILES, "Files (CrowShell)"),
        (&FONT_FILES, FONTS, "Font viewer (CrowShell)"),
    ];
    let fits = all.map(|(kinds, exe, name)| (kinds.contains(&assoc), exe, name));
    fits.into_iter().filter(|f| f.0).map(|f| (f.1, f.2))
}

/// The same, those that are next to this program.
fn ours(assoc: &str) -> Vec<Handler> {
    let here = std::env::current_exe().unwrap_or_default();
    own(assoc)
        .map(|(exe, name)| (here.with_file_name(exe), name))
        .filter(|(exe, _)| exe.is_file())
        .map(|(exe, name)| Handler {
            id: exe.to_string_lossy().into_owned(),
            name: name.into(),
            app: None,
        })
        .collect()
}

/// The programs that open `assoc`, CrowShell's first.
pub fn list(assoc: &str) -> Vec<Handler> {
    let mut v: Vec<Handler> = ours(assoc);
    let explorer = crate::taskbar::primary().is_some();
    for h in windows(assoc) {
        if cannot_open(&h, explorer) {
            continue;
        }
        // SAFETY: a live interface.
        let (Some(id), Some(name)) = (id_of(&h), take(unsafe { h.GetUIName() })) else {
            continue;
        };
        // Explorer is not to be started.
        let explorer = id.to_ascii_lowercase().ends_with(r"\explorer.exe");
        if !explorer && !v.iter().any(|o| o.id.eq_ignore_ascii_case(&id)) {
            let app = app_of(&h);
            v.push(Handler { id, name, app });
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
    if program && (!is_file || ours(&assoc).iter().any(|o| o.id == id)) {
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
    if cannot_open(&h, crate::taskbar::primary().is_some()) {
        return Err(crate::storeapps::needs_explorer_error());
    }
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

/// A file that Windows opens with a packaged app that only Explorer can open, while it doesn't
/// run: CrowShell's own program for its kind instead, else the error that says why it can't
/// open. `None` for all else.
pub(crate) fn instead_of_store_app(target: &str) -> Option<crate::Result<String>> {
    let assoc = assoc_of(target).filter(|a| a.starts_with('.'))?;
    let app = crate::defaults::store_app_of_files(&assoc)?;
    if !crate::storeapps::cannot_open_now(&app) {
        return None;
    }
    let ours = ours(&assoc).into_iter().next().map(|h| h.id);
    Some(ours.ok_or_else(crate::storeapps::needs_explorer_error))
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
    let font = |a: &str| {
        let h = ours(a).into_iter().find(|_| FONT_FILES.contains(&a))?;
        Some(h.id)
    };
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
    fn a_store_apps_icon_is_its_apps() {
        let exe = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let h = |id: &str, app: Option<&str>| Handler {
            id: id.into(),
            name: "x".into(),
            app: app.map(String::from),
        };
        // What `GetName` gives a packaged app is no name the Applications folder knows.
        let app = "Microsoft.DesktopAppInstaller_8wekyb3d8bbwe!App";
        assert_eq!(
            h("App Installer", Some(app)).icon_path(),
            format!("shell:AppsFolder\\{app}")
        );
        assert_eq!(h(&exe, None).icon_path(), exe);
        assert_eq!(h(&exe, Some(app)).icon_path(), exe);
        assert_eq!(h("gone", None).icon_path(), "gone");
    }

    #[test]
    fn our_own_programs() {
        let of = |a: &str| own(a).map(|(exe, _)| exe).collect::<Vec<_>>();
        assert_eq!(of(".png"), [PHOTOS, PAINT]);
        assert_eq!(of(".txt"), [NOTEPAD, WRITE]);
        assert_eq!(of(".wpl"), [PLAYER]);
        assert_eq!(of(".mkv"), [VIDEO, PLAYER]);
        assert_eq!(of(".flv"), [VIDEO]);
        assert!(of(".docx").is_empty());
    }

    #[test]
    fn choices_are_lines() {
        let c = parse(".JPG = C:\\a=b.exe\njunk\n");
        assert_eq!(c.get(".jpg").map(String::as_str), Some(r"C:\a=b.exe"));
        assert_eq!(c.len(), 1);
    }

    /// Which packaged apps open what on this PC, and whether they can without Explorer
    /// (reads only):
    /// `cargo test -p crow-win32 handlers::tests::tells_store_apps_apart -- --ignored --exact --nocapture`
    #[test]
    #[ignore]
    fn tells_store_apps_apart() {
        let _com = crate::com::init_sta().unwrap();
        let kinds = [".msix", ".appx", ".jpg", ".png", ".mp4", ".mp3", ".pdf"];
        let links = ["ms-windows-store", "windowsdefender", "ms-settings", "http"];
        for k in kinds.iter().chain(&links) {
            for h in windows(k) {
                let Some(app) = app_of(&h) else { continue };
                let needs = crate::storeapps::needs_explorer(&app);
                println!("{k}: {app} needs Explorer: {needs}");
            }
            if k.starts_with('.') {
                println!("  default {:?}", crate::defaults::store_app_of_files(k));
            }
        }
        // What is known of them all is right: the Store is no desktop program, App Installer is.
        assert!(crate::storeapps::needs_explorer(
            "Microsoft.WindowsStore_8wekyb3d8bbwe!App"
        ));
        assert!(!crate::storeapps::needs_explorer(
            "Microsoft.DesktopAppInstaller_8wekyb3d8bbwe!App"
        ));
        // (Only the kind of file counts: nothing is made.)
        for k in kinds {
            let f = std::env::temp_dir().join(format!("a{k}"));
            println!(
                "{k} verbs only Explorer can do: {:?}",
                crate::storeapps::verbs_needing_explorer(&f)
            );
        }
    }

    /// Reads only.
    #[test]
    fn lists_programs() {
        let _com = crate::com::init_sta().unwrap();
        assert!(!list(".txt").is_empty());
        println!("{:?}", list("http"));
    }
}
