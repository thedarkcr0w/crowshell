//! The order of the sections in the sidebar.

use crate::*;

#[rustfmt::skip]
pub const NAV: [usize; SECTIONS.len() - 2] = [
    SEC_SYSTEM, SEC_COMPUTER, SEC_DISPLAY, SEC_USBSCREEN, SEC_NIGHT,
    SEC_APPS, SEC_FEATURES, SEC_STARTUP, SEC_DEFAULTS, SEC_TERMINAL, SEC_GAMING, SEC_OLD,
    SEC_SOUND, SEC_SOUNDS, SEC_SPEECH, SEC_NOTES,
    SEC_INPUT, SEC_POINTERS, SEC_TYPING,
    SEC_BLUETOOTH, SEC_PRINTERS, SEC_CAMERAS, SEC_GAMEPADS, SEC_AUTOPLAY,
    SEC_WIFI, SEC_NETWORK, SEC_SHARING, SEC_VPN, SEC_REMOTE,
    SEC_POWER, SEC_STORAGE, SEC_BACKUP, SEC_RECOVERY, SEC_TROUBLE, SEC_AGENTS, SEC_RATING,
    SEC_PERSONAL, SEC_DESKTOP, SEC_LOCK, SEC_THEMES, SEC_SAVER, SEC_LIGHTING, SEC_FANS, SEC_GLASS, SEC_FONTS, SEC_ACCESS,
    SEC_ACCOUNT, SEC_USERS, SEC_PASSWORDS, SEC_TIME, SEC_REGION,
    SEC_PRIVACY, SEC_DEFENDER, SEC_FIREWALL, SEC_PERMISSIONS, SEC_ENCRYPTION,
    SEC_UPDATE, SEC_BACKGROUND, SEC_INDEX, SEC_DEVELOPER, SEC_TOOLS, SEC_DOCK, SEC_MULTITASK, SEC_ABOUT,
];

/// The line of the sidebar a section belongs to: some are reached from another one.
pub fn shown(section: usize) -> usize {
    match section {
        SEC_KEYBOARD => SEC_INPUT,
        SEC_PLANS => SEC_POWER,
        s => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_section_is_listed_once() {
        let mut all: Vec<usize> = NAV.into_iter().chain([SEC_KEYBOARD, SEC_PLANS]).collect();
        all.sort_unstable();
        assert!(all.iter().enumerate().all(|(i, s)| i == *s));
        assert_eq!(all.len(), SECTIONS.len());
    }
}
