//! AutoPlay: what happens when a drive, a memory card, a disc or a phone is put in
//! (`autoplay.*` in the settings), which is Explorer's while it runs; and taking drives out
//! safely, from the Win+X menu.
//!
//! Windows says that something changed; what there is now is then read once, on a thread of
//! its own (a drive may have to start up for it).

use std::sync::mpsc::{Receiver, Sender, channel};

use crow_config::PlugIn;
use crow_ui::menu::Entry;
use crow_win32::Win;
use crow_win32::eject::{self, Drive, Kind, Phone};
use crow_win32::msg::WM_APP;

use crate::{App, banner};

/// A thread has something.
pub const READY: u32 = WM_APP + 145;
pub const TIMER: usize = 24;
/// Windows says it several times for one drive, which takes a moment to be ready.
const SETTLE_MS: u32 = 1200;
/// Of the first look, after what is more urgent at the start.
const FIRST_MS: u32 = 6000;

/// Menu items: `EJECT` and the place of the letter in the alphabet.
const EJECT: usize = 1100;
/// In the "icon" of our banners, which no icon in the tray has.
const OURS: u64 = 1 << 60;

#[derive(Clone, Default, PartialEq, Debug)]
pub struct There {
    drives: Vec<Drive>,
    phones: Vec<Phone>,
}

enum News {
    There(There),
    Ejected(char, Result<(), String>),
    /// Drives that are almost full.
    Full(Vec<crate::space::Full>),
}

pub struct Plugged {
    /// What was there at the last look; `None` before the first.
    there: Option<There>,
    channel: (Sender<News>, Receiver<News>),
    /// What a click on the banner opens: one of CrowShell's programs and its arguments.
    offer: Option<String>,
    banners: u64,
}

impl Default for Plugged {
    fn default() -> Self {
        Self {
            there: None,
            channel: channel(),
            offer: None,
            banners: 0,
        }
    }
}

/// What is new since the last look (pure; unit tested). Another card in the same reader is
/// new too.
fn news(before: &There, now: &There) -> There {
    There {
        drives: now
            .drives
            .iter()
            .filter(|d| {
                let same = |b: &&Drive| b.letter == d.letter && b.label == d.label;
                !before.drives.iter().any(|b| same(&b))
            })
            .cloned()
            .collect(),
        phones: now
            .phones
            .iter()
            .filter(|p| !before.phones.iter().any(|b| b.id == p.id))
            .cloned()
            .collect(),
    }
}

/// What to start for a drive (pure; unit tested).
fn start_for(what: PlugIn, root: &str) -> Option<String> {
    // A backslash before the closing quotation mark would hide it: "F:\" needs none.
    match what {
        PlugIn::Nothing => None,
        PlugIn::Import => Some(format!("crowshell-files.exe --import {root}")),
        PlugIn::Ask | PlugIn::Open => Some(format!("crowshell-files.exe {root}")),
    }
}

impl App {
    /// The dock was made: what is there already is not new.
    pub(crate) fn watch_what_is_plugged(&mut self, win: Win) {
        if self.measure.is_none() {
            win.set_timer(TIMER, FIRST_MS);
        }
    }

    /// Windows says that devices came or went (`WM_DEVICECHANGE`).
    pub(crate) fn devices_changed(&mut self, win: Win, what: usize) {
        // DBT_DEVNODES_CHANGED, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE
        if matches!(what, 7 | 0x8000 | 0x8004) && self.measure.is_none() {
            win.set_timer(TIMER, SETTLE_MS);
        }
    }

    /// Reads what there is now.
    pub(crate) fn look_what_is_plugged(&mut self, win: Win) {
        win.kill_timer(TIMER);
        self.plug_work(win, || {
            News::There(There {
                drives: eject::drives(),
                phones: eject::phones(),
            })
        });
    }

    fn plug_work(&self, win: Win, f: impl FnOnce() -> News + Send + 'static) {
        let tx = self.plugged.channel.0.clone();
        let spawned = std::thread::Builder::new()
            .name("plugged-in".into())
            .spawn(move || {
                if tx.send(f()).is_ok() {
                    win.post(READY, 0, 0);
                }
            });
        if let Err(e) = spawned {
            eprintln!("what is plugged in was not read: {e}");
        }
    }

    pub(crate) fn look_at_space(&self, win: Win) {
        self.plug_work(win, || News::Full(crate::space::look()));
    }

    pub(crate) fn plug_news(&mut self, win: Win) {
        let all: Vec<News> = self.plugged.channel.1.try_iter().collect();
        for n in all {
            match n {
                News::There(now) => {
                    let before = self.plugged.there.replace(now.clone());
                    // Explorer does it while it runs.
                    if let Some(before) = before
                        && !self.explorer
                        && self.settings.autoplay
                    {
                        let new = news(&before, &now);
                        self.plug_in(win, &new);
                    }
                }
                News::Full(full) => self.space_found(win, full),
                News::Ejected(letter, done) => {
                    let (title, text) = match done {
                        Ok(()) => (
                            format!("{letter}: can be taken out now"),
                            "Everything is written".to_string(),
                        ),
                        Err(e) => (format!("{letter}: stays in"), e),
                    };
                    self.device_banner(win, "AutoPlay", title, text, None);
                }
            }
        }
    }

    fn plug_in(&mut self, win: Win, new: &There) {
        for d in &new.drives {
            let what = match d.kind {
                Kind::Usb => self.settings.autoplay_usb,
                Kind::Card => self.settings.autoplay_card,
                Kind::Disc => self.settings.autoplay_disc,
            };
            let Some(start) = start_for(what, &d.root()) else {
                continue;
            };
            if what != PlugIn::Ask {
                open(&start);
            } else if !self.settings.quiet {
                let text = "Click to open it. Win+X takes it out again safely.";
                self.device_banner(win, "AutoPlay", d.title(), text.into(), Some(start));
            }
        }
        for p in &new.phones {
            if self.settings.autoplay_phone != PlugIn::Nothing && !self.settings.quiet {
                let start = "crowshell-settings.exe devices".to_string();
                let text = "It is connected".into();
                self.device_banner(win, "AutoPlay", p.name.clone(), text, Some(start));
            }
        }
    }

    /// A banner of ours; a click on it opens `offer`, one of CrowShell's programs and its
    /// arguments.
    pub(crate) fn device_banner(
        &mut self,
        win: Win,
        app: &str,
        title: String,
        text: String,
        offer: Option<String>,
    ) {
        self.plugged.banners += 1;
        let icon = OURS | self.plugged.banners;
        let shown = self.show_banner(banner::Balloon {
            icon,
            app: app.into(),
            image: None,
            title,
            text,
            reply_to: win,
        });
        self.plugged.offer = offer.filter(|_| shown);
    }

    /// A banner is gone; whether it was one of ours.
    pub(crate) fn plug_banner_gone(&mut self, icon: u64, clicked: bool) -> bool {
        if icon & OURS == 0 {
            return false;
        }
        // Of an earlier one, which made room for the one shown now.
        if icon == OURS | self.plugged.banners
            && let Some(start) = self.plugged.offer.take()
            && clicked
        {
            open(&start);
        }
        true
    }

    /// The entries of the Win+X menu that take drives out.
    pub(crate) fn eject_entries(&self) -> Vec<Entry> {
        let drives = self.plugged.there.iter().flat_map(|t| &t.drives);
        drives
            .map(|d| Entry::Item {
                id: EJECT + (d.letter as u8 - b'A') as usize,
                glyph: '\u{F847}',
                label: format!("Eject {}", d.title()),
                danger: false,
            })
            .collect()
    }

    pub(crate) fn eject_pick(&mut self, win: Win, id: usize) -> bool {
        let Some(n) = id.checked_sub(EJECT).filter(|n| *n < 26) else {
            return false;
        };
        let letter = (b'A' + n as u8) as char;
        self.plug_work(win, move || News::Ejected(letter, eject::eject(letter)));
        true
    }
}

fn open(what: &str) {
    if let Err(e) = crate::open_companion_args(what, "") {
        eprintln!("autoplay: {what}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive(letter: char, label: &str) -> Drive {
        Drive {
            letter,
            kind: Kind::Usb,
            label: label.into(),
            container: None,
        }
    }

    #[test]
    fn only_what_is_new_is_told() {
        let mut t = There::default();
        t.drives.push(drive('E', "Old"));
        let mut now = t.clone();
        assert_eq!(news(&t, &now), There::default());
        now.drives.push(drive('F', ""));
        now.drives[0].label = "Other card".into();
        now.phones.push(Phone {
            id: "x".into(),
            name: "Phone".into(),
        });
        let new = news(&t, &now);
        assert_eq!((new.drives.len(), new.phones.len()), (2, 1));
        // Taken out: nothing to say.
        assert_eq!(news(&now, &t).drives, [drive('E', "Old")]);
        assert_eq!(news(&now, &There::default()), There::default());
    }

    #[test]
    fn starts_what_was_chosen() {
        assert_eq!(start_for(PlugIn::Nothing, "F:\\"), None);
        let open = start_for(PlugIn::Open, "F:\\").unwrap();
        assert_eq!(open, "crowshell-files.exe F:\\");
        assert!(
            start_for(PlugIn::Import, "F:\\")
                .unwrap()
                .contains("--import")
        );
    }
}
