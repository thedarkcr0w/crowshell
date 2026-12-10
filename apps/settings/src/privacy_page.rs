//! Settings > Privacy & security: what guards this PC and a quick scan with Windows'
//! antivirus, what Windows may learn about the user, and what it keeps of them.

use std::path::PathBuf;

use crow_win32::privacy::{self, Guard, Health, May};
use crow_win32::{Win, elevated};

use crate::page::{Group, Note, Row, Source, Tone, Worker, button};

const SCAN: usize = 1;
const DEFINITIONS: usize = 2;
const FIREWALL: usize = 3;
const PROMPTS: usize = 4;
const BACKGROUND: usize = 5;
const RECENT: usize = 6;
const MAY: usize = 100;

pub struct PrivacyPage {
    worker: Worker<Note>,
    /// What the antivirus does.
    doing: Option<&'static str>,
    armed: crate::page::Armed,
}

/// Windows' antivirus, where it is.
/// <https://learn.microsoft.com/en-us/defender-endpoint/command-line-arguments-microsoft-defender-antivirus>
fn defender() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("ProgramFiles")?).join(r"Windows Defender\MpCmdRun.exe");
    p.is_file().then_some(p)
}

/// The folder of shortcuts to what was opened lately.
fn recent() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("APPDATA")?).join(r"Microsoft\Windows\Recent");
    p.is_dir().then_some(p)
}

/// Deletes the shortcuts, and says how many there were.
fn forget_recent() -> Note {
    let mut n = 0;
    for e in std::fs::read_dir(recent()?).ok()?.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
            && std::fs::remove_file(&p).is_ok()
        {
            n += 1;
        }
    }
    Some((format!("{n} were forgotten"), false))
}

impl PrivacyPage {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            worker: Worker::new(win),
            doing: None,
            armed: Default::default(),
        }
    }

    fn antivirus(&mut self, doing: &'static str, args: &'static str) {
        let Some(exe) = defender() else { return };
        self.doing = Some(doing);
        self.worker.then(move |r| {
            let scan = args.contains("-Scan");
            let done = elevated::quietly(&exe.to_string_lossy(), args);
            r.send(Some(match (done, scan) {
                (Ok(0), true) => ("The scan found nothing".into(), false),
                (Ok(0), false) => ("The antivirus is up to date".into(), false),
                (Ok(2), true) => (
                    "The scan found something, or was stopped: see Windows' antivirus".into(),
                    true,
                ),
                (Ok(n), _) => (format!("It didn't work (error {n})"), true),
                (Err(e), _) => (format!("It didn't work: {}", e.message()), true),
            }));
        });
    }
}

fn health(g: Guard) -> (&'static str, Tone) {
    match privacy::health(g) {
        Ok(Health::Good) => ("On and up to date", Tone::Good),
        Ok(Health::Poor) => ("Off, or out of date", Tone::Danger),
        Ok(Health::Snoozed) => ("Off for a while", Tone::Warning),
        Ok(Health::NotWatched) => ("Windows doesn't watch over it", Tone::Warning),
        Err(_) => (
            "Security Center doesn't run, so this isn't known",
            Tone::Warning,
        ),
    }
}

const ABOUT: [(May, char, &str, &str); 6] = [
    (
        May::AdvertisingId,
        '\u{E789}',
        "Advertising ID",
        "Apps may know you by one to choose advertising",
    ),
    (
        May::Languages,
        '\u{F2B7}',
        "Languages",
        "Websites may know which languages you read",
    ),
    (
        May::AppLaunches,
        '\u{E81C}',
        "App starts",
        "Windows notes which apps you start, for its Start menu and search",
    ),
    (
        May::OnlineSpeech,
        '\u{E720}',
        "Speech",
        "What you say to apps is sent to Microsoft to be understood",
    ),
    (
        May::Typing,
        '\u{E765}',
        "Typing and writing",
        "Windows learns your words from what you type and write",
    ),
    (
        May::Feedback,
        '\u{ED15}',
        "Feedback",
        "Windows may ask what you think of it",
    ),
];

impl Source for PrivacyPage {
    fn woke(&mut self) -> Note {
        let note = self.worker.take().pop()?;
        self.doing = None;
        note
    }

    fn groups(&mut self) -> Vec<Group> {
        let (text, tone) = match self.doing {
            Some(d) => (d, Tone::Warning),
            None => health(Guard::Antivirus),
        };
        let mut antivirus = Row::new('\u{EA18}', "Antivirus", text).tone(tone);
        if self.doing.is_none() && defender().is_some() {
            antivirus = antivirus.with(vec![
                button("Update", DEFINITIONS),
                button("Quick scan", SCAN),
            ]);
        }
        let (text, tone) = health(Guard::Firewall);
        let firewall = Row::new('\u{E72E}', "Firewall", text.replace(" and up to date", ""))
            .tone(tone)
            .with(vec![button("Rules", FIREWALL)]);
        let (text, tone) = health(Guard::Prompts);
        let prompts = Row::new(
            '\u{E7EF}',
            "Asking before a program changes Windows",
            text.replace(" and up to date", ""),
        )
        .tone(tone)
        .with(vec![button("How often", PROMPTS)]);
        let may = ABOUT
            .into_iter()
            .enumerate()
            .map(|(i, (m, glyph, title, sub))| {
                Row::new(glyph, title, sub).switched(m.allowed(), MAY + i)
            })
            .collect();
        let reports = Row::new(
            '\u{E9D9}',
            "Reports to Microsoft",
            "The services that send them, and others, on the Background page",
        );
        let recent = Row::new(
            '\u{E823}',
            "Files opened lately",
            "What Files shows under Recent",
        );
        vec![
            Group::new("Security", vec![antivirus, firewall, prompts]),
            Group::new("What Windows may learn", may),
            Group::new(
                "More",
                vec![
                    reports.with(vec![button("Background", BACKGROUND)]),
                    recent.with(vec![self.armed.button("Forget", RECENT)]),
                ],
            )
            .about(
                "Which apps may use the camera, the microphone and the location is decided in \
                 Windows' own Settings, which runs only with Explorer.",
            ),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let open = |r: crow_win32::Result<()>| {
            let e = r.err()?;
            Some((format!("Can't open it: {}", e.message()), true))
        };
        match id {
            SCAN => self.antivirus(
                "Scanning\u{2026} It can take some minutes",
                "-Scan -ScanType 1",
            ),
            DEFINITIONS => self.antivirus("Updating\u{2026}", "-SignatureUpdate"),
            FIREWALL => return open(crow_win32::shell::open("wf.msc")),
            PROMPTS => {
                let exe = elevated::system32("UserAccountControlSettings.exe");
                return open(crow_win32::shell::run(&exe, ""));
            }
            BACKGROUND => crate::go(win, crate::SEC_BACKGROUND),
            RECENT => {
                if self.armed.click(id, win) {
                    return forget_recent();
                }
            }
            _ => {
                let m = ABOUT.get(id.checked_sub(MAY)?)?.0;
                let e = m.allow(!m.allowed()).err()?;
                return Some((format!("Not changed: {}", e.message()), true));
            }
        }
        None
    }
}
