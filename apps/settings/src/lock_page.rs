//! Settings > Lock screen: its picture and what else shows on it, and what locks the PC.

use std::path::PathBuf;

use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::{Win, lockscreen, monitor, ownpage, session, wallpaper};

use crate::page::{Group, Note, Row, Source, Worker, button};

const CHOOSE: usize = 1;
const WALLPAPER: usize = 2;
const SPOTLIGHT: usize = 3;
const TIPS: usize = 4;
const NOTES: usize = 5;
const WIDGETS: usize = 6;
const LOCK: usize = 7;
const SAVER: usize = 8;
const POWER: usize = 9;
const ACCOUNT: usize = 10;

enum Msg {
    Picture(Option<PathBuf>),
    Note(Note),
}

pub struct LockPage {
    picture: Option<PathBuf>,
    worker: Worker<Msg>,
}

/// Shows `path` there, and says what came of it.
fn show(path: &str) -> Note {
    Some(match lockscreen::set_picture(path) {
        Ok(()) => {
            // Windows' own picture of the day would take its place again.
            let _ = ownpage::LOCK_SPOTLIGHT.set(0);
            ("The lock screen has the new picture".into(), false)
        }
        Err(e) => (format!("Windows didn't take it: {}", e.message()), true),
    })
}

/// The wallpaper of the main display.
fn wallpaper_file() -> Option<String> {
    wallpaper::for_monitor(monitor::primary()?.monitor)
        .ok()?
        .path
}

impl LockPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            picture: None,
            worker: Worker::new(win),
        };
        p.refresh();
        p
    }

    fn change(&mut self, path: impl FnOnce() -> Option<String> + Send + 'static) {
        self.worker.then(move |r| {
            if let Some(p) = path() {
                r.send(Msg::Note(show(&p)));
                r.send(Msg::Picture(lockscreen::picture()));
            }
        });
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Picture(p) => self.picture = p,
                Msg::Note(n) => note = n,
            }
        }
        note
    }
}

impl Source for LockPage {
    fn refresh(&mut self) {
        self.worker
            .run(|r| r.send(Msg::Picture(lockscreen::picture())));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let spotlight = ownpage::LOCK_SPOTLIGHT.on();
        let name = match &self.picture {
            _ if self.worker.busy() => "A moment\u{2026}".into(),
            Some(p) => p
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into()),
            None => "Windows doesn't say which".into(),
        };
        let mut what = vec![button("Choose\u{2026}", CHOOSE)];
        if wallpaper_file().is_some() {
            what.push(button("As the wallpaper", WALLPAPER));
        }
        let look = vec![
            Row::new('\u{E91B}', "Picture", name).with(what),
            Row::new(
                '\u{E793}',
                "Another picture every day",
                "From Microsoft (Windows spotlight), in place of your own",
            )
            .switched(spotlight, SPOTLIGHT),
            Row::new('\u{E82F}', "Tips and fun facts", "On the picture")
                .switched(ownpage::LOCK_TIPS.on(), TIPS),
            Row::new(
                '\u{EA8F}',
                "Notifications",
                "Whoever passes by can read them",
            )
            .switched(ownpage::LOCK_NOTES.on(), NOTES),
            Row::new('\u{E9CA}', "Widgets", "The weather and the like")
                .switched(ownpage::LOCK_WIDGETS.on(), WIDGETS),
        ];
        let locking = vec![
            Row::new(
                '\u{E72E}',
                "Lock the PC now",
                "Windows and L does it anywhere",
            )
            .with(vec![button("Lock", LOCK)]),
            Row::new(
                '\u{E708}',
                "When nobody uses it",
                "The screen saver can ask for the password",
            )
            .with(vec![button("Screen saver", SAVER)]),
            Row::new('\u{E945}', "Turn the screen off", "And sleep")
                .with(vec![button("Power", POWER)]),
            Row::new(
                '\u{E77B}',
                "Passwords and signing in",
                "Whether the password is asked for after sleep",
            )
            .with(vec![button("Account", ACCOUNT)]),
        ];
        vec![
            Group::new("What it shows", look).about(
                "The sign-in screen has the same picture. A slide show on it, and the app that \
                 shows its status, can only be set up by Windows itself.",
            ),
            Group::new("Locking", locking),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let note = |r: crow_win32::Result<()>| {
            let e = r.err()?;
            Some((format!("Not changed: {}", e.message()), true))
        };
        match id {
            CHOOSE => {
                let picker = Picker {
                    what: Pick::File,
                    title: "A picture for the lock screen".into(),
                    start: self.picture.clone(),
                    filters: vec![("Pictures".into(), "*.jpg;*.jpeg;*.png;*.bmp".into())],
                    ..Default::default()
                };
                self.change(move || {
                    let chosen = filesapp::pick(&picker).ok()?;
                    Some(chosen.first()?.to_string_lossy().into_owned())
                });
                None
            }
            WALLPAPER => {
                self.change(wallpaper_file);
                None
            }
            SPOTLIGHT => note(ownpage::LOCK_SPOTLIGHT.flip()),
            TIPS => {
                let on = u32::from(!ownpage::LOCK_TIPS.on());
                note(
                    ownpage::LOCK_TIPS
                        .set(on)
                        .and_then(|()| ownpage::LOCK_TIPS_2.set(on)),
                )
            }
            NOTES => note(ownpage::LOCK_NOTES.flip()),
            WIDGETS => note(ownpage::LOCK_WIDGETS.flip()),
            LOCK => note(session::lock()),
            SAVER => {
                crate::go(win, crate::SEC_SAVER);
                None
            }
            POWER => {
                crate::go(win, crate::SEC_POWER);
                None
            }
            ACCOUNT => {
                crate::go(win, crate::SEC_ACCOUNT);
                None
            }
            _ => None,
        }
    }
}
