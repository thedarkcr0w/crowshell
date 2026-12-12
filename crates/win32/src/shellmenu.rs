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

/// What an entry of [`tree`] or [`background`] was when it was shown, to find it again in the
/// menu as it is built anew to run it: there an app's part of the shell may have added more
/// or fewer entries than the first time, and the same number may be another command (one
/// that was not shown, such as Delete).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    pub id: u32,
    /// The labels of the submenus it is in, and its own.
    pub labels: Vec<String>,
    pub verb: String,
}

/// What [`invoke_tree`] says when what was picked is not in the menu any more.
pub const CHANGED: &str = "The menu changed after it was shown, so nothing was done: open it again";

/// Runs what was picked of [`tree`] for the same paths. Handlers may show their own windows,
/// owned by `owner`.
pub fn invoke_tree(
    owner: Option<crate::Hwnd>,
    paths: &[std::path::PathBuf],
    picked: &Picked,
) -> crate::Result<()> {
    let built = build(paths)?;
    let menu2: Option<IContextMenu2> = built.menu.cast().ok();
    // Submenus are filled when read, so the ids exist again.
    let nodes = read_nodes(
        &built.menu,
        menu2.as_ref(),
        built.hmenu,
        0,
        &Shown::of(paths),
    );
    run(&built, owner, find(&nodes, picked)?)
}

/// The id that `picked` has now in `nodes`: its own, where that still has its label and verb;
/// else the one entry with its verb, else the one with its labels. (Pure; unit tested.)
fn find(nodes: &[Node], picked: &Picked) -> crate::Result<u32> {
    let mut all: Vec<(Vec<String>, &Node)> = Vec::new();
    fn walk<'a>(nodes: &'a [Node], above: &[String], all: &mut Vec<(Vec<String>, &'a Node)>) {
        for n in nodes.iter().filter(|n| !n.separator && !n.disabled) {
            let mut labels = above.to_vec();
            labels.push(n.label.clone());
            if n.sub.is_empty() {
                if n.id != 0 {
                    all.push((labels, n));
                }
            } else {
                walk(&n.sub, &labels, all);
            }
        }
    }
    walk(nodes, &[], &mut all);
    let same_verb = |n: &Node| n.verb.eq_ignore_ascii_case(&picked.verb);
    let only = |v: Vec<&(Vec<String>, &Node)>| match v.as_slice() {
        [(_, n)] => Some(n.id),
        _ => None,
    };
    let at_id = all.iter().find(|(_, n)| n.id == picked.id);
    if let Some((labels, n)) = at_id
        && *labels == picked.labels
        && same_verb(n)
    {
        return Ok(n.id);
    }
    let by_verb = || {
        let with: Vec<_> = all.iter().filter(|(_, n)| same_verb(n)).collect();
        let named = with.iter().copied().filter(|(l, _)| *l == picked.labels);
        let named: Vec<_> = named.collect();
        only(with).or_else(|| only(named))
    };
    // By its labels, but not one called so that does something else.
    let by_labels = || {
        let other = |n: &Node| !n.verb.is_empty() && !picked.verb.is_empty() && !same_verb(n);
        let at = all.iter().filter(|(l, n)| *l == picked.labels && !other(n));
        only(at.collect())
    };
    let by_verb = || (!picked.verb.is_empty()).then(by_verb).flatten();
    by_verb()
        .or_else(by_labels)
        .ok_or_else(|| crate::Error::new(windows::Win32::Foundation::E_FAIL, CHANGED))
}

/// Keeps the process that ran a command while what an app's part of the shell started goes on
/// in it after the command returned (unpacking on a thread of its own): such parts hold their
/// host through `SHGetInstanceExplorer`, as they would hold Explorer.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shsetinstanceexplorer>
/// <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shgetinstanceexplorer>
pub struct Kept {
    held: windows::core::IUnknown,
    free: std::sync::Arc<crate::signal::Signal>,
}

/// The object they hold: raises its signal when the last of them lets go.
#[windows_core::implement]
struct Holder(std::sync::Arc<crate::signal::Signal>);

impl Drop for Holder {
    fn drop(&mut self) {
        self.0.raise();
    }
}

impl Kept {
    /// From now on until [`Kept::wait`]. Only for a process of its own that runs commands: some
    /// parts of the shell take a process that does this for Explorer.
    pub fn new() -> crate::Result<Self> {
        let free = std::sync::Arc::new(crate::signal::Signal::new()?);
        let held: windows::core::IUnknown = Holder(free.clone()).into();
        // SAFETY: a free-threaded object of ours (agile, its count kept atomically), which
        // stays alive while it is set: `Kept` holds it until it takes it back.
        unsafe { windows::Win32::UI::Shell::SHSetInstanceExplorer(&held) };
        Ok(Self { held, free })
    }

    /// Takes the reference back and waits until nobody holds the process any more, at most
    /// `limit`, answering this thread's messages meanwhile (what goes on may ask its windows).
    pub fn wait(self, limit: std::time::Duration) {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
            PeekMessageW, QS_ALLINPUT, TranslateMessage, WM_QUIT,
        };
        // SAFETY: documented: NULL makes the reference unavailable to those who ask later.
        unsafe {
            windows::Win32::UI::Shell::SHSetInstanceExplorer(None::<&windows::core::IUnknown>)
        };
        let Self { held, free } = self;
        drop(held);
        let end = std::time::Instant::now() + limit;
        loop {
            let left = end.saturating_duration_since(std::time::Instant::now());
            let ms = left.as_millis().min(u128::from(u32::MAX - 1)) as u32;
            if ms == 0 {
                return;
            }
            let handles = [free.handle()];
            // SAFETY: one live event handle, ours while `free` lives.
            let r = unsafe {
                MsgWaitForMultipleObjectsEx(Some(&handles), ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            };
            if r.0 != WAIT_OBJECT_0.0 + 1 {
                return; // free, the time is up, or it failed
            }
            let mut msg = MSG::default();
            // SAFETY: `msg` outlives each call; messages of this thread are dispatched as a
            // message loop does.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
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

/// Runs what was picked of [`background`].
pub fn invoke_background(owner: Option<crate::Hwnd>, picked: &Picked) -> crate::Result<()> {
    let built = build_background()?;
    let menu2: Option<IContextMenu2> = built.menu.cast().ok();
    // Submenus are filled when read, so the ids exist again.
    let nodes = read_nodes(
        &built.menu,
        menu2.as_ref(),
        built.hmenu,
        0,
        &Shown::background(),
    );
    run(&built, owner, find(&nodes, picked)?)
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
    use super::{CHANGED, Node, Picked, clean_label, find};

    fn command(id: u32, label: &str, verb: &str) -> Node {
        Node {
            id,
            label: label.into(),
            verb: verb.into(),
            ..Default::default()
        }
    }

    fn picked(id: u32, labels: &[&str], verb: &str) -> Picked {
        Picked {
            id,
            labels: labels.iter().map(|l| l.to_string()).collect(),
            verb: verb.into(),
        }
    }

    /// An app's part of the shell adds one entry more the second time: every number after it
    /// is another command, and the one shown is found again by its verb or labels.
    #[test]
    fn what_was_shown_is_run_and_nothing_else() {
        let mut zip = command(0, "7-Zip", "");
        zip.sub = vec![command(5, "Add to archive...", "")];
        let shown = vec![
            command(1, "Edit", "edit"),
            command(2, "Scan with Defender", ""),
            zip.clone(),
            command(3, "Delete", "delete"),
        ];
        // As it was: each its own number.
        assert_eq!(
            find(&shown, &picked(2, &["Scan with Defender"], "")).unwrap(),
            2
        );
        assert_eq!(
            find(&shown, &picked(5, &["7-Zip", "Add to archive..."], "")).unwrap(),
            5
        );
        let mut zip_again = zip;
        zip_again.sub = vec![command(6, "Add to archive...", "")];
        let again = vec![
            command(1, "Print", "print"),
            command(2, "Edit", "edit"),
            command(3, "Scan with Defender", ""),
            zip_again,
            command(5, "Delete", "delete"),
        ];
        assert_eq!(find(&again, &picked(1, &["Edit"], "edit")).unwrap(), 2);
        assert_eq!(
            find(&again, &picked(2, &["Scan with Defender"], "")).unwrap(),
            3
        );
        // 5 is Delete now.
        let add = picked(5, &["7-Zip", "Add to archive..."], "");
        assert_eq!(find(&again, &add).unwrap(), 6);
        // Gone, or not to be told from another: nothing is run.
        let gone = find(&again, &picked(4, &["Open with Code"], "")).unwrap_err();
        assert_eq!(gone.message(), CHANGED);
        let two = vec![command(1, "Edit", ""), command(2, "Edit", "")];
        assert!(find(&two, &picked(1, &["Edit"], "x")).is_err());
        // Called the same, doing something else.
        let other = vec![command(1, "Edit", "delete")];
        assert!(find(&other, &picked(1, &["Edit"], "edit")).is_err());
        // Two of a verb: the one in the same place.
        let mut sub = command(0, "More", "");
        sub.sub = vec![command(4, "Open", "open")];
        let twice = vec![command(1, "Open", "open"), sub];
        assert_eq!(
            find(&twice, &picked(9, &["More", "Open"], "open")).unwrap(),
            4
        );
        // One that can't be used now is not run.
        let mut off = command(1, "Edit", "edit");
        off.disabled = true;
        assert!(find(&[off], &picked(1, &["Edit"], "edit")).is_err());
    }

    /// Something that holds the process, as an app's part of the shell would, is waited for;
    /// and the wait ends when it lets go.
    #[test]
    fn the_process_is_kept_while_it_is_held() {
        use std::time::{Duration, Instant};
        use windows::Win32::UI::Shell::SHGetInstanceExplorer;
        let kept = super::Kept::new().unwrap();
        // SAFETY: documented; the reference is ours to release (on drop).
        let held = unsafe { SHGetInstanceExplorer() }.unwrap();
        struct Held(#[allow(dead_code)] windows::core::IUnknown);
        // SAFETY: documented as free-threaded; it is only released over there.
        unsafe impl Send for Held {}
        let held = Held(held);
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        let t = Instant::now();
        kept.wait(Duration::from_secs(20));
        let waited = t.elapsed();
        assert!(waited >= Duration::from_millis(250), "{waited:?}");
        assert!(waited < Duration::from_secs(10), "{waited:?}");
        worker.join().unwrap();
        // Nobody can take it after.
        // SAFETY: as above.
        assert!(unsafe { SHGetInstanceExplorer() }.is_err());
    }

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
