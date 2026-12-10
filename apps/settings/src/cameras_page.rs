//! Settings > Cameras & USB: the cameras that are connected and who may use them, what is
//! wrong with USB devices, and whether Windows says so.

use crow_win32::devices::{self, Device, State};
use crow_win32::{Win, filesapp, ownpage, shell};

use crate::page::{Group, Note, Row, Source, Tone, Worker, button};

const WHO: usize = 1;
const MANAGE: usize = 2;
const ERRORS: usize = 3;
const CHARGER: usize = 4;
const AUTOPLAY: usize = 5;
const POWER: usize = 6;

type Read = Result<Vec<Device>, String>;

pub struct CamerasPage {
    worker: Worker<Read>,
    read: Option<Read>,
}

impl CamerasPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            worker: Worker::new(win),
            read: None,
        };
        p.refresh();
        p
    }
}

fn is_camera(d: &Device) -> bool {
    // "Image" is of scanners too; their page is "Devices & printers".
    let name = d.name.to_lowercase();
    d.class.key.eq_ignore_ascii_case("Camera")
        || (d.class.key.eq_ignore_ascii_case("Image")
            && ["cam", "video"].iter().any(|w| name.contains(w)))
}

fn state(d: &Device) -> (String, Tone) {
    match d.state {
        State::Working | State::Idle => ("Ready".into(), Tone::Plain),
        State::Disabled => ("Turned off".into(), Tone::Warning),
        State::Absent => ("Not connected".into(), Tone::Plain),
        State::Problem(code) => (devices::problem_text(code).0.into(), Tone::Danger),
    }
}

impl Source for CamerasPage {
    fn refresh(&mut self) {
        self.worker
            .run(|r| r.send(devices::list(false).map_err(|e| e.message())));
    }

    fn woke(&mut self) -> Note {
        if let Some(r) = self.worker.take().pop() {
            self.read = Some(r);
        }
        None
    }

    fn groups(&mut self) -> Vec<Group> {
        self.woke();
        let manage = || vec![button("Open in Manage", MANAGE)];
        let mut cameras = Vec::new();
        let mut usb = Vec::new();
        match &self.read {
            None => cameras.push(Row::new('\u{E722}', "Looking\u{2026}", "")),
            Some(Err(e)) => cameras.push(
                Row::new('\u{E722}', "The devices can't be read", e.clone()).tone(Tone::Danger),
            ),
            Some(Ok(all)) => {
                for d in all.iter().filter(|d| is_camera(d)) {
                    let (text, tone) = state(d);
                    cameras.push(
                        Row::new('\u{E722}', &d.name, text)
                            .tone(tone)
                            .with(manage()),
                    );
                }
                if cameras.is_empty() {
                    cameras.push(Row::new(
                        '\u{E722}',
                        "No camera is connected",
                        "It shows up here when it is plugged in",
                    ));
                }
                let wrong = all.iter().filter(|d| {
                    let id = d.id.to_ascii_uppercase();
                    id.starts_with("USB") && matches!(d.state, State::Problem(_))
                });
                for d in wrong {
                    let (text, tone) = state(d);
                    usb.push(
                        Row::new('\u{E88E}', &d.name, text)
                            .tone(tone)
                            .with(manage()),
                    );
                }
                if usb.is_empty() {
                    usb.push(
                        Row::new(
                            '\u{E88E}',
                            "USB devices",
                            "Nothing is wrong with those connected",
                        )
                        .with(manage()),
                    );
                }
            }
        }
        cameras.push(
            Row::new(
                '\u{E72E}',
                "Who may use the camera",
                "Which apps, and which did last",
            )
            .with(vec![button("App permissions", WHO)]),
        );
        usb.extend([
            Row::new(
                '\u{E7BA}',
                "Say when a USB device has trouble",
                "When it can't be connected, or isn't known",
            )
            .switched(ownpage::USB_ERRORS.on(), ERRORS),
            Row::new(
                '\u{E83E}',
                "Say when a charger is weak",
                "When a phone or this PC charges slowly over USB",
            )
            .switched(ownpage::USB_CHARGER.on(), CHARGER),
            Row::new(
                '\u{E945}',
                "USB sleep",
                "Devices rest when nobody uses them",
            )
            .with(vec![button("Power", POWER)]),
            Row::new(
                '\u{E88E}',
                "AutoPlay",
                "What happens when a drive is plugged in",
            )
            .with(vec![button("AutoPlay", AUTOPLAY)]),
        ]);
        vec![
            Group::new("Cameras", cameras)
                .about("How bright a picture is, and the like, is set in the app that shows it."),
            Group::new("USB", usb),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let note = |r: crow_win32::Result<()>| {
            let e = r.err()?;
            Some((format!("It didn't work: {}", e.message()), true))
        };
        match id {
            WHO => crate::go(win, crate::SEC_PERMISSIONS),
            MANAGE => {
                let Some(exe) = filesapp::companion("crowshell-manage.exe") else {
                    return Some(("Manage is not next to Settings.".into(), true));
                };
                return note(shell::run(&exe.to_string_lossy(), "devices"));
            }
            ERRORS => return note(ownpage::USB_ERRORS.flip()),
            CHARGER => return note(ownpage::USB_CHARGER.flip()),
            AUTOPLAY => crate::go(win, crate::SEC_AUTOPLAY),
            POWER => crate::go(win, crate::SEC_POWER),
            _ => {}
        }
        None
    }
}
