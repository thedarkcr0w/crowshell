//! Settings' search: what can be found, and where it is.

use crate::{
    SEC_ABOUT, SEC_ACCESS, SEC_ACCOUNT, SEC_APPS, SEC_BLUETOOTH, SEC_DEFAULTS, SEC_DISPLAY,
    SEC_DOCK, SEC_FONTS, SEC_GLASS, SEC_INPUT, SEC_LIGHTING, SEC_NETWORK, SEC_NIGHT, SEC_PERSONAL,
    SEC_POWER, SEC_PRINTERS, SEC_SOUND, SEC_STORAGE, SEC_SYSTEM, SEC_TIME, SEC_UPDATE, SEC_WIFI,
    SECTIONS,
};

/// Title, other words people may type for it, section.
#[rustfmt::skip]
const THINGS: &[(&str, &str, usize)] = &[
    ("Windows version", "build edition winver os", SEC_SYSTEM),
    ("Processor", "cpu cores threads", SEC_SYSTEM),
    ("Installed memory", "ram", SEC_SYSTEM),
    ("Graphics cards", "gpu video vram nvidia amd", SEC_SYSTEM),
    ("PC specs", "specifications hardware copy dxdiag computer name", SEC_SYSTEM),
    ("Motherboard and BIOS", "mainboard firmware", SEC_SYSTEM),
    ("Resolution", "screen size pixels", SEC_DISPLAY),
    ("Refresh rate", "hz hertz", SEC_DISPLAY),
    ("HDR", "high dynamic range auto", SEC_DISPLAY),
    ("Main display", "primary monitor", SEC_DISPLAY),
    ("Orientation", "rotate portrait landscape flip", SEC_DISPLAY),
    ("Arrange displays", "monitors multiple second extend", SEC_DISPLAY),
    ("Scale", "dpi text bigger zoom", SEC_DISPLAY),
    ("Night light", "blue warm eyes evening", SEC_NIGHT),
    ("Warmth", "color temperature", SEC_NIGHT),
    ("Uninstall a program", "remove installed apps software add", SEC_APPS),
    ("Default browser", "web http https link", SEC_DEFAULTS),
    ("Default apps", "file type association open with pdf music photo", SEC_DEFAULTS),
    ("Volume", "loud mute speakers headphones", SEC_SOUND),
    ("Output device", "speakers headphones audio", SEC_SOUND),
    ("Microphone", "input device recording mic", SEC_SOUND),
    ("Volume mixer", "app volume", SEC_SOUND),
    ("Pointer speed", "mouse sensitivity dpi cursor", SEC_INPUT),
    ("Mouse acceleration", "enhance pointer precision", SEC_INPUT),
    ("Primary mouse button", "left right handed swap", SEC_INPUT),
    ("Wheel lines", "mouse scroll", SEC_INPUT),
    ("Double-click speed", "mouse", SEC_INPUT),
    ("Key repeat", "keyboard delay rate", SEC_INPUT),
    ("Bluetooth", "radio on off", SEC_BLUETOOTH),
    ("Add a device", "pair connect headset controller", SEC_BLUETOOTH),
    ("Remove a device", "unpair forget", SEC_BLUETOOTH),
    ("Printers", "print scanner queue default", SEC_PRINTERS),
    ("Wi-Fi networks", "wireless internet connect wlan", SEC_WIFI),
    ("Forget a network", "wifi password", SEC_WIFI),
    ("IP address", "ipv4 ipv6 dns mac adapter ethernet", SEC_NETWORK),
    ("Network adapters", "ethernet lan cable", SEC_NETWORK),
    ("Power plan", "balanced high performance ultimate", SEC_POWER),
    ("Sleep", "screen off timeout hibernate", SEC_POWER),
    ("Shut down or restart", "power off reboot sign out lock", SEC_POWER),
    ("Battery", "saver charge", SEC_POWER),
    ("Free up space", "clean temporary files disk cleanup", SEC_STORAGE),
    ("Drives", "disk space usage ssd", SEC_STORAGE),
    ("Recycle Bin", "trash empty", SEC_STORAGE),
    ("Wallpaper", "background desktop picture image", SEC_PERSONAL),
    ("Wallpaper folders", "background pictures pick", SEC_PERSONAL),
    ("Change wallpaper automatically", "rotate slideshow seconds minutes shuffle", SEC_PERSONAL),
    ("Dark mode", "light theme app color", SEC_PERSONAL),
    ("Accent color", "theme colour", SEC_PERSONAL),
    ("Transparency effects", "see-through acrylic mica", SEC_PERSONAL),
    ("RGB lighting", "lights led color keyboard motherboard fans strip argb", SEC_LIGHTING),
    ("Lighting effect", "rgb breathing rainbow wave solid brightness", SEC_LIGHTING),
    ("Aero-glass", "transparent glass blur clear frosted see-through windows 7", SEC_GLASS),
    ("Glass tint", "dark light transparency opacity color strength", SEC_GLASS),
    ("Fonts", "typeface installed", SEC_FONTS),
    ("Sticky Keys", "shift accessibility ease", SEC_ACCESS),
    ("Filter Keys", "accessibility keyboard", SEC_ACCESS),
    ("Toggle Keys", "caps lock sound", SEC_ACCESS),
    ("Animations", "motion effects", SEC_ACCESS),
    ("Notification duration", "how long banners", SEC_ACCESS),
    ("Your account", "user profile name picture", SEC_ACCOUNT),
    ("Sign-in options", "password pin hello", SEC_ACCOUNT),
    ("Time zone", "clock region", SEC_TIME),
    ("Daylight saving", "summer time clock", SEC_TIME),
    ("Check for updates", "windows update install history", SEC_UPDATE),
    ("Start at sign-in", "startup crowshell boot", SEC_DOCK),
    ("Taskbar", "dock replace stock hide", SEC_DOCK),
    ("Run without Explorer", "shell windows desktop", SEC_DOCK),
    ("Dock display", "which monitor all displays", SEC_DOCK),
    ("Window previews", "dock thumbnails hover", SEC_DOCK),
    ("Tooltips", "dock hover", SEC_DOCK),
    ("PC info in the dock", "cpu ram gpu load monitor", SEC_DOCK),
    ("Windows key", "start launcher", SEC_DOCK),
    ("CrowShell version", "about", SEC_ABOUT),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Found {
    pub title: &'static str,
    pub section: usize,
}

/// How well `word` fits `text` (lowercase): 0 is best; `None` not at all.
fn fit(text: &str, word: &str) -> Option<usize> {
    if text.starts_with(word) {
        return Some(0);
    }
    if text
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(word))
    {
        return Some(1);
    }
    // Inside a word only when there is enough of it to mean something.
    (word.chars().count() >= 3 && text.contains(word)).then_some(3)
}

/// What fits every word of `query`, best first.
pub fn find(query: &str) -> Vec<Found> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let score = |title: &str, more: &str, section: &str| -> Option<usize> {
        let (title, section) = (title.to_lowercase(), section.to_lowercase());
        let each = |w: &&str| {
            fit(&title, w)
                .or_else(|| fit(more, w).map(|n| n + 4))
                .or_else(|| fit(&section, w).map(|n| n + 8))
        };
        words.iter().map(each).sum()
    };
    let sections = SECTIONS
        .iter()
        .enumerate()
        .filter_map(|(i, (_, name))| score(name, "", "").map(|n| (n, name, i)));
    let things = THINGS
        .iter()
        .filter_map(|(t, more, i)| score(t, more, SECTIONS[*i].1).map(|n| (n, t, *i)));
    let mut all: Vec<_> = sections.chain(things).collect();
    all.sort_by_key(|(n, _, _)| *n); // stable: sections first among equals
    let mut out: Vec<Found> = Vec::new();
    for (_, title, section) in all {
        let f = Found { title, section };
        if !out
            .iter()
            .any(|o| o.section == section && o.title.eq_ignore_ascii_case(title))
        {
            out.push(f);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(q: &str) -> Option<(&'static str, usize)> {
        find(q).first().map(|f| (f.title, f.section))
    }

    #[test]
    fn finds_by_name_and_by_other_words() {
        assert_eq!(first("blue"), Some(("Bluetooth & devices", SEC_BLUETOOTH)));
        assert_eq!(first("hz"), Some(("Refresh rate", SEC_DISPLAY)));
        assert_eq!(first("wallp"), Some(("Wallpaper", SEC_PERSONAL)));
        assert_eq!(first("rotate wall").map(|f| f.1), Some(SEC_PERSONAL));
        assert_eq!(first("glass"), Some(("Glass tint", SEC_GLASS)));
        assert!(find("night").iter().all(|f| f.section == SEC_NIGHT));
        // The section and its entry are the same thing: listed once.
        let named = find("night")
            .into_iter()
            .filter(|f| f.title == "Night light");
        assert_eq!(named.count(), 1);
        assert!(find("xyzzy").is_empty() && find("  ").is_empty());
    }
}
