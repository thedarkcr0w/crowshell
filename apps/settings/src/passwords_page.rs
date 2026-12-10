//! Settings > Saved passwords: what Windows' Credential Manager keeps, forgetting it and saving
//! more; and the certificates. Passwords are never shown: CrowShell does not read them.

use crow_win32::Win;
use crow_win32::certificates::{self, Certificate, Store};
use crow_win32::credentials::{self, Kind, Saved};
use crow_win32::passkeys::{self, Passkey};

use crate::page::{
    Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, button, choice, primary,
};
use crate::when;

const ADD: usize = 1;
const CANCEL: usize = 2;
const SAVE: usize = 3;
const FOR_SERVER: usize = 4;
const FOR_APP: usize = 5;
const WIFI: usize = 6;
const ROOTS: usize = 7;
/// The text boxes' ids.
const BOX: usize = 10;
/// Saved password `i`: forget it, or give it a new password.
const FORGET: usize = 1000;
const NEW: usize = 10_000;
/// Remove passkey `i`.
const PASSKEY: usize = 100_000;

/// The form's boxes.
const TARGET: usize = 0;
const USER: usize = 1;
const PASSWORD: usize = 2;

struct Read {
    saved: Result<Vec<Saved>, String>,
    mine: Vec<Certificate>,
    roots: Vec<Certificate>,
    passkeys: Result<Vec<Passkey>, String>,
}

enum Msg {
    Read(Read),
    Note(Note),
}

pub struct PasswordsPage {
    read: Option<Read>,
    worker: Worker<Msg>,
    armed: Armed,
    adding: bool,
    kind: Kind,
    form: Form<3>,
    roots_open: bool,
}

fn read() -> Msg {
    Msg::Read(Read {
        saved: credentials::list().map_err(|e| e.message()),
        mine: certificates::list(Store::Personal).unwrap_or_default(),
        roots: certificates::list(Store::Roots).unwrap_or_default(),
        passkeys: passkeys::list().map_err(|e| e.message()),
    })
}

/// How long a certificate is good for.
fn until(c: &Certificate) -> (String, Tone) {
    let date = when::date(c.until);
    match when::days_until(c.until) {
        None => (format!("Ran out on {date}"), Tone::Danger),
        Some(0..30) => (format!("Runs out soon, on {date}"), Tone::Warning),
        Some(_) => (format!("Good until {date}"), Tone::Plain),
    }
}

impl PasswordsPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            read: None,
            worker: Worker::new(win),
            armed: Armed::default(),
            adding: false,
            kind: Kind::Windows,
            form: Form::default(),
            roots_open: false,
        };
        p.refresh();
        p
    }

    /// For snapshots: one is being saved.
    pub fn demo(&mut self) {
        self.adding = true;
        self.form.text[TARGET].0 = "fileserver".into();
        self.form.text[PASSWORD].0 = "made up".into();
        self.form.focus = Some(USER);
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(r) => self.read = Some(r),
                Msg::Note(n) => note = n,
            }
        }
        note
    }

    fn after(&mut self, change: impl FnOnce() -> Note + Send + 'static) {
        self.worker.then(move |r| {
            let note = change();
            r.send(read());
            r.send(Msg::Note(note));
        });
    }

    fn saved(&self) -> &[Saved] {
        match &self.read {
            Some(Read { saved: Ok(v), .. }) => v,
            _ => &[],
        }
    }

    fn stop(&mut self) {
        self.adding = false;
        self.form.clear();
    }

    fn save(&mut self) -> Note {
        let [target, user, password] = [TARGET, USER, PASSWORD].map(|i| self.form.get(i));
        if target.trim().is_empty() || user.trim().is_empty() {
            return Some(("Type what it is for, and the name".into(), true));
        }
        let [target, user, password] = [target, user, password].map(String::from);
        let kind = self.kind;
        self.stop();
        self.after(move || {
            Some(match credentials::add(kind, &target, &user, &password) {
                Ok(()) => ("It was saved".into(), false),
                Err(e) => (format!("It was not saved: {}", e.message()), true),
            })
        });
        None
    }

    /// What is saved, of those kinds.
    fn rows(&self, kinds: &[Kind]) -> Vec<Row> {
        let all = self.saved().iter().enumerate();
        all.filter(|(_, s)| kinds.contains(&s.kind))
            .map(|(i, s)| {
                let mut sub = match s.user.is_empty() {
                    true => "Without a name".to_string(),
                    false => s.user.clone(),
                };
                if s.changed != 0 {
                    sub.push_str(&format!(" \u{B7} Saved {}", when::when(s.changed)));
                }
                if s.session {
                    sub.push_str(" \u{B7} Until you sign out");
                }
                let glyph = match s.kind {
                    Kind::Windows => '\u{E977}',
                    Kind::Certificate => '\u{EB95}',
                    _ => '\u{E71D}',
                };
                let mut buttons = Vec::new();
                if s.kind == Kind::Windows {
                    buttons.push(button("New password", NEW + i));
                }
                buttons.push(self.armed.button("Forget", FORGET + i));
                Row::new(glyph, &s.target, sub).with(buttons)
            })
            .collect()
    }

    fn passkey_rows(&self) -> Vec<Row> {
        let keys = match self.read.as_ref().map(|r| &r.passkeys) {
            None => return vec![Row::new('\u{E8D7}', "Reading\u{2026}", "")],
            Some(Err(e)) => {
                let row = Row::new('\u{E8D7}', "They can't be read", e);
                return vec![row.tone(Tone::Danger)];
            }
            Some(Ok(keys)) => keys,
        };
        if keys.is_empty() {
            let sub = "A website that offers one asks Windows to keep it";
            return vec![Row::new('\u{E8D7}', "None are saved on this PC", sub)];
        }
        keys.iter()
            .enumerate()
            .map(|(i, k)| {
                let row = Row::new('\u{E8D7}', &k.place, &k.user);
                match k.removable {
                    true => row.with(vec![self.armed.button("Remove", PASSKEY + i)]),
                    false => row,
                }
            })
            .collect()
    }

    fn add_rows(&self) -> Vec<Row> {
        if !self.adding {
            let row = Row::new(
                '\u{E710}',
                "Save a password",
                "For a server or network drive, or for an app that looks for one",
            );
            return vec![row.with(vec![button("Add", ADD)])];
        }
        let server = self.kind == Kind::Windows;
        let field = |i, hint| self.form.field(i, hint, BOX + i, 280.0);
        let hint = match server {
            true => "Its name or address",
            false => "As the app calls it",
        };
        let last = field(PASSWORD, "Password").secret();
        vec![
            Row::new('\u{E8D7}', "What it is for", "").with(vec![
                choice("A server", server, FOR_SERVER),
                choice("An app", !server, FOR_APP),
            ]),
            Row::new('\u{E774}', "For", "").field(field(TARGET, hint)),
            Row::new('\u{E77B}', "Name", "").field(field(USER, "The name to sign in with")),
            Row::new('\u{E8D7}', "Password", "")
                .field(last)
                .with(vec![button("Cancel", CANCEL), primary("Save", SAVE)]),
        ]
    }

    fn certificates(&self) -> Vec<Row> {
        let Some(r) = &self.read else {
            return Vec::new();
        };
        let mut rows: Vec<Row> = Vec::new();
        for c in &r.mine {
            let (text, tone) = until(c);
            let sub = format!("{text} \u{B7} From {}", c.issuer);
            rows.push(Row::new('\u{EB95}', &c.name, sub).tone(tone));
        }
        if rows.is_empty() {
            rows.push(Row::new('\u{EB95}', "None of your own", ""));
        }
        let out = r.roots.iter().filter(|c| until(c).1 == Tone::Danger);
        let sub = match out.count() {
            0 => "Who Windows believes when they vouch for a website or a program".to_string(),
            n => format!("{n} have run out: Windows keeps those for what was signed before"),
        };
        let label = if self.roots_open { "Close" } else { "Show" };
        let title = format!("{} trusted authorities", r.roots.len());
        rows.push(Row::new('\u{E8D7}', title, sub).with(vec![button(label, ROOTS)]));
        if self.roots_open {
            rows.extend(r.roots.iter().map(|c| {
                let (text, tone) = until(c);
                Row::new('\u{EB95}', &c.name, text).tone(match tone {
                    Tone::Danger => Tone::Plain, // as it should be
                    t => t,
                })
            }));
        }
        rows
    }
}

impl Source for PasswordsPage {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(read()));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let mut groups = vec![Group::default().about(
            "What Windows remembers to sign in with. The passwords themselves are not shown: \
             CrowShell doesn't read them. Browsers keep passwords of their own.",
        )];
        match &self.read {
            None => {
                let row = Row::new('\u{E192}', "Reading\u{2026}", "");
                groups.push(Group::new("Servers and network drives", vec![row]));
            }
            Some(Read { saved: Err(e), .. }) => {
                let row = Row::new('\u{E192}', "It can't be read", e).tone(Tone::Danger);
                groups.push(Group::new("Servers and network drives", vec![row]));
            }
            Some(_) => {
                for (title, kinds) in [
                    (
                        "Servers and network drives",
                        &[Kind::Windows, Kind::Certificate][..],
                    ),
                    ("Apps", &[Kind::Generic, Kind::Other]),
                ] {
                    let mut rows = self.rows(kinds);
                    if rows.is_empty() {
                        rows.push(Row::new('\u{E192}', "None are saved", ""));
                    }
                    groups.push(Group::new(title, rows));
                }
            }
        }
        groups.push(Group::new("One more", self.add_rows()));
        groups.push(Group::new("Passkeys", self.passkey_rows()));
        groups.push(Group::new("Certificates", self.certificates()));
        let wifi = Row::new(
            '\u{E701}',
            "Passwords of Wi-Fi networks",
            "Saved and forgotten on the Wi-Fi page",
        );
        groups.push(Group::new(
            "More",
            vec![wifi.with(vec![button("Wi-Fi", WIFI)])],
        ));
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            ADD => {
                self.kind = Kind::Windows;
                self.adding = true;
                self.form.clear();
                self.form.focus = Some(TARGET);
            }
            CANCEL => self.stop(),
            SAVE => return self.save(),
            FOR_SERVER => self.kind = Kind::Windows,
            FOR_APP => self.kind = Kind::Generic,
            WIFI => crate::go(win, crate::SEC_WIFI),
            ROOTS => self.roots_open = !self.roots_open,
            id if (BOX..BOX + 3).contains(&id) => self.form.focus = Some(id - BOX),
            id if id >= PASSKEY => {
                let keys = self.read.as_ref()?.passkeys.as_ref().ok()?;
                let key = keys.get(id - PASSKEY)?.clone();
                if !self.armed.click(id, win) {
                    let text = "Without it you may not get in there any more. Click again.";
                    return Some((text.into(), true));
                }
                self.after(move || {
                    Some(match passkeys::remove(&key) {
                        Ok(()) => ("It was removed".into(), false),
                        Err(e) => (format!("It was not removed: {}", e.message()), true),
                    })
                });
            }
            id if id >= NEW => {
                let s = self.saved().get(id - NEW)?.clone();
                self.kind = Kind::Windows;
                self.adding = true;
                self.form.clear();
                self.form.text[TARGET].0 = s.target;
                self.form.text[USER].0 = s.user;
                self.form.focus = Some(PASSWORD);
                return Some(("Type the new password below".into(), false));
            }
            id if id >= FORGET => {
                let s = self.saved().get(id - FORGET)?.clone();
                if !self.armed.click(id, win) {
                    let text = "What uses it asks you to sign in again. Click again to forget it.";
                    return Some((text.into(), true));
                }
                self.after(move || {
                    Some(match credentials::remove(&s) {
                        Ok(()) => (format!("{} was forgotten", s.target), false),
                        Err(e) => (format!("It was not forgotten: {}", e.message()), true),
                    })
                });
            }
            _ => {}
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => Some(None),
            Typed::Done => Some(self.save()),
            Typed::Left => {
                self.stop();
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}
