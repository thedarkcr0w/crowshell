//! The shell's own context menu for files and folders: every command Explorer's right-click
//! menu has, including the ones apps add (7-Zip, "Open with Code", Git, antivirus scans).
//!
//! [`items`] asks the items' context menu handler (`IContextMenu`, as Explorer gets it) to fill
//! a menu that is never shown, and reads its commands (submenus flattened as
//! "Parent: Item"). [`invoke`] builds the same menu again and runs the chosen command by its
//! id. Nothing here shows a menu or runs a modal loop of ours, but handlers run their own
//! code (some open dialogs), so call both on a worker thread with a COM apartment, never in a
//! window handler. The two calls must get the same paths for the ids to match.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-icontextmenu-querycontextmenu>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-icontextmenu-invokecommand>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-icontextmenu2-handlemenumsg>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getmenuiteminfow>

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, CMF_NORMAL, CMINVOKECOMMANDINFO, IContextMenu, IContextMenu2,
    SHCreateShellItemArrayFromIDLists, SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, GetMenuItemCount, GetMenuItemInfoW, HMENU, MENUITEMINFOW,
    MFS_DISABLED, MFT_OWNERDRAW, MFT_SEPARATOR, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING,
    MIIM_SUBMENU, SW_SHOWNORMAL, WM_INITMENUPOPUP,
};
use windows::core::{Interface, PCSTR, PCWSTR, PWSTR};

/// One entry of the desktop's own menu ([`background`]).
#[derive(Clone, Debug, Default)]
pub struct Node {
    /// Pass to [`invoke_background`]; 0 for submenus and separators.
    pub id: u32,
    pub label: String,
    /// The command's name for programs ("paste", "undo"), where it has one.
    pub verb: String,
    pub image: Option<crate::shell::Bgra>,
    pub separator: bool,
    pub disabled: bool,
    pub checked: bool,
    pub sub: Vec<Node>,
    /// A command line to run instead of an id (submenus from the registry).
    pub command: Option<String>,
}

/// The first command id handed to the handler; ids run up from here.
const FIRST: u32 = 1;
const LAST: u32 = 0x7FFF;
/// At most this many commands are read (a menu taller than the screen helps nobody).
const MAX_ITEMS: usize = 40;

/// One command of the shell menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Pass to [`invoke`].
    pub id: u32,
    pub label: String,
}

/// A menu label without its access-key ampersands and keyboard hint ("&Open\tEnter" is
/// "Open"; "&&" stays one "&"). Pure; unit tested.
pub fn clean_label(raw: &str) -> String {
    let text = raw.split('\t').next().unwrap_or("");
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

/// The items' context menu handler and a menu it filled. Freed on drop.
struct Built {
    menu: IContextMenu,
    hmenu: HMENU,
    pidls: Vec<*mut ITEMIDLIST>,
}

impl Drop for Built {
    fn drop(&mut self) {
        // SAFETY: the menu was created by CreatePopupMenu and each ID list came from
        // SHParseDisplayName; each is freed once.
        unsafe {
            let _ = DestroyMenu(self.hmenu);
            for p in &self.pidls {
                CoTaskMemFree(Some(*p as *const core::ffi::c_void));
            }
        }
    }
}

fn build(paths: &[std::path::PathBuf]) -> crate::Result<Built> {
    let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
    for p in paths {
        let w = crate::wide(&p.to_string_lossy());
        let mut pidl: *mut ITEMIDLIST = core::ptr::null_mut();
        // SAFETY: NUL-terminated path; the ID list is ours (freed by `Built`).
        if unsafe { SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None) }.is_ok()
            && !pidl.is_null()
        {
            pidls.push(pidl);
        }
    }
    // SAFETY: COM is initialized on this thread; the ID lists are valid while `Built` lives;
    // interfaces are released on drop; the popup menu is never shown.
    unsafe {
        let hmenu = CreatePopupMenu()?;
        let built = Built {
            menu: {
                if pidls.is_empty() {
                    let _ = DestroyMenu(hmenu);
                    return Err(crate::Error::empty());
                }
                let list: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
                let items = match SHCreateShellItemArrayFromIDLists(&list) {
                    Ok(i) => i,
                    Err(e) => {
                        let _ = DestroyMenu(hmenu);
                        for p in &pidls {
                            CoTaskMemFree(Some(*p as *const core::ffi::c_void));
                        }
                        return Err(e);
                    }
                };
                match items.BindToHandler(None, &BHID_SFUIObject) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = DestroyMenu(hmenu);
                        for p in &pidls {
                            CoTaskMemFree(Some(*p as *const core::ffi::c_void));
                        }
                        return Err(e);
                    }
                }
            },
            hmenu,
            pidls,
        };
        built
            .menu
            .QueryContextMenu(built.hmenu, 0, FIRST, LAST, CMF_NORMAL)
            .ok()?;
        Ok(built)
    }
}

/// Commands for folders (and archives) that are Explorer's to run.
const EXPLORERS: [&str; 8] = [
    "open",
    "explore",
    "opennewwindow",
    "opennewprocess",
    "opennewtab",
    "pintohome",
    "pintohomefile",
    "find",
];

/// What a command is called for programs ("open"); empty when it has no such name.
fn verb_of(menu: &IContextMenu, id: u32) -> String {
    use windows::Win32::UI::Shell::GCS_VERBW;
    let mut verb = [0u16; 128];
    // SAFETY: the buffer holds the length passed; the handler writes a wide string for
    // GCS_VERBW (documented).
    let got = unsafe {
        menu.GetCommandString(
            (id - FIRST) as usize,
            GCS_VERBW,
            None,
            windows::core::PSTR(verb.as_mut_ptr().cast()),
            verb.len() as u32,
        )
    };
    if got.is_err() {
        return String::new();
    }
    let end = verb.iter().position(|&c| c == 0).unwrap_or(0);
    String::from_utf16_lossy(&verb[..end])
}

/// Reads one menu level into `out`, submenus as "Parent: Item". Only one level of
/// submenus is flattened: deeper ones (7-Zip's checksum list) would bury the useful commands.
fn read_menu(
    menu: &IContextMenu,
    folders: bool,
    menu2: Option<&IContextMenu2>,
    hmenu: HMENU,
    prefix: &str,
    out: &mut Vec<Item>,
    depth: u32,
) {
    // SAFETY: `hmenu` is a live menu filled by the handler; each item's text is read into a
    // buffer whose length is passed with it.
    let n = unsafe { GetMenuItemCount(Some(hmenu)) };
    for i in 0..n.max(0) as u32 {
        if out.len() >= MAX_ITEMS {
            return;
        }
        let mut buf = [0u16; 260];
        let mut mii = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_STRING | MIIM_SUBMENU,
            dwTypeData: PWSTR(buf.as_mut_ptr()),
            cch: buf.len() as u32,
            ..Default::default()
        };
        // SAFETY: as above.
        if unsafe { GetMenuItemInfoW(hmenu, i, true, &mut mii) }.is_err() {
            continue;
        }
        if mii.fType.0 & (MFT_SEPARATOR.0 | MFT_OWNERDRAW.0) != 0
            || mii.fState.0 & MFS_DISABLED.0 != 0
        {
            continue;
        }
        let n = (mii.cch as usize).min(buf.len());
        let label = clean_label(&String::from_utf16_lossy(&buf[..n]));
        if label.is_empty() {
            continue;
        }
        let full = if prefix.is_empty() {
            label
        } else {
            format!("{prefix}: {label}")
        };
        if !mii.hSubMenu.is_invalid() {
            if depth >= 1 {
                continue;
            }
            // Some handlers fill a submenu only when it is about to open.
            if let Some(m2) = menu2 {
                // SAFETY: the documented message for a submenu about to open; the menu stays
                // valid for the call.
                let _ = unsafe {
                    m2.HandleMenuMsg(
                        WM_INITMENUPOPUP,
                        WPARAM(mii.hSubMenu.0 as usize),
                        LPARAM(i as isize),
                    )
                };
            }
            read_menu(menu, folders, menu2, mii.hSubMenu, &full, out, depth + 1);
        } else if (FIRST..=LAST).contains(&mii.wID) {
            // Those would start Explorer.
            if folders && EXPLORERS.contains(&verb_of(menu, mii.wID).as_str()) {
                continue;
            }
            out.push(Item {
                id: mii.wID,
                label: full,
            });
        }
    }
}

/// The shell menu's commands for `paths` (files or folders in one folder).
pub fn items(paths: &[std::path::PathBuf]) -> crate::Result<Vec<Item>> {
    let built = build(paths)?;
    let menu2: Option<IContextMenu2> = built.menu.cast().ok();
    let mut out = Vec::new();
    let folders = paths
        .iter()
        .any(|p| p.is_dir() || crate::shell::opens_in_files(&p.to_string_lossy()));
    read_menu(
        &built.menu,
        folders,
        menu2.as_ref(),
        built.hmenu,
        "",
        &mut out,
        0,
    );
    Ok(out)
}

/// The menu Explorer gets for a right-click on the desktop itself, with what apps add to it
/// (NVIDIA Control Panel), submenus and pictures included.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishellfolder-createviewobject>
pub fn background() -> crate::Result<Vec<Node>> {
    let built = build_background()?;
    let menu2: Option<IContextMenu2> = built.menu.cast().ok();
    let shown = Shown::background();
    Ok(read_nodes(
        &built.menu,
        menu2.as_ref(),
        built.hmenu,
        0,
        &shown,
    ))
}

/// What the shell's menu for files or folders (in one folder) has, as Explorer shows it:
/// submenus and pictures included, Explorer's own commands for folders left out. Like
/// [`items`], on a worker thread with a COM apartment.
pub fn tree(paths: &[std::path::PathBuf]) -> crate::Result<Vec<Node>> {
    let built = build(paths)?;
    let menu2: Option<IContextMenu2> = built.menu.cast().ok();
    let shown = Shown::of(paths);
    Ok(read_nodes(
        &built.menu,
        menu2.as_ref(),
        built.hmenu,
        0,
        &shown,
    ))
}

/// Runs command `id` of [`tree`] for the same paths. Handlers may show their own windows,
/// owned by `owner`.
pub fn invoke_tree(
    owner: Option<crate::Hwnd>,
    paths: &[std::path::PathBuf],
    id: u32,
) -> crate::Result<()> {
    let built = build(paths)?;
    let menu2: Option<IContextMenu2> = built.menu.cast().ok();
    // Submenus are filled when read, so the ids exist again.
    read_nodes(
        &built.menu,
        menu2.as_ref(),
        built.hmenu,
        0,
        &Shown::of(paths),
    );
    run(&built, owner, id)
}

/// What a menu is for: where submenus kept in the registry are, and whether Explorer's
/// commands for folders are left out.
struct Shown {
    bases: Vec<String>,
    folders: bool,
}

impl Shown {
    fn background() -> Self {
        let bases = [r"DesktopBackground\shell", r"Directory\Background\shell"];
        Self {
            bases: bases.map(String::from).to_vec(),
            folders: false,
        }
    }

    fn of(paths: &[std::path::PathBuf]) -> Self {
        let folders = paths
            .iter()
            .any(|p| p.is_dir() || crate::shell::opens_in_files(&p.to_string_lossy()));
        let mut bases: Vec<String> = match folders {
            true => vec![r"Directory\shell".into(), r"Folder\shell".into()],
            false => vec![r"*\shell".into()],
        };
        bases.push(r"AllFilesystemObjects\shell".into());
        let ext = paths.first().and_then(|p| p.extension());
        if let Some(e) = ext.filter(|_| !folders) {
            let e = e.to_string_lossy();
            bases.push(format!(r"SystemFileAssociations\.{e}\shell"));
        }
        Self { bases, folders }
    }
}

/// Runs command `id` of [`background`].
pub fn invoke_background(owner: Option<crate::Hwnd>, id: u32) -> crate::Result<()> {
    let built = build_background()?;
    let menu2: Option<IContextMenu2> = built.menu.cast().ok();
    // Submenus are filled when read, so the ids exist again.
    read_nodes(
        &built.menu,
        menu2.as_ref(),
        built.hmenu,
        0,
        &Shown::background(),
    );
    run(&built, owner, id)
}

fn build_background() -> crate::Result<Built> {
    use windows::Win32::UI::Shell::{CMF_SYNCCASCADEMENU, IShellFolder, SHGetDesktopFolder};
    // SAFETY: COM is initialized on this thread; interfaces are released on drop; the menu
    // is freed by `Built` and never shown.
    unsafe {
        let folder: IShellFolder = SHGetDesktopFolder()?;
        let menu: IContextMenu = folder.CreateViewObject(Default::default())?;
        let built = Built {
            menu,
            hmenu: CreatePopupMenu()?,
            pidls: Vec::new(),
        };
        built
            .menu
            .QueryContextMenu(
                built.hmenu,
                0,
                FIRST,
                LAST,
                CMF_NORMAL | CMF_SYNCCASCADEMENU,
            )
            .ok()?;
        Ok(built)
    }
}

/// Reads a menu and (two levels of) its submenus.
fn read_nodes(
    menu: &IContextMenu,
    menu2: Option<&IContextMenu2>,
    hmenu: HMENU,
    depth: u32,
    shown: &Shown,
) -> Vec<Node> {
    use windows::Win32::UI::WindowsAndMessaging::{MFS_CHECKED, MIIM_BITMAP};
    let mut out: Vec<Node> = Vec::new();
    // SAFETY: `hmenu` is a live menu filled by the handler.
    let n = unsafe { GetMenuItemCount(Some(hmenu)) };
    for i in 0..n.max(0) as u32 {
        let mut buf = [0u16; 260];
        let mut mii = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_STRING | MIIM_SUBMENU | MIIM_BITMAP,
            dwTypeData: PWSTR(buf.as_mut_ptr()),
            cch: buf.len() as u32,
            ..Default::default()
        };
        // SAFETY: the text buffer's length is passed with it.
        if unsafe { GetMenuItemInfoW(hmenu, i, true, &mut mii) }.is_err() {
            continue;
        }
        if mii.fType.0 & MFT_SEPARATOR.0 != 0 {
            if out.last().is_some_and(|n| !n.separator) {
                out.push(Node {
                    separator: true,
                    ..Default::default()
                });
            }
            continue;
        }
        let len = (mii.cch as usize).min(buf.len());
        let label = clean_label(&String::from_utf16_lossy(&buf[..len]));
        if label.is_empty() || mii.fType.0 & MFT_OWNERDRAW.0 != 0 {
            continue;
        }
        let mut node = Node {
            label,
            image: crate::shell::copy_bitmap(mii.hbmpItem),
            disabled: mii.fState.0 & MFS_DISABLED.0 != 0,
            checked: mii.fState.0 & MFS_CHECKED.0 != 0,
            ..Default::default()
        };
        if !mii.hSubMenu.is_invalid() {
            if depth >= 2 {
                continue;
            }
            if let Some(m2) = menu2 {
                // SAFETY: the documented message for a submenu about to open.
                let _ = unsafe {
                    m2.HandleMenuMsg(
                        WM_INITMENUPOPUP,
                        WPARAM(mii.hSubMenu.0 as usize),
                        LPARAM(i as isize),
                    )
                };
            }
            node.sub = read_nodes(menu, menu2, mii.hSubMenu, depth + 1, shown);
            if node.sub.is_empty() {
                // Submenus made of registry keys are filled only for a menu on screen.
                node.sub = cascade(&node.label, &shown.bases);
            }
            if node.sub.is_empty() {
                continue;
            }
        } else if (FIRST..=LAST).contains(&mii.wID) {
            node.id = mii.wID;
            node.verb = verb_of(menu, mii.wID);
            // Those would start Explorer.
            if shown.folders && EXPLORERS.contains(&node.verb.as_str()) {
                continue;
            }
        } else {
            continue;
        }
        out.push(node);
    }
    while out.last().is_some_and(|n| n.separator) {
        out.pop();
    }
    out
}

/// The submenu of a verb that keeps it in the registry (`SubCommands` empty, entries
/// under `Shell`), found by its label.
/// <https://learn.microsoft.com/en-us/windows/win32/shell/how-to-create-cascading-menus-with-the-subcommands-registry-entry>
fn cascade(label: &str, bases: &[String]) -> Vec<Node> {
    use windows::Win32::System::Registry::HKEY_CLASSES_ROOT;
    for base in bases {
        for k in crate::installed::subkeys(HKEY_CLASSES_ROOT, base) {
            let path = format!(r"{base}\{k}");
            if Verb::read(&path, &k).label == label {
                return registry_entries(&path, 0);
            }
        }
    }
    Vec::new()
}

/// A verb's registry key.
struct Verb {
    label: String,
    icon: Option<String>,
    flags: u32,
}

impl Verb {
    fn read(path: &str, name: &str) -> Self {
        use windows::Win32::System::Registry::HKEY_CLASSES_ROOT;
        let (mut verb, mut default, mut icon, mut flags) = (None, None, None, 0);
        crate::startup::values(HKEY_CLASSES_ROOT, path, |n, _, data| {
            match n.to_lowercase().as_str() {
                "muiverb" => verb = Some(registry_text(data)),
                "" => default = Some(registry_text(data)),
                "icon" => icon = Some(registry_text(data)),
                "commandflags" if data.len() >= 4 => {
                    flags = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
                }
                _ => {}
            }
        });
        let text = verb
            .or(default)
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| name.to_string());
        Self {
            label: clean_label(&resolve(&text)),
            icon,
            flags,
        }
    }
}

fn registry_text(data: &[u8]) -> String {
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|c| *c != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// "@file.dll,-123" is a text in that file.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-shloadindirectstring>
fn resolve(text: &str) -> String {
    if !text.starts_with('@') {
        return text.to_string();
    }
    let w = crate::wide(text);
    let mut buf = [0u16; 256];
    // SAFETY: NUL-terminated source; the buffer's length is passed with it.
    let r = unsafe {
        windows::Win32::UI::Shell::SHLoadIndirectString(PCWSTR(w.as_ptr()), &mut buf, None)
    };
    let end = buf.iter().position(|&c| c == 0).unwrap_or(0);
    match r {
        Ok(()) => String::from_utf16_lossy(&buf[..end]),
        Err(_) => text.to_string(),
    }
}

/// The entries under a verb's `Shell` key.
fn registry_entries(path: &str, depth: u32) -> Vec<Node> {
    use windows::Win32::System::Registry::HKEY_CLASSES_ROOT;
    const SEPARATOR_BEFORE: u32 = 0x20;
    const SEPARATOR_AFTER: u32 = 0x40;
    let line = || Node {
        separator: true,
        ..Default::default()
    };
    let shell = format!(r"{path}\Shell");
    let mut names = crate::installed::subkeys(HKEY_CLASSES_ROOT, &shell);
    names.sort();
    let mut out: Vec<Node> = Vec::new();
    for name in names {
        let key = format!(r"{shell}\{name}");
        let verb = Verb::read(&key, &name);
        let mut command = None;
        crate::startup::values(
            HKEY_CLASSES_ROOT,
            &format!(r"{key}\command"),
            |n, _, data| {
                if n.is_empty() {
                    command = Some(crate::startup::expand_env(&registry_text(data)));
                }
            },
        );
        let sub = if command.is_none() && depth < 2 {
            registry_entries(&key, depth + 1)
        } else {
            Vec::new()
        };
        if command.is_none() && sub.is_empty() {
            continue;
        }
        if verb.flags & SEPARATOR_BEFORE != 0 && out.last().is_some_and(|n| !n.separator) {
            out.push(line());
        }
        out.push(Node {
            label: verb.label,
            image: verb.icon.as_deref().and_then(registry_icon),
            command,
            sub,
            ..Default::default()
        });
        if verb.flags & SEPARATOR_AFTER != 0 {
            out.push(line());
        }
    }
    out
}

/// The picture of an `Icon` value: a file, with or without ",index".
fn registry_icon(value: &str) -> Option<crate::shell::Bgra> {
    let v = crate::startup::expand_env(value);
    let v = v.trim().trim_matches('"');
    let file = match v.rsplit_once(',') {
        Some((f, n)) if n.trim().parse::<i32>().is_ok() => f.trim().trim_matches('"'),
        _ => v,
    };
    crate::files::icon(file, 16)
}

/// Runs command `id` (from [`items`] for the same paths). Handlers may show their own
/// windows, owned by `owner`.
pub fn invoke(
    owner: Option<crate::Hwnd>,
    paths: &[std::path::PathBuf],
    id: u32,
) -> crate::Result<()> {
    let built = build(paths)?;
    if let Some(m2) = built.menu.cast::<IContextMenu2>().ok().as_ref() {
        // Let handlers that fill submenus lazily do so, so the ids exist again.
        let mut ignored = Vec::new();
        read_menu(
            &built.menu,
            false,
            Some(m2),
            built.hmenu,
            "",
            &mut ignored,
            0,
        );
    }
    run(&built, owner, id)
}

fn run(built: &Built, owner: Option<crate::Hwnd>, id: u32) -> crate::Result<()> {
    let info = CMINVOKECOMMANDINFO {
        cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
        hwnd: owner.map(|h| h.raw()).unwrap_or_default(),
        // MAKEINTRESOURCE: the command's offset from the first id, in the pointer.
        lpVerb: PCSTR((id - FIRST) as usize as *const u8),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` is complete; the verb is an id offset, not a pointer the handler reads
    // as a string (documented MAKEINTRESOURCE use).
    unsafe { built.menu.InvokeCommand(&info) }
}

#[cfg(test)]
mod tests {
    use super::clean_label;

    #[test]
    fn labels_lose_access_keys_and_hints() {
        assert_eq!(clean_label("&Open"), "Open");
        assert_eq!(clean_label("Open &with Code\tCtrl+O"), "Open with Code");
        assert_eq!(clean_label("Tom && Jerry"), "Tom & Jerry");
        assert_eq!(clean_label("  "), "");
    }

    /// Reads the desktop's own menu (machine dependent; shows nothing, runs nothing).
    #[test]
    #[ignore = "reads this machine's menu"]
    fn reads_the_desktops_menu() {
        fn show(v: &[super::Node], indent: usize) {
            for n in v {
                println!(
                    "{:indent$}{:>4} {} [{}] image {} {}{}",
                    "",
                    n.id,
                    if n.separator { "----" } else { &n.label },
                    n.verb,
                    n.image.as_ref().map_or(0, |i| i.width),
                    if n.disabled { "disabled " } else { "" },
                    if n.checked { "checked" } else { "" }
                );
                show(&n.sub, indent + 6);
            }
        }
        let _com = crate::com::init_sta().unwrap();
        let t = std::time::Instant::now();
        let v = super::background().unwrap();
        println!("{:?}", t.elapsed());
        show(&v, 0);
    }

    /// Reads the shell menu of a real folder (machine dependent; shows nothing, runs nothing).
    #[test]
    #[ignore]
    fn reads_a_shell_menu() {
        let _com = crate::com::init_sta().unwrap();
        let p = std::env::temp_dir();
        for it in super::items(&[p]).unwrap() {
            println!("{:>4}  {}", it.id, it.label);
        }
    }
}
