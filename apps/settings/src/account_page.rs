//! Settings > Account: who is signed in, changing the password and the name shown, locking and
//! signing out, and the other people on this PC. What is typed goes straight to Windows and is
//! forgotten.

use std::path::PathBuf;

use crow_win32::account::{self, Account};
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::power::{self, Setting};
use crow_win32::{Win, lockscreen, ownpage, people, session};

use crate::errands;
use crate::owned::{self, Switch, switch};
use crate::page::{Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, button, primary};

const LOCK: usize = 1;
const PASSWORD: usize = 2;
const SAVE_PASSWORD: usize = 3;
const CANCEL: usize = 4;
const NAME: usize = 5;
const SAVE_NAME: usize = 6;
const ONLINE: usize = 7;
const PEOPLE: usize = 8;
const CREDENTIALS: usize = 9;
const SWITCH: usize = 10;
const SIGN_OUT: usize = 11;
const WAKE: usize = 12;
const PICTURE: usize = 13;
/// [`SIGNING`].
const OWN: usize = 40;

const SIGNING: [Switch; 2] = [
    switch(
        ownpage::RESTART_APPS,
        '\u{E777}',
        "Open apps again after signing in",
        "Those that were open and can; a setting of Windows'",
    ),
    switch(
        ownpage::DYNAMIC_LOCK,
        '\u{E8EA}',
        "Lock when you walk away",
        "Dynamic lock: when a phone paired by Bluetooth is no longer near",
    ),
];

enum Msg {
    Note(Note),
    /// The account's picture, and whether it can be changed.
    Picture(Option<PathBuf>, bool),
}
/// The text boxes' ids.
const BOX: usize = 20;

/// The form's boxes.
const OLD: usize = 0;
const NEW: usize = 1;
const AGAIN: usize = 2;
const FULL_NAME: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Editing {
    Nothing,
    Password,
    Name,
}

pub struct AccountPage {
    all: Vec<Account>,
    editing: Editing,
    form: Form<4>,
    worker: Worker<Msg>,
    armed: Armed,
    picture: Option<(Option<PathBuf>, bool)>,
}

fn picture() -> Msg {
    Msg::Picture(
        lockscreen::account_picture(),
        lockscreen::account_picture_changes(),
    )
}

impl AccountPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            all: account::list(),
            editing: Editing::Nothing,
            form: Form::default(),
            worker: Worker::new(win),
            armed: Armed::default(),
            picture: None,
        };
        p.worker.run(|r| r.send(picture()));
        p
    }

    /// Whether the password is asked for after sleep.
    fn set_wake(&mut self, yes: bool) {
        self.worker.then(move |r| {
            let good = match yes {
                true => "The password is asked for when the PC wakes up",
                false => "The password is not asked for when the PC wakes up",
            };
            // Where everybody may change it there is no need for an administrator.
            r.send(Msg::Note(match errands::ask_on_wake(yes) {
                Ok(()) => Some((good.into(), false)),
                Err(_) => errands::have_done(&["wake", if yes { "1" } else { "0" }], good),
            }));
        });
    }

    fn done(&mut self) {
        self.editing = Editing::Nothing;
        self.form.clear();
        self.all = account::list();
    }

    fn edit(&mut self, what: Editing, first: usize) {
        self.form.clear();
        self.editing = what;
        self.form.focus = Some(first);
    }

    fn save_password(&mut self) -> Note {
        let (old, new) = (self.form.get(OLD), self.form.get(NEW));
        if new != self.form.get(AGAIN) {
            return Some(("The new passwords are not the same".into(), true));
        }
        match account::change_password(old, new) {
            Ok(()) => {
                self.done();
                Some(("The password was changed".into(), false))
            }
            Err(e) => Some((format!("The password was not changed: {e}"), true)),
        }
    }

    fn save_name(&mut self) -> Note {
        match account::set_full_name(self.form.get(FULL_NAME)) {
            Ok(()) => {
                self.done();
                Some(("The name was changed".into(), false))
            }
            Err(e) => Some((format!("The name was not changed: {e}"), true)),
        }
    }

    fn save(&mut self) -> Note {
        match self.editing {
            Editing::Password => self.save_password(),
            Editing::Name => self.save_name(),
            Editing::Nothing => None,
        }
    }
}

fn kind(a: &Account) -> String {
    let role = if a.admin { "Administrator" } else { "Standard" };
    match &a.online {
        Some(o) if !o.is_empty() => format!("{role} \u{B7} Microsoft account {o}"),
        _ => format!("{role} \u{B7} Local account"),
    }
}

fn name(a: &Account) -> &str {
    if a.full_name.is_empty() {
        &a.name
    } else {
        &a.full_name
    }
}

impl Source for AccountPage {
    fn woke(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Note(n) => note = n,
                Msg::Picture(p, changes) => self.picture = Some((p, changes)),
            }
        }
        note
    }

    fn groups(&mut self) -> Vec<Group> {
        self.woke();
        let mut groups = Vec::new();
        if let Some((me, others)) = self.all.split_first() {
            let mut rows = vec![Row::new('\u{E77B}', name(me), kind(me)).with(vec![
                button("Lock", LOCK),
                button("Switch user", SWITCH),
                self.armed.button("Sign out", SIGN_OUT),
            ])];
            let field = |i, hint| self.form.field(i, hint, BOX + i, 240.0);
            let mut pw = Row::new(
                '\u{E8D7}',
                "Password",
                "Changed for this account on this PC",
            );
            if me.online.is_some() {
                pw.sub = "It is your Microsoft account's: it is changed on the web".into();
                rows.push(pw.with(vec![button("Open account.microsoft.com", ONLINE)]));
            } else if self.editing == Editing::Password {
                let box_row = |glyph, title: &str, i, hint| {
                    Row::new(glyph, title, "").field(field(i, hint).secret())
                };
                rows.push(box_row(
                    '\u{E8D7}',
                    "Password now",
                    OLD,
                    "Empty if there is none",
                ));
                rows.push(box_row('\u{E8D7}', "New password", NEW, "New password"));
                let last = box_row('\u{E8D7}', "New password again", AGAIN, "The same again");
                rows.push(last.with(vec![
                    button("Cancel", CANCEL),
                    primary("Change", SAVE_PASSWORD),
                ]));
            } else {
                rows.push(pw.with(vec![button("Change", PASSWORD)]));
            }
            if let Some((picture, changes)) = &self.picture {
                let sub = match changes {
                    true => "Beside your name, where Windows shows it",
                    false => "Windows lets only its own Settings change it",
                };
                let file = picture.as_ref().map(|p| p.to_string_lossy().into_owned());
                let mut row = Row::new('\u{E77B}', "Picture", sub).icon(file);
                if *changes {
                    row = row.with(vec![button("Choose\u{2026}", PICTURE)]);
                }
                rows.push(row);
            }
            let title = "Name shown";
            rows.push(if self.editing == Editing::Name {
                Row::new('\u{E8AC}', title, "")
                    .field(field(FULL_NAME, "Your name"))
                    .with(vec![button("Cancel", CANCEL), primary("Save", SAVE_NAME)])
            } else {
                let sub = format!("{} \u{B7} signs in as {}", name(me), me.name);
                Row::new('\u{E8AC}', title, sub).with(vec![button("Change", NAME)])
            });
            if let Some((ac, dc)) = power::read(Setting::Password) {
                let sub = match self.armed.is(WAKE) {
                    true => "Whoever wakes the PC can then use your account: click again",
                    false => "So that nobody else uses your account while you are away",
                };
                rows.push(
                    Row::new('\u{E72E}', "Ask for the password when the PC wakes up", sub)
                        .tone(match self.armed.is(WAKE) {
                            true => Tone::Danger,
                            false => Tone::Plain,
                        })
                        .switched(ac != 0 && dc != 0, WAKE),
                );
            }
            if let Some(who) = people::signs_in_by_itself() {
                let title = format!("{who} is signed in without a password when the PC starts");
                let sub = "Whoever turns it on can use this account; administrators can read its \
                           password";
                rows.push(Row::new('\u{E7BA}', title, sub).tone(Tone::Warning));
            } else {
                let sub = "Not offered: Windows would keep your password where any \
                           administrator can read it";
                rows.push(Row::new('\u{E785}', "Signing in without a password", sub));
            }
            rows.extend(owned::rows(&SIGNING, OWN));
            groups.push(Group::new("Signed in", rows));
            if !others.is_empty() {
                let rows = others
                    .iter()
                    .map(|a| Row::new('\u{E77B}', name(a), kind(a)))
                    .collect();
                groups.push(Group::new("Also on this PC", rows));
            }
        }
        let people = Row::new(
            '\u{E716}',
            "People and groups",
            "Add and remove people, change what they may do",
        );
        let saved = Row::new(
            '\u{E72E}',
            "Saved passwords",
            "What Windows remembers for websites, apps and network drives",
        );
        let about = "A PIN, a fingerprint or a face can only be set up in Windows' own Settings, \
                     which runs only with Explorer. Ctrl+Alt+Del changes the password too.";
        groups.push(
            Group::new(
                "More",
                vec![
                    people.with(vec![button("Open", PEOPLE)]),
                    saved.with(vec![button("Open", CREDENTIALS)]),
                ],
            )
            .about(about),
        );
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let r = match id {
            LOCK => session::lock(),
            SWITCH => session::switch_user(),
            SIGN_OUT => {
                if !self.armed.click(id, win) {
                    let text = "Every app is closed. Click again to sign out.";
                    return Some((text.into(), true));
                }
                session::sign_out()
            }
            WAKE => {
                let (ac, dc) = power::read(Setting::Password)?;
                let on = ac != 0 && dc != 0;
                if !on || self.armed.click(id, win) {
                    self.set_wake(!on);
                }
                Ok(())
            }
            PASSWORD => {
                self.edit(Editing::Password, OLD);
                Ok(())
            }
            NAME => {
                let now = self.all.first().map(|a| name(a).to_string());
                self.edit(Editing::Name, FULL_NAME);
                self.form.text[FULL_NAME].0 = now.unwrap_or_default();
                Ok(())
            }
            SAVE_PASSWORD | SAVE_NAME => return self.save(),
            PICTURE => {
                let picker = Picker {
                    what: Pick::File,
                    title: "Your picture".into(),
                    filters: vec![("Pictures".into(), "*.jpg;*.jpeg;*.png;*.bmp".into())],
                    ..Default::default()
                };
                self.worker.then(move |r| {
                    let chosen = filesapp::pick(&picker).unwrap_or_default();
                    let Some(p) = chosen.first() else { return };
                    let set = lockscreen::set_account_picture(&p.to_string_lossy());
                    r.send(Msg::Note(Some(match set {
                        Ok(()) => ("The picture was changed".into(), false),
                        Err(e) => (format!("The picture was not changed: {e}"), true),
                    })));
                    r.send(picture());
                });
                Ok(())
            }
            id if id >= OWN => return owned::click(&SIGNING, id - OWN)?,
            CANCEL => {
                self.done();
                Ok(())
            }
            ONLINE => crow_win32::shell::open("https://account.microsoft.com/security"),
            PEOPLE => {
                crate::go(win, crate::SEC_USERS);
                Ok(())
            }
            CREDENTIALS => {
                crate::go(win, crate::SEC_PASSWORDS);
                Ok(())
            }
            _ => {
                self.form.focus = id.checked_sub(BOX).filter(|i| *i < 4);
                Ok(())
            }
        };
        r.err()
            .map(|e| (format!("Can't do that: {}", e.message()), true))
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => {
                // Tab stays among the boxes that show.
                let f = self.form.focus;
                self.form.focus = match self.editing {
                    Editing::Password if f == Some(FULL_NAME) => Some(OLD),
                    Editing::Name => Some(FULL_NAME),
                    _ => f,
                };
                Some(None)
            }
            Typed::Done => Some(self.save()),
            Typed::Left => {
                self.done();
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}
