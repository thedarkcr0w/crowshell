//! Settings > Drive encryption: which drives BitLocker protects (anybody may know), and
//! turning it on and off, opening a locked drive and saving its recovery key, which an
//! administrator does. Nothing is encrypted before its recovery key is saved somewhere else.

use std::path::{Path, PathBuf};

use crow_win32::bitlocker::{self, Drive, Of, Protection};
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::{Win, elevated, files};

use crate::errands;
use crate::page::{Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, button, primary};

const ALL: usize = 1;
const CANCEL: usize = 2;
const GO: usize = 3;
const PASSWORD: usize = 4;
const AGAIN: usize = 5;
/// Drive `i`, times ten, and what is done to it.
const DRIVE: usize = 100;
const ON: usize = 0;
const OFF: usize = 1;
const SUSPEND: usize = 2;
const RESUME: usize = 3;
const KEY: usize = 4;
const UNLOCK: usize = 5;
const PAUSE: usize = 6;
const CONTINUE: usize = 7;

/// A drive as everybody may see it.
#[derive(Clone, Debug)]
struct Seen {
    letter: char,
    label: String,
    protection: Option<Protection>,
    /// What an administrator knows besides.
    more: Option<Drive>,
}

/// What is being done to a drive.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Doing {
    Nothing,
    /// Its recovery key is in the file; next it is encrypted.
    Ready(char, PathBuf),
    /// Its password is typed.
    Unlocking(char),
}

enum Msg {
    Seen(Vec<Seen>),
    Known(Vec<Drive>),
    Ready(char, PathBuf),
    Note(Note),
}

pub struct EncryptionPage {
    drives: Option<Vec<Seen>>,
    worker: Worker<Msg>,
    armed: Armed,
    doing: Doing,
    form: Form<2>,
    /// The worker does something.
    busy: bool,
}

fn seen() -> Vec<Seen> {
    files::drives()
        .into_iter()
        .filter_map(|d| {
            let letter = d.root.chars().next()?;
            let protection = bitlocker::protection(letter);
            // Drives of other PCs and disc drives can't be encrypted.
            (protection.is_some() || files::is_on_fixed_drive(&d.root)).then(|| Seen {
                letter,
                protection,
                label: match d.label.is_empty() {
                    true => format!("{letter}:"),
                    false => format!("{} ({letter}:)", d.label),
                },
                more: None,
            })
        })
        .collect()
}

fn known() -> Result<Msg, Note> {
    let v = errands::ask(&["drive", "list"]).map_err(|e| Some(e.note()))?;
    Ok(Msg::Known(
        v.iter().filter_map(|s| Drive::unpack(s)).collect(),
    ))
}

fn text(s: &Seen) -> (String, Tone) {
    let Some(p) = s.more.as_ref().map(|d| d.protection).or(s.protection) else {
        return ("Windows doesn't say".into(), Tone::Plain);
    };
    let percent = s.more.as_ref().map_or(String::new(), |d| {
        let paused = if d.paused { ", stopped for now" } else { "" };
        format!(": {} %{paused}", d.percent)
    });
    match p {
        Protection::On => {
            let how = s.more.as_ref().and_then(Drive::method);
            let how = how.map_or(String::new(), |m| format!(" ({m})"));
            (format!("Encrypted{how}"), Tone::Good)
        }
        Protection::Off if s.more.as_ref().is_some_and(|d| d.after_restart) => (
            "Is encrypted after the PC was restarted".into(),
            Tone::Warning,
        ),
        Protection::Off => (
            "Not encrypted: whoever has the drive can read it".into(),
            Tone::Plain,
        ),
        Protection::Encrypting => (format!("Being encrypted{percent}"), Tone::Warning),
        Protection::Decrypting => (format!("Being decrypted{percent}"), Tone::Warning),
        Protection::Suspended => (
            "Encrypted, but open: whoever has the drive can read it".into(),
            Tone::Danger,
        ),
        Protection::Locked => ("Locked".into(), Tone::Warning),
        Protection::Waiting => (
            "Encrypted, but open until its recovery key is saved".into(),
            Tone::Danger,
        ),
    }
}

impl EncryptionPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            drives: None,
            worker: Worker::new(win),
            armed: Armed::default(),
            doing: Doing::Nothing,
            form: Form::default(),
            busy: false,
        };
        p.refresh();
        p
    }

    /// For snapshots: made-up drives.
    pub fn demo(&mut self) {
        self.worker.take();
        let drive = |letter, label: &str, p| Seen {
            letter,
            label: label.into(),
            protection: Some(p),
            more: None,
        };
        self.drives = Some(vec![
            drive('C', "Windows (C:)", Protection::On),
            drive('D', "Data (D:)", Protection::Off),
            drive('E', "Stick (E:)", Protection::Locked),
            drive('F', "Old (F:)", Protection::Suspended),
        ]);
        self.doing = Doing::Ready('D', r"E:\BitLocker recovery key D.txt".into());
        self.form.focus = Some(0);
    }

    fn drives(&self) -> &[Seen] {
        self.drives.as_deref().unwrap_or_default()
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Seen(mut v) => {
                    // What an administrator told stays until they are asked again.
                    for d in &mut v {
                        let old = self.drives.iter().flatten();
                        d.more = old
                            .filter(|o| o.letter == d.letter && o.protection == d.protection)
                            .find_map(|o| o.more.clone());
                    }
                    self.drives = Some(v);
                }
                Msg::Known(v) => {
                    for d in self.drives.iter_mut().flatten() {
                        d.more = v.iter().find(|k| k.letter == d.letter).cloned();
                    }
                }
                Msg::Ready(letter, file) => {
                    self.doing = Doing::Ready(letter, file);
                    self.form.clear();
                }
                Msg::Note(n) => note = n,
            }
        }
        self.busy &= self.worker.busy();
        note
    }

    fn have_done(&mut self, words: &[&str], good: &'static str) {
        let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        self.busy = true;
        self.worker.then(move |r| {
            let mut all = vec!["drive"];
            all.extend(words.iter().map(String::as_str));
            let note = errands::have_done(&all, good);
            r.send(Msg::Seen(seen()));
            if elevated::already()
                && let Ok(m) = known()
            {
                r.send(m);
            }
            r.send(Msg::Note(note));
        });
    }

    /// Asks where the recovery key goes and has it saved there.
    fn save_key(&mut self, letter: char, then_on: bool) {
        self.busy = true;
        self.worker.then(move |r| {
            let picker = Picker {
                what: Pick::Save,
                title: "Save the recovery key on another drive".into(),
                filters: vec![("Text".into(), "*.txt".into())],
                name: bitlocker::key_file_name(letter),
                ..Default::default()
            };
            let Some(mut file) = filesapp::pick(&picker)
                .ok()
                .and_then(|v| v.into_iter().next())
            else {
                let none = match then_on {
                    true => "Without a saved recovery key the drive is not encrypted",
                    false => "Nothing was saved",
                };
                r.send(Msg::Note(Some((none.into(), false))));
                return;
            };
            if file.extension().is_none() {
                file.set_extension("txt");
            }
            if let Err(e) = bitlocker::good_place(letter, &file) {
                r.send(Msg::Note(Some((e.into(), true))));
                return;
            }
            let (l, f) = (letter.to_string(), file.to_string_lossy().into_owned());
            let note = errands::have_done(&["drive", "key", &l, &f], "The recovery key is saved");
            if then_on && note.as_ref().is_some_and(|n| !n.1) && is_file(&file) {
                r.send(Msg::Ready(letter, file));
            }
            r.send(Msg::Note(note));
        });
    }

    fn cancel(&mut self) {
        if let Doing::Ready(letter, _) = self.doing.clone() {
            // The key was made for nothing.
            self.have_done(
                &["forget-key", &letter.to_string()],
                "Nothing was encrypted",
            );
        }
        self.doing = Doing::Nothing;
        self.form.clear();
    }

    /// The button at the end of what is typed.
    fn go(&mut self, win: Option<Win>) -> Note {
        let bad = |m: &str| Some((m.to_string(), true));
        match self.doing.clone() {
            Doing::Nothing => {}
            Doing::Unlocking(letter) => {
                let secret = self.form.get(0).to_string();
                self.doing = Doing::Nothing;
                self.form.clear();
                let words = ["unlock", &letter.to_string(), &secret];
                self.have_done(&words, "The drive is open");
            }
            Doing::Ready(letter, file) => {
                let windows = self.is_windows(letter);
                let password = self.form.get(0).to_string();
                if !windows {
                    if password != self.form.get(1) {
                        return bad("The passwords are not the same");
                    }
                    if let Err(e) = bitlocker::good_password(&password) {
                        return bad(e);
                    }
                }
                let again = match win {
                    Some(w) => self.armed.click(GO, w),
                    None => false,
                };
                if !again {
                    return bad(match windows {
                        true => {
                            "If the PC can't open the drive by itself one day, only the saved \
                             key can. Click again to encrypt it after a restart."
                        }
                        false => {
                            "Without the password or the saved key nobody can read the drive any \
                             more, you neither. Click again to encrypt it."
                        }
                    });
                }
                self.doing = Doing::Nothing;
                self.form.clear();
                let file = file.to_string_lossy().into_owned();
                let words = ["on", &letter.to_string(), &password, &file];
                self.have_done(
                    &words,
                    match windows {
                        true => "Restart the PC: the drive is encrypted then",
                        false => "The drive is being encrypted",
                    },
                );
            }
        }
        None
    }

    /// Windows is on it: the TPM opens it, so it needs no password.
    fn is_windows(&self, letter: char) -> bool {
        let known = self.drives().iter().find(|d| d.letter == letter);
        match known.and_then(|d| d.more.as_ref()) {
            Some(d) => d.of == Of::Windows,
            None => std::env::var("SystemDrive").is_ok_and(|s| {
                s.chars()
                    .next()
                    .is_some_and(|c| c.eq_ignore_ascii_case(&letter))
            }),
        }
    }

    /// The rows under a drive that something is done to.
    fn doing_rows(&self, letter: char) -> Vec<Row> {
        let field = |i, hint| self.form.field(i, hint, PASSWORD + i, 240.0).secret();
        let end = |label: &str| {
            let go = match self.armed.is(GO) {
                true => self.armed.button(label, GO),
                false => primary(label, GO),
            };
            vec![button("Cancel", CANCEL), go]
        };
        match &self.doing {
            Doing::Unlocking(l) if *l == letter => vec![
                Row::new('\u{E785}', "Password or recovery key", "")
                    .field(field(0, "Password, or 48 digits"))
                    .with(end("Unlock")),
            ],
            Doing::Ready(l, file) if *l == letter => {
                let saved = Row::new(
                    '\u{E73E}',
                    "The recovery key is saved",
                    file.to_string_lossy(),
                );
                let mut rows = vec![saved.tone(Tone::Good)];
                if self.is_windows(letter) {
                    rows.push(
                        Row::new(
                            '\u{E72E}',
                            "The PC opens it by itself when it starts",
                            "With its security chip (TPM). It is encrypted after a restart.",
                        )
                        .with(end("Encrypt")),
                    );
                } else {
                    rows.push(
                        Row::new('\u{E8D7}', "A password for the drive", "")
                            .field(field(0, "8 letters at least")),
                    );
                    rows.push(
                        Row::new('\u{E8D7}', "The password again", "")
                            .field(field(1, "The same again"))
                            .with(end("Encrypt")),
                    );
                }
                rows
            }
            _ => Vec::new(),
        }
    }

    fn row(&self, i: usize, s: &Seen) -> Row {
        let (text, tone) = text(s);
        let id = DRIVE + i * 10;
        let mut buttons = Vec::new();
        let p = s.more.as_ref().map(|d| d.protection).or(s.protection);
        let key = button("Save its key", id + KEY);
        if !self.busy && self.doing == Doing::Nothing {
            match p {
                None => {}
                Some(Protection::Off) if s.more.as_ref().is_some_and(|d| d.after_restart) => {}
                Some(Protection::Off) => buttons.push(button("Turn on", id + ON)),
                Some(Protection::Locked) => buttons.push(primary("Unlock", id + UNLOCK)),
                Some(Protection::On) => {
                    buttons.push(key);
                    buttons.push(self.armed.button("Suspend", id + SUSPEND));
                    buttons.push(self.armed.button("Turn off", id + OFF));
                }
                Some(Protection::Suspended | Protection::Waiting) => {
                    buttons.push(key);
                    buttons.push(primary("Protect it", id + RESUME));
                    buttons.push(self.armed.button("Turn off", id + OFF));
                }
                Some(Protection::Encrypting | Protection::Decrypting) => {
                    buttons.push(key);
                    buttons.push(match s.more.as_ref().is_some_and(|d| d.paused) {
                        true => button("Go on", id + CONTINUE),
                        false => button("Stop for now", id + PAUSE),
                    });
                }
            }
        }
        let glyph = match p {
            Some(Protection::Locked) => '\u{E72E}',
            _ => '\u{EDA2}',
        };
        Row::new(glyph, &s.label, text).tone(tone).with(buttons)
    }
}

fn is_file(p: &Path) -> bool {
    p.is_file()
}

impl Source for EncryptionPage {
    fn refresh(&mut self) {
        self.worker.run(|r| {
            r.send(Msg::Seen(seen()));
            if elevated::already()
                && let Ok(m) = known()
            {
                r.send(m);
            }
        });
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn busy(&self) -> bool {
        self.busy || self.doing != Doing::Nothing
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let about = Group::default().about(
            "BitLocker encrypts a drive so that nobody can read it who takes it out of the PC, \
             or the whole PC with it. Its recovery key opens it when nothing else does: keep it \
             on a USB stick or on paper, not on this PC. Windows Home only opens such drives.",
        );
        let Some(all) = &self.drives else {
            let row = Row::new('\u{EDA2}', "Reading\u{2026}", "");
            return vec![about, Group::new("Drives", vec![row])];
        };
        let mut rows = Vec::new();
        for (i, s) in all.iter().enumerate() {
            rows.push(self.row(i, s));
            rows.extend(self.doing_rows(s.letter));
        }
        let title = match self.busy {
            true => "Drives: at work\u{2026}",
            false => "Drives",
        };
        let mut groups = vec![about, Group::new(title, rows)];
        if all.iter().all(|s| s.more.is_none()) {
            let row = Row::new(
                '\u{E7EF}',
                "More about them",
                "How far encrypting is, and how it is done: only an administrator may know",
            );
            groups.push(Group::new(
                "More",
                vec![row.with(vec![button("Show", ALL)])],
            ));
        }
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let warn = |m: &str| Some((m.to_string(), true));
        match id {
            ALL => {
                self.worker.then(|r| match known() {
                    Ok(Msg::Known(v)) if v.is_empty() => r.send(Msg::Note(Some((
                        "This Windows has no BitLocker".into(),
                        true,
                    )))),
                    Ok(m) => r.send(m),
                    Err(n) => r.send(Msg::Note(n)),
                });
                return None;
            }
            CANCEL => {
                self.cancel();
                return None;
            }
            GO => return self.go(Some(win)),
            PASSWORD | AGAIN => {
                self.form.focus = Some(id - PASSWORD);
                return None;
            }
            _ => {}
        }
        let at = id.checked_sub(DRIVE)?;
        let letter = self.drives().get(at / 10)?.letter;
        let l = letter.to_string();
        match at % 10 {
            ON => {
                self.save_key(letter, true);
                return Some((
                    "First its recovery key: choose where to save it, on another drive".into(),
                    false,
                ));
            }
            KEY => self.save_key(letter, false),
            UNLOCK => {
                self.form.clear();
                self.form.focus = Some(0);
                self.doing = Doing::Unlocking(letter);
            }
            OFF => {
                if !self.armed.click(id, win) {
                    return warn(
                        "Whoever has the drive can read everything on it then. Click again to \
                         decrypt it.",
                    );
                }
                self.have_done(&["off", &l], "The drive is being decrypted");
            }
            SUSPEND => {
                if !self.armed.click(id, win) {
                    return warn(match self.is_windows(letter) {
                        true => {
                            "Until the PC is restarted, whoever has the drive can read it. Click \
                             again to do it."
                        }
                        false => {
                            "Until you protect it again, whoever has the drive can read it. \
                             Click again to do it."
                        }
                    });
                }
                self.have_done(&["suspend", &l], "The drive is open for now");
            }
            RESUME => self.have_done(&["resume", &l], "The drive is protected"),
            PAUSE => self.have_done(&["pause", &l, "1"], "It stopped for now"),
            CONTINUE => self.have_done(&["pause", &l, "0"], "It goes on"),
            _ => {}
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => {
                if matches!(self.doing, Doing::Unlocking(_)) {
                    self.form.focus = Some(0);
                }
                Some(None)
            }
            Typed::Done => Some(self.go(None)),
            Typed::Left => {
                self.cancel();
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_a_drive_is() {
        let s = |p| Seen {
            letter: 'D',
            label: String::new(),
            protection: p,
            more: None,
        };
        assert_eq!(text(&s(Some(Protection::On))).1, Tone::Good);
        assert_eq!(text(&s(Some(Protection::Waiting))).1, Tone::Danger);
        assert!(
            text(&s(Some(Protection::Off)))
                .0
                .starts_with("Not encrypted")
        );
        assert!(text(&s(None)).0.contains("doesn't say"));
        // What an administrator knows counts.
        let mut known = s(Some(Protection::Off));
        known.more = Drive::unpack("D 1 2 42 0 7 1 0");
        assert_eq!(text(&known).0, "Being encrypted: 42 %");
    }
}
