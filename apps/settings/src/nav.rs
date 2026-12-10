//! The sections by what they are about: the sidebar's list, with a heading for each group, and
//! the Control Panel page's categories.

use crate::*;

pub struct Category {
    pub title: &'static str,
    pub glyph: char,
    pub sections: &'static [usize],
}

#[rustfmt::skip]
pub const CATEGORIES: [Category; 8] = [
    Category { title: "System", glyph: '\u{E7F8}', sections: &[
        SEC_SYSTEM, SEC_COMPUTER, SEC_DISPLAY, SEC_NIGHT, SEC_SOUND, SEC_NOTES, SEC_POWER,
        SEC_STORAGE, SEC_BACKUP, SEC_RECOVERY, SEC_TROUBLE, SEC_UPDATE, SEC_BACKGROUND,
        SEC_RATING,
    ] },
    Category { title: "Devices", glyph: '\u{E772}', sections: &[
        SEC_PRINTERS, SEC_BLUETOOTH, SEC_INPUT, SEC_GAMEPADS, SEC_AUTOPLAY, SEC_LIGHTING,
    ] },
    Category { title: "Network", glyph: '\u{E774}', sections: &[
        SEC_NETWORK, SEC_WIFI, SEC_SHARING, SEC_VPN, SEC_REMOTE,
    ] },
    Category { title: "Look and sound", glyph: '\u{E771}', sections: &[
        SEC_PERSONAL, SEC_THEMES, SEC_GLASS, SEC_DOCK, SEC_SOUNDS, SEC_SAVER, SEC_POINTERS,
        SEC_FONTS,
    ] },
    Category { title: "Apps", glyph: '\u{E71D}', sections: &[
        SEC_APPS, SEC_FEATURES, SEC_STARTUP, SEC_DEFAULTS, SEC_GAMING,
    ] },
    Category { title: "People", glyph: '\u{E716}', sections: &[
        SEC_ACCOUNT, SEC_USERS, SEC_PASSWORDS,
    ] },
    Category { title: "Security", glyph: '\u{EA18}', sections: &[
        SEC_PRIVACY, SEC_DEFENDER, SEC_FIREWALL, SEC_PERMISSIONS, SEC_ENCRYPTION,
    ] },
    Category { title: "Time, language and access", glyph: '\u{E775}', sections: &[
        SEC_TIME, SEC_REGION, SEC_ACCESS, SEC_SPEECH, SEC_ABOUT,
    ] },
];

/// Where a line of the sidebar's list is, from the list's top.
pub struct Line {
    pub y: f32,
    /// A section, or the heading of category `Err`.
    pub what: Result<usize, usize>,
}

pub const HEAD: f32 = 32.0;

/// The sidebar's list: the Control Panel, then each category's sections under its name.
pub fn lines() -> Vec<Line> {
    let mut y = NAV_ROW;
    let mut v = vec![Line {
        y: 0.0,
        what: Ok(SEC_HOME),
    }];
    for (i, c) in CATEGORIES.iter().enumerate() {
        v.push(Line { y, what: Err(i) });
        y += HEAD;
        for &s in c.sections {
            v.push(Line { y, what: Ok(s) });
            y += NAV_ROW;
        }
    }
    v
}

pub fn height() -> f32 {
    CATEGORIES
        .iter()
        .map(|c| HEAD + c.sections.len() as f32 * NAV_ROW)
        .sum::<f32>()
        + NAV_ROW
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_section_is_listed_once() {
        let mut all: Vec<usize> = lines().iter().filter_map(|l| l.what.ok()).collect();
        all.sort_unstable();
        assert_eq!(all, (0..SECTIONS.len()).collect::<Vec<_>>());
        let last = lines().pop().map(|l| l.y + NAV_ROW);
        assert_eq!(last, Some(height()));
    }
}
