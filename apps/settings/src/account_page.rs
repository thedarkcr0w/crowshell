//! Settings > Account: who is signed in, changing the password and the name shown, and the
//! other people on this PC. What is typed goes straight to Windows and is forgotten.

use crow_win32::Win;
use crow_win32::account::{self, Account};

use crate::page::{Form, Group, Note, Row, Source, Typed, button, primary};

const LOCK: usize = 1;
const PASSWORD: usize = 2;
const SAVE_PASSWORD: usize = 3;
const CANCEL: usize = 4;
const NAME: usize = 5;
const SAVE_NAME: usize = 6;
const ONLINE: usize = 7;
const PEOPLE: usize = 8;
const CREDENTIALS: usize = 9;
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
}

impl AccountPage {
    pub fn new() -> Self {
        Self {
            all: account::list(),
            editing: Editing::Nothing,
            form: Form::default(),
        }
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
    fn groups(&mut self) -> Vec<Group> {
        let mut groups = Vec::new();
        if let Some((me, others)) = self.all.split_first() {
            let mut rows =
                vec![Row::new('\u{E77B}', name(me), kind(me)).with(vec![button("Lock", LOCK)])];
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
            let title = "Name shown";
            rows.push(if self.editing == Editing::Name {
                Row::new('\u{E8AC}', title, "")
                    .field(field(FULL_NAME, "Your name"))
                    .with(vec![button("Cancel", CANCEL), primary("Save", SAVE_NAME)])
            } else {
                let sub = format!("{} \u{B7} signs in as {}", name(me), me.name);
                Row::new('\u{E8AC}', title, sub).with(vec![button("Change", NAME)])
            });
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
            "Add and remove people, change what they may do, sign in without a password",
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

    fn click(&mut self, id: usize, _: Win) -> Note {
        let r = match id {
            LOCK => crow_win32::session::lock(),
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
            CANCEL => {
                self.done();
                Ok(())
            }
            ONLINE => crow_win32::shell::open("https://account.microsoft.com/security"),
            PEOPLE => crow_win32::shell::run("netplwiz.exe", ""),
            // The window of "Stored User Names and Passwords".
            CREDENTIALS => crow_win32::shell::run("rundll32.exe", "keymgr.dll,KRShowKeyMgr"),
            _ => {
                self.form.focus = id.checked_sub(BOX).filter(|i| *i < 4);
                Ok(())
            }
        };
        r.err()
            .map(|e| (format!("Can't do that: {}", e.message()), true))
    }

    fn typed(&mut self, c: char, _: Win) -> Option<Note> {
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
