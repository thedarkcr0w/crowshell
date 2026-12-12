//! What Terminal can do: the command palette's list, and the keys.

use crate::panes::Side;
use crate::profiles::Profile;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    NewTab,
    /// A tab of a profile.
    Open(usize),
    NewWindow,
    Duplicate,
    ClosePane,
    /// The program of the pane ended: start it again.
    Restart,
    CloseTab,
    CloseOthers,
    /// The tabs after this one.
    CloseRight,
    SplitRight,
    SplitDown,
    /// The same program beside or below, where there is more room.
    SplitSame,
    /// A pane beside this one, of a profile.
    SplitOpen(usize),
    Focus(Side),
    Push(Side),
    /// One pane fills the tab, or no longer.
    ZoomPane,
    /// The pane goes into a tab of its own.
    PaneToTab,
    NextTab,
    BeforeTab,
    Tab(usize),
    MoveTab(bool),
    Rename,
    Color(Option<usize>),
    Find,
    Copy,
    Paste,
    SelectAll,
    /// The last command and what it wrote.
    SelectCommand,
    /// Selecting with the keyboard, or no longer.
    Mark,
    Clear,
    Bigger,
    Smaller,
    UsualSize,
    LineUp,
    LineDown,
    PageUp,
    PageDown,
    Top,
    Bottom,
    PromptUp,
    PromptDown,
    Fullscreen,
    Palette,
    Settings,
    Export,
    /// The folder the program is in, in Files.
    OpenFolder,
    Elevated,
}

/// The colors a tab can have.
pub const TAB_COLORS: [(&str, (u8, u8, u8)); 8] = [
    ("Red", (255, 95, 87)),
    ("Orange", (255, 159, 64)),
    ("Yellow", (255, 214, 10)),
    ("Green", (48, 209, 88)),
    ("Teal", (64, 200, 224)),
    ("Blue", (10, 132, 255)),
    ("Purple", (191, 90, 242)),
    ("Gray", (142, 142, 147)),
];

/// Everything there is to do, as the palette lists it: what, its name and its keys.
pub fn all(profiles: &[Profile]) -> Vec<(Cmd, String, String)> {
    let mut v: Vec<(Cmd, String, String)> = Vec::new();
    let mut add = |c: Cmd, name: &str, keys: &str| v.push((c, name.into(), keys.into()));
    add(Cmd::NewTab, "New tab", "Ctrl+Shift+T");
    for (i, p) in profiles.iter().enumerate().filter(|(_, p)| !p.hidden) {
        let keys = match i {
            0..9 => format!("Ctrl+Shift+{}", i + 1),
            _ => String::new(),
        };
        add(Cmd::Open(i), &format!("New tab: {}", p.name), &keys);
    }
    add(Cmd::Duplicate, "Duplicate tab", "Ctrl+Shift+D");
    add(Cmd::SplitRight, "Split to the right", "Alt+Shift++");
    add(Cmd::SplitDown, "Split down", "Alt+Shift+-");
    add(Cmd::SplitSame, "Duplicate pane", "Alt+Shift+D");
    for (i, p) in profiles.iter().enumerate().filter(|(_, p)| !p.hidden) {
        add(Cmd::SplitOpen(i), &format!("Split: {}", p.name), "");
    }
    add(Cmd::ClosePane, "Close", "Ctrl+Shift+W");
    add(
        Cmd::Restart,
        "Start the program that ended again",
        "Ctrl+Shift+R",
    );
    add(Cmd::CloseTab, "Close tab", "");
    add(Cmd::CloseOthers, "Close other tabs", "");
    add(Cmd::CloseRight, "Close the tabs to the right", "");
    add(Cmd::Find, "Find", "Ctrl+Shift+F");
    add(Cmd::Copy, "Copy", "Ctrl+Shift+C");
    add(Cmd::Paste, "Paste", "Ctrl+V");
    add(Cmd::SelectAll, "Select all", "Ctrl+Shift+A");
    add(
        Cmd::SelectCommand,
        "Select the last command and what it wrote",
        "",
    );
    add(Cmd::Mark, "Select with the keyboard (mark)", "Ctrl+Shift+M");
    add(Cmd::Clear, "Clear everything", "Ctrl+Shift+K");
    add(Cmd::Export, "Save the text to a file", "");
    add(Cmd::OpenFolder, "Open the folder in Files", "");
    add(Cmd::Rename, "Rename tab", "");
    for (i, (name, _)) in TAB_COLORS.iter().enumerate() {
        add(Cmd::Color(Some(i)), &format!("Color the tab: {name}"), "");
    }
    add(Cmd::Color(None), "Color the tab: none", "");
    add(Cmd::NextTab, "Next tab", "Ctrl+Tab");
    add(Cmd::BeforeTab, "Tab before", "Ctrl+Shift+Tab");
    add(Cmd::MoveTab(false), "Move tab left", "");
    add(Cmd::MoveTab(true), "Move tab right", "");
    for (side, name) in [
        (Side::Left, "left"),
        (Side::Right, "right"),
        (Side::Up, "up"),
        (Side::Down, "down"),
    ] {
        let mut keys = name.to_string();
        keys[..1].make_ascii_uppercase();
        add(
            Cmd::Focus(side),
            &format!("Go to the pane {name}"),
            &format!("Alt+{keys}"),
        );
        add(
            Cmd::Push(side),
            &format!("Move the pane's edge {name}"),
            &format!("Alt+Shift+{keys}"),
        );
    }
    add(Cmd::ZoomPane, "This pane fills the tab, or no longer", "");
    add(Cmd::PaneToTab, "Move the pane to a new tab", "");
    add(Cmd::Bigger, "Larger text", "Ctrl++");
    add(Cmd::Smaller, "Smaller text", "Ctrl+-");
    add(Cmd::UsualSize, "Text in its usual size", "Ctrl+0");
    add(Cmd::PageUp, "Scroll up", "Shift+Page Up");
    add(Cmd::PageDown, "Scroll down", "Shift+Page Down");
    add(Cmd::Top, "Scroll to the top", "Ctrl+Shift+Home");
    add(Cmd::Bottom, "Scroll to the bottom", "Ctrl+Shift+End");
    add(Cmd::PromptUp, "To the command before", "Ctrl+Alt+Up");
    add(Cmd::PromptDown, "To the command after", "Ctrl+Alt+Down");
    add(Cmd::Fullscreen, "Full screen", "F11");
    add(Cmd::NewWindow, "New window", "Ctrl+Shift+N");
    add(Cmd::Elevated, "New window as administrator", "");
    add(Cmd::Settings, "Settings", "Ctrl+,");
    v
}

/// What the palette shows for what was typed: all of its words are in a name.
pub fn matching(all: &[(Cmd, String, String)], typed: &str) -> Vec<usize> {
    let typed = typed.to_lowercase();
    let words: Vec<&str> = typed.split_whitespace().collect();
    let mut v: Vec<usize> = (0..all.len())
        .filter(|&i| {
            let name = all[i].1.to_lowercase();
            words.iter().all(|w| name.contains(w))
        })
        .collect();
    // Those that begin with it first.
    v.sort_by_key(|&i| !all[i].1.to_lowercase().starts_with(typed.trim()));
    v
}

/// What keys do. Some only where there is something to do (a program gets them otherwise).
pub fn of_keys(vk: u16, ctrl: bool, shift: bool, alt: bool) -> Option<Cmd> {
    const LEFT: u16 = 0x25;
    const UP: u16 = 0x26;
    const RIGHT: u16 = 0x27;
    const DOWN: u16 = 0x28;
    let side = || match vk {
        LEFT => Some(Side::Left),
        RIGHT => Some(Side::Right),
        UP => Some(Side::Up),
        DOWN => Some(Side::Down),
        _ => None,
    };
    Some(match (ctrl, shift, alt) {
        (true, true, false) => match vk {
            0x54 => Cmd::NewTab,
            0x31..=0x39 => Cmd::Open(vk as usize - 0x31),
            0x57 => Cmd::ClosePane,
            0x52 => Cmd::Restart,
            0x44 => Cmd::Duplicate,
            0x4E => Cmd::NewWindow,
            0x46 => Cmd::Find,
            0x50 => Cmd::Palette,
            0x41 => Cmd::SelectAll,
            0x4D => Cmd::Mark,
            0x4B => Cmd::Clear,
            0x43 => Cmd::Copy,
            0x56 => Cmd::Paste,
            0x09 => Cmd::BeforeTab,
            UP => Cmd::LineUp,
            DOWN => Cmd::LineDown,
            0x21 => Cmd::PageUp,
            0x22 => Cmd::PageDown,
            0x24 => Cmd::Top,
            0x23 => Cmd::Bottom,
            0xBB | 0x6B => Cmd::Bigger,
            0xBD | 0x6D => Cmd::Smaller,
            _ => return None,
        },
        (true, false, false) => match vk {
            0x43 => Cmd::Copy,
            0x56 => Cmd::Paste,
            0x09 => Cmd::NextTab,
            0xBB | 0x6B => Cmd::Bigger,
            0xBD | 0x6D => Cmd::Smaller,
            0x30 | 0x60 => Cmd::UsualSize,
            0x2D => Cmd::Copy, // Ctrl+Insert
            0xBC => Cmd::Settings,
            _ => return None,
        },
        (false, true, false) => match vk {
            0x21 => Cmd::PageUp,
            0x22 => Cmd::PageDown,
            0x23 => Cmd::Bottom,
            0x2D => Cmd::Paste,
            _ => return None,
        },
        (false, true, true) => match vk {
            0xBB | 0x6B => Cmd::SplitRight,
            0xBD | 0x6D => Cmd::SplitDown,
            0x44 => Cmd::SplitSame,
            _ => Cmd::Push(side()?),
        },
        (false, false, true) if vk == 0x0D => Cmd::Fullscreen,
        (false, false, true) => Cmd::Focus(side()?),
        (true, false, true) => match vk {
            UP => Cmd::PromptUp,
            DOWN => Cmd::PromptDown,
            0x31..=0x39 => Cmd::Tab(vk as usize - 0x31),
            _ => return None,
        },
        (false, false, false) if vk == 0x7A => Cmd::Fullscreen,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_found_by_their_words() {
        let a = all(&[]);
        let names = |q: &str| -> Vec<&str> {
            let m = matching(&a, q);
            m.iter().map(|&i| a[i].1.as_str()).collect()
        };
        assert_eq!(names("split")[0], "Split to the right");
        assert!(names("tab new").contains(&"New tab"));
        assert_eq!(names("close")[0], "Close");
        assert_eq!(names("xyzzy"), [""; 0]);
        assert_eq!(names("").len(), a.len());
    }

    #[test]
    fn keys_do_what_the_palette_says() {
        let press = |keys: &str| {
            let vk = match keys.rsplit('+').next().unwrap() {
                "" => 0xBB,
                "-" => 0xBD,
                "," => 0xBC,
                "Tab" => 0x09,
                "F11" => 0x7A,
                "Left" => 0x25,
                "Up" => 0x26,
                "Right" => 0x27,
                "Down" => 0x28,
                "Page Up" => 0x21,
                "Page Down" => 0x22,
                "Home" => 0x24,
                "End" => 0x23,
                k => u16::from(k.as_bytes()[0]),
            };
            of_keys(
                vk,
                keys.contains("Ctrl"),
                keys.contains("Shift"),
                keys.contains("Alt"),
            )
        };
        for (c, name, keys) in all(&[]).iter().filter(|c| !c.2.is_empty()) {
            assert_eq!(press(keys), Some(*c), "{name}: {keys}");
        }
    }
}
