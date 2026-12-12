//! Settings > Privacy & security: what guards this PC, what is wrong first; how Windows asks
//! before programs change it; what Windows may learn about the user, and what it keeps of them.

use std::path::PathBuf;

use crow_win32::bitlocker::{self, Protection};
use crow_win32::defender::{self, Scan, Scanned};
use crow_win32::hw::firmware::{self, Firmware};
use crow_win32::ownpage;
use crow_win32::privacy::{self, Guard, Health, May};
use crow_win32::safety::{self, Asks, Isolation, Reports};
use crow_win32::updates::{self, Outcome};
use crow_win32::{Win, account, elevated, people};

use crate::owned::{self, Switch, switch};
use crate::page::{Button, Group, Note, Row, Source, Tone, Worker, button};
use crate::when;

const SCAN: usize = 1;
const DEFINITIONS: usize = 2;
const PROMPTS: usize = 4;
const BACKGROUND: usize = 5;
const RECENT: usize = 6;
const ANTIVIRUS: usize = 7;
const FIREWALL: usize = 8;
const UPDATES: usize = 9;
const ENCRYPTION: usize = 10;
const PERMISSIONS: usize = 11;
const DEVICES: usize = 12;
const MAY: usize = 100;
/// [`SUGGEST`], then [`BETWEEN`].
const OWN: usize = 200;

/// What Windows may suggest and ask.
const SUGGEST: [Switch; 7] = [
    switch(
        ownpage::TAILORED,
        '\u{E789}',
        "Advertising by what you do",
        "Tips and offers that go by the reports Windows sends",
    ),
    switch(
        ownpage::TYPING_HELP,
        '\u{E765}',
        "Help Microsoft with typing",
        "Some of what you type and write is sent, without your name",
    ),
    switch(
        ownpage::TIPS,
        '\u{E82F}',
        "Tips as you use Windows",
        "As notifications",
    ),
    switch(
        ownpage::WELCOME,
        '\u{E734}',
        "What is new after an update",
        "Windows' welcome, when you sign in",
    ),
    switch(
        ownpage::FINISH_SETUP,
        '\u{E90F}',
        "Finish setting up this PC",
        "A full screen of Microsoft's services, now and then",
    ),
    switch(
        ownpage::SILENT_APPS,
        '\u{E71D}',
        "Apps installed unasked",
        "Windows may add apps of others from the Store",
    ),
    switch(
        ownpage::ACCOUNT_NOTES,
        '\u{E77B}',
        "Notes about your account",
        "In Windows' own Start menu and Settings",
    ),
];

/// What goes on between the user's devices.
const BETWEEN: [Switch; 3] = [
    switch(
        ownpage::SHARE_APPS,
        '\u{E8EA}',
        "Apps on your other devices",
        "They may open apps here and send them messages",
    ),
    switch(
        ownpage::RESUME,
        '\u{E81C}',
        "Go on where you were on the phone",
        "Windows offers what was open there",
    ),
    switch(
        ownpage::NEARBY,
        '\u{E72D}',
        "Nearby sharing",
        "Your other devices may send files here; Windows' share window needs Explorer",
    ),
];

/// What takes its time to find out.
#[derive(Clone, Default)]
struct Slow {
    firmware: Firmware,
    isolation: Option<Isolation>,
    /// Windows' own drive.
    drive: Option<Protection>,
    /// When the last update of Windows' was installed.
    updated: Option<u64>,
    /// Nobody asks before programs change this PC: it is Windows' own Administrator.
    the_administrator: bool,
    /// The user has a Microsoft account.
    online: bool,
    reports: Option<Reports>,
    copies: Option<bool>,
}

enum Msg {
    Slow(Box<Slow>),
    Note(Note),
}

pub struct PrivacyPage {
    worker: Worker<Msg>,
    slow: Option<Box<Slow>>,
    /// What the antivirus does.
    doing: Option<&'static str>,
    armed: crate::page::Armed,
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

/// When Windows itself was updated last: what the antivirus knows comes every day.
fn updated() -> Option<u64> {
    let all = updates::installed().unwrap_or_default();
    let newest = all.iter().filter_map(|u| installed_on(&u.date)).max();
    newest.or_else(|| {
        let all = updates::history(60).ok()?;
        all.iter()
            .filter(|p| p.outcome == Outcome::Succeeded && of_windows(&p.title))
            .find_map(|p| p.date)
    })
}

/// "6/17/2026", as Windows writes the day of an update whatever the language.
fn installed_on(date: &str) -> Option<u64> {
    let mut n = date.split('/').map(|p| p.parse::<u16>().ok());
    let (m, d, y) = (n.next()??, n.next()??, n.next()??);
    crow_win32::clock::file_time_at((y, m, d), (0, 0, 0))
}

/// Whether what was installed is an update of Windows itself: not of its antivirus, which come
/// every day, and no app of the Store ("9NRZT3Q9R3DL-Microsoft.WindowsAppRuntime.2").
fn of_windows(title: &str) -> bool {
    const OTHERS: [&str; 5] = [
        "Defender",
        "Security Intelligence",
        "Windows Security platform",
        "KB2267602",
        "KB890830",
    ];
    crate::update_page::of_store(title).is_none() && !OTHERS.iter().any(|w| title.contains(w))
}

fn read() -> Msg {
    let drive = std::env::var("SystemDrive").ok();
    let letter = drive.and_then(|d| d.chars().next()).unwrap_or('C');
    let me = account::list().into_iter().next();
    Msg::Slow(Box::new(Slow {
        firmware: firmware::read(),
        isolation: safety::isolation().ok(),
        drive: bitlocker::protection(letter),
        updated: updated(),
        the_administrator: people::is_the_administrator(),
        online: me.is_some_and(|a| a.online.is_some()),
        reports: safety::reports(),
        copies: safety::copies_travel(),
    }))
}

impl PrivacyPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            worker: Worker::new(win),
            slow: None,
            doing: None,
            armed: Default::default(),
        };
        p.refresh();
        p
    }

    fn antivirus(&mut self, doing: &'static str, f: fn() -> Note) {
        self.doing = Some(doing);
        self.worker.then(move |r| r.send(Msg::Note(f())));
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Slow(s) => self.slow = Some(s),
                Msg::Note(n) => {
                    self.doing = None;
                    note = n;
                }
            }
        }
        note
    }

    /// Everything that guards this PC.
    fn guards(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut add = |glyph, title: &str, (text, tone): (String, Tone), buttons: Vec<Button>| {
            rows.push(Row::new(glyph, title, text).tone(tone).with(buttons));
        };
        let on = |g: Guard| {
            let (text, tone) = health(g);
            (text.replace(" and up to date", ""), tone)
        };
        let mut buttons = vec![button("Open", ANTIVIRUS)];
        if self.doing.is_none() && defender::tool().is_some() {
            buttons.insert(0, button("Quick scan", SCAN));
            buttons.insert(0, button("Update", DEFINITIONS));
        }
        let (text, tone) = match self.doing {
            Some(d) => (d, Tone::Warning),
            None => health(Guard::Antivirus),
        };
        add('\u{EA18}', "Antivirus", (text.into(), tone), buttons);
        let firewall = vec![button("Open", FIREWALL)];
        add('\u{E72E}', "Firewall", on(Guard::Firewall), firewall);
        let asks = asking(
            safety::asks(),
            self.slow.as_ref().is_some_and(|s| s.the_administrator),
        );
        let prompts = vec![button("How often", PROMPTS)];
        add(
            '\u{E7EF}',
            "Asking before a program changes Windows",
            asks,
            prompts,
        );
        if let Some(s) = &self.slow {
            add(
                '\u{E895}',
                "Windows' updates",
                updating(s.updated),
                vec![button("Open", UPDATES)],
            );
            add(
                '\u{EDA2}',
                "Encryption of Windows' drive",
                encrypted(s.drive),
                vec![button("Open", ENCRYPTION)],
            );
            add(
                '\u{E777}',
                "Secure Boot",
                match s.firmware.secure_boot {
                    Some(true) => (
                        "On: nothing starts before Windows that isn't known".into(),
                        Tone::Good,
                    ),
                    Some(false) => (
                        "Off: harmful programs could start before Windows".into(),
                        Tone::Warning,
                    ),
                    None => ("This PC's firmware doesn't have it".into(), Tone::Warning),
                },
                Vec::new(),
            );
            add(
                '\u{E950}',
                "Security chip (TPM)",
                match s.firmware.tpm {
                    Some(v) => (format!("Version {v}"), Tone::Good),
                    None => ("None was found, or it is off".into(), Tone::Warning),
                },
                Vec::new(),
            );
            add(
                '\u{E964}',
                "Core isolation (memory integrity)",
                match s.isolation {
                    Some(Isolation { memory: true, .. }) => (
                        "On: harmful drivers can't change Windows".into(),
                        Tone::Good,
                    ),
                    Some(Isolation {
                        memory_wanted: true,
                        ..
                    }) => (
                        "Set to be on, but it doesn't run: a driver, or the firmware, is in its way"
                            .into(),
                        Tone::Warning,
                    ),
                    Some(_) => ("Off".into(), Tone::Warning),
                    None => ("Windows doesn't say".into(), Tone::Plain),
                },
                Vec::new(),
            );
        } else {
            add(
                '\u{E946}',
                "More",
                ("Reading\u{2026}".into(), Tone::Plain),
                Vec::new(),
            );
        }
        let exploit = safety::exploit();
        add(
            '\u{E7BA}',
            "Protection against attacks on programs",
            match (exploit.off.is_empty(), exploit.more.is_empty()) {
                (true, true) => ("On, as Windows sets it".into(), Tone::Good),
                (true, false) => (
                    format!("On, and more: {}", exploit.more.join(", ")),
                    Tone::Good,
                ),
                (false, _) => (
                    format!("Turned off: {}", exploit.off.join(", ")),
                    Tone::Danger,
                ),
            },
            Vec::new(),
        );
        add(
            '\u{E896}',
            "Checking programs from the internet (SmartScreen)",
            match safety::checks_downloads() {
                Some(true) => ("On".into(), Tone::Good),
                Some(false) => ("Off".into(), Tone::Danger),
                None => (
                    "Windows doesn't say: it is on unless it was turned off".into(),
                    Tone::Plain,
                ),
            },
            Vec::new(),
        );
        rows.sort_by_key(|r| match r.tone {
            Tone::Danger => 0,
            Tone::Warning => 1,
            Tone::Plain => 2,
            Tone::Good => 3,
        });
        rows
    }

    fn reports(&self) -> Vec<Row> {
        let slow = self.slow.as_deref();
        let sent = match slow.and_then(|s| s.reports) {
            Some(Reports::Security) => "Only what keeps Windows secure",
            Some(Reports::Required) => {
                "Only what Microsoft says it needs: what this PC is, and whether it works"
            }
            Some(Reports::Optional) => "All: also which apps and websites you use, and how",
            None => "Windows doesn't say how much",
        };
        let mut rows = vec![
            Row::new('\u{E9D9}', "Reports to Microsoft", sent)
                .detail("The services that send them, and others, are on the Background page")
                .with(vec![button("Background", BACKGROUND)]),
            Row::new(
                '\u{E81C}',
                "Activity history",
                match safety::activity_forbidden() {
                    true => "Not kept: a policy of this PC forbids it",
                    false => "Which apps and files you used is noted on this PC, and not sent",
                },
            )
            .detail("Only a policy of the whole PC stops it: Windows has no other way"),
        ];
        rows.push(
            Row::new(
                '\u{E77F}',
                "What you copy, on your other devices",
                match slow.and_then(|s| s.copies) {
                    Some(true) => "Sent to them by way of Microsoft",
                    Some(false) => "Stays on this PC",
                    None => "Windows doesn't say: without Explorer it isn't sent",
                },
            )
            .detail("CrowShell's clipboard history (Win+V) never leaves this PC"),
        );
        if slow.is_some_and(|s| s.online) {
            rows.push(
                Row::new(
                    '\u{E707}',
                    "Find my device",
                    "Where this PC was last, for your Microsoft account",
                )
                .detail("Turned on and off at account.microsoft.com")
                .with(vec![button("Open the website", DEVICES)]),
            );
        }
        rows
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

/// The steps of Windows 7's slider, from the top, and what each means.
const STEPS: [(Asks, &str); 4] = [
    (
        Asks::Always,
        "Always: also when you change Windows' settings yourself",
    ),
    (
        Asks::Programs,
        "When programs change something, with the screen dimmed   \u{B7}   Windows' choice",
    ),
    (
        Asks::ProgramsUndimmed,
        "When programs change something, without dimming: another program could press Yes",
    ),
    (
        Asks::Never,
        "Never: every program you start can change all of Windows without your knowing",
    ),
];

fn asking(a: Asks, the_administrator: bool) -> (String, Tone) {
    match a {
        Asks::Off => ("Off: programs can change everything".into(), Tone::Danger),
        Asks::Never => ("Never asks".into(), Tone::Danger),
        _ if the_administrator => (
            "Doesn't ask you: you are signed in as Windows' own Administrator".into(),
            Tone::Warning,
        ),
        Asks::ProgramsUndimmed => ("On, but the screen isn't dimmed".into(), Tone::Warning),
        Asks::Always | Asks::Programs => ("On".into(), Tone::Good),
    }
}

fn updating(last: Option<u64>) -> (String, Tone) {
    let Some(t) = last else {
        return (
            "Windows doesn't say when it was updated".into(),
            Tone::Plain,
        );
    };
    match when::days_since(t) {
        0..45 => (format!("Updated last on {}", when::date(t)), Tone::Good),
        n => (
            format!("Not updated for {n} days: holes found since are open"),
            Tone::Danger,
        ),
    }
}

fn encrypted(p: Option<Protection>) -> (String, Tone) {
    let (text, tone) = match p {
        Some(Protection::On) => ("On", Tone::Good),
        // For a PC that stays at home it is no fault.
        Some(Protection::Off) => ("Off: whoever takes the drive can read it", Tone::Plain),
        Some(Protection::Encrypting) => ("It is being encrypted", Tone::Plain),
        Some(Protection::Decrypting) => ("It is being decrypted", Tone::Warning),
        Some(_) => ("Encrypted, but open to everybody for now", Tone::Warning),
        None => ("Windows doesn't say", Tone::Plain),
    };
    (text.into(), tone)
}

const ABOUT: [(May, char, &str, &str); 8] = [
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
        May::Documents,
        '\u{E8A5}',
        "Files you open",
        "Windows keeps a list of them: Recent in Files, and each app's list on the dock",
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
    (
        May::Suggestions,
        '\u{E82F}',
        "Suggestions",
        "Windows' own Settings may suggest apps and services",
    ),
];

impl Source for PrivacyPage {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(read()));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn busy(&self) -> bool {
        self.doing.is_some()
    }

    fn groups(&mut self) -> Vec<Group> {
        let guards = self.guards();
        let wrong = guards
            .iter()
            .filter(|r| matches!(r.tone, Tone::Danger | Tone::Warning))
            .count();
        let about = match (wrong, self.slow.is_some()) {
            (_, false) => "",
            (0, _) => "Nothing needs your attention.",
            (1, _) => "One thing needs your attention; it is the first.",
            _ => "Some things need your attention; they are the first.",
        };
        let now = safety::asks();
        let steps = STEPS
            .iter()
            .map(|(step, text)| Row::pick(*text, *step == now, PROMPTS))
            .collect();
        let may = ABOUT
            .into_iter()
            .enumerate()
            .map(|(i, (m, glyph, title, sub))| {
                Row::new(glyph, title, sub).switched(m.allowed(), MAY + i)
            })
            .collect();
        let apps = Row::new(
            '\u{E8D7}',
            "What apps may use",
            "The camera, the microphone, the location and more",
        );
        let recent = Row::new(
            '\u{E823}',
            "Files opened lately",
            "What Files shows under Recent",
        );
        vec![
            Group::new("Security at a glance", guards).about(about),
            Group::new("When Windows asks before something changes it", steps)
                .about("A click opens Windows' window to change it (User Account Control)."),
            Group::new("What Windows may learn", may),
            Group::new("What Windows may suggest", owned::rows(&SUGGEST, OWN)),
            Group::new(
                "Between your devices",
                owned::rows(&BETWEEN, OWN + SUGGEST.len()),
            ),
            Group::new("What Windows sends", self.reports()),
            Group::new(
                "More",
                vec![
                    apps.with(vec![button("App permissions", PERMISSIONS)]),
                    recent.with(vec![self.armed.button("Forget", RECENT)]),
                ],
            ),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let open = |r: crow_win32::Result<()>| {
            let e = r.err()?;
            Some((format!("Can't open it: {}", e.message()), true))
        };
        match id {
            SCAN => self.antivirus("Scanning\u{2026} It can take some minutes", || {
                Some(match defender::scan(&Scan::Quick) {
                    Ok(Scanned::Clean) => ("The scan found nothing".into(), false),
                    Ok(Scanned::Trouble) => (
                        "The scan found something, or was stopped: see Virus protection".into(),
                        true,
                    ),
                    Err(e) => (e, true),
                })
            }),
            DEFINITIONS => self.antivirus("Updating\u{2026}", || {
                Some(match defender::update() {
                    Ok(()) => ("The antivirus is up to date".into(), false),
                    Err(e) => (e, true),
                })
            }),
            PROMPTS => {
                let exe = elevated::system32("UserAccountControlSettings.exe");
                return open(crow_win32::shell::run(&exe, ""));
            }
            DEVICES => {
                return open(crow_win32::shell::open(
                    "https://account.microsoft.com/devices",
                ));
            }
            BACKGROUND => crate::go(win, crate::SEC_BACKGROUND),
            ANTIVIRUS => crate::go(win, crate::SEC_DEFENDER),
            FIREWALL => crate::go(win, crate::SEC_FIREWALL),
            UPDATES => crate::go(win, crate::SEC_UPDATE),
            ENCRYPTION => crate::go(win, crate::SEC_ENCRYPTION),
            PERMISSIONS => crate::go(win, crate::SEC_PERMISSIONS),
            RECENT => {
                if self.armed.click(id, win) {
                    return forget_recent();
                }
            }
            OWN.. => {
                let i = id - OWN;
                return owned::click(&SUGGEST, i)
                    .or_else(|| owned::click(&BETWEEN, i - SUGGEST.len()))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_wrong() {
        assert_eq!(asking(Asks::Programs, false).1, Tone::Good);
        assert_eq!(asking(Asks::Programs, true).1, Tone::Warning);
        assert_eq!(asking(Asks::Never, true).1, Tone::Danger);
        assert_eq!(updating(None).1, Tone::Plain);
        assert_eq!(updating(Some(1)).1, Tone::Danger);
        assert_eq!(encrypted(Some(Protection::Waiting)).1, Tone::Warning);
        assert_eq!(encrypted(None).1, Tone::Plain);
    }

    #[test]
    fn knows_updates_of_windows() {
        for t in [
            "2026-12 Cumulative Update for Windows 11 Version 25H2 (KB5094126) (26200.8655)",
            "2026-06 .NET Framework 3.5 Security Update",
            "9NRZT3Q9R3DLX-Made up",
        ] {
            assert!(of_windows(t), "{t}");
        }
        for t in [
            "9NRZT3Q9R3DL-Microsoft.WindowsAppRuntime.2",
            "Security Intelligence Update for Microsoft Defender Antivirus - KB2267602",
            "Update for Windows Security platform - KB5007651 (Version 10.0.29680.1000)",
        ] {
            assert!(!of_windows(t), "{t}");
        }
        assert!(installed_on("6/17/2026") > installed_on("6/16/2026"));
        assert!(installed_on("6/16/2026").is_some());
        for t in ["", "soon", "6/17", "17.6.2026", "77/17/2026"] {
            assert_eq!(installed_on(t), None, "{t}");
        }
    }
}
