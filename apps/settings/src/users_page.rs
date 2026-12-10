//! Settings > Users: everybody who may sign in to this PC. Adding somebody, making them an
//! administrator or not, names, passwords, groups, turning an account off and removing it.
//! An administrator does it (`errands`); what would lock everybody out is refused.

use crow_win32::people::{self, Change, Person, may};
use crow_win32::{Win, account};

use crate::page::{
    Armed, Button, Form, Group, Note, Row, Source, Tone, Typed, Worker, button, choice, primary,
};
use crate::{errands, when};

const ADD: usize = 1;
const CANCEL: usize = 2;
const SAVE: usize = 3;
/// Whoever is added is a standard user, or an administrator.
const NEW_STANDARD: usize = 4;
const NEW_ADMIN: usize = 5;
// For the open account.
const STANDARD: usize = 10;
const ADMIN: usize = 11;
const FULL_NAME: usize = 12;
const SIGN_IN_NAME: usize = 13;
const PASSWORD: usize = 14;
const MUST_CHANGE: usize = 15;
const GROUPS: usize = 16;
const OFF: usize = 17;
const REMOVE: usize = 18;
const REMOVE_FILES: usize = 19;
const LET_IN: usize = 20;
const MINE: usize = 21;
/// The text boxes' ids.
const BOX: usize = 30;
/// Account `i`: it is opened, or let in again.
const OPEN: usize = 100;
const ON: usize = 1000;
/// Group `i` of the open account.
const GROUP: usize = 2000;

/// The form's boxes.
const NAME: usize = 0;
const NEW: usize = 1;
const AGAIN: usize = 2;

const EVERYTHING: &str = "An administrator can change everything on this PC and read everybody's \
                          files. Click again to do it.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Editing {
    Nothing,
    Add,
    FullName,
    SignInName,
    Password,
}

enum Msg {
    Read(Vec<Person>, Vec<people::Group>),
    Note(Note),
}

pub struct UsersPage {
    all: Option<Vec<Person>>,
    groups: Vec<people::Group>,
    worker: Worker<Msg>,
    /// Who is asked to confirm it is this one.
    me: String,
    /// The account whose details show, by name.
    open: Option<String>,
    groups_open: bool,
    editing: Editing,
    new_admin: bool,
    form: Form<3>,
    armed: Armed,
    doing: bool,
}

fn bit(yes: bool) -> &'static str {
    if yes { "1" } else { "0" }
}

fn read() -> Msg {
    Msg::Read(people::list(), people::groups())
}

/// What an account is.
fn about(p: &Person) -> String {
    let mut s = String::from(if p.admin { "Administrator" } else { "Standard" });
    match &p.online {
        Some((who, of)) if of == "MicrosoftAccount" || of.is_empty() => {
            s.push_str(&format!(" \u{B7} Microsoft account {who}"));
        }
        Some((who, of)) => s.push_str(&format!(" \u{B7} {of} account {who}")),
        None => s.push_str(" \u{B7} Local account"),
    }
    s.push_str(&match p.last_sign_in {
        _ if p.me => " \u{B7} Signed in".to_string(),
        Some(t) => format!(" \u{B7} Was here {}", when::when(when::from_1970(t))),
        None => " \u{B7} Never signed in".into(),
    });
    s
}

impl UsersPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            all: None,
            groups: Vec::new(),
            worker: Worker::new(win),
            me: account::user_name(),
            open: None,
            groups_open: false,
            editing: Editing::Nothing,
            new_admin: false,
            form: Form::default(),
            armed: Armed::default(),
            doing: false,
        };
        p.refresh();
        p
    }

    /// For snapshots: made-up people, one of them open.
    pub fn demo(&mut self) {
        self.worker.take();
        let person = |name: &str, full: &str, admin: bool| Person {
            name: name.into(),
            full_name: full.into(),
            admin,
            groups: vec![if admin { "Administrators" } else { "Users" }.into()],
            ..Default::default()
        };
        let mut all = vec![
            person("anna", "Anna Crow", true),
            person("ben", "Ben", false),
            person("carl", "Carl", false),
            person("Guest", "", false),
        ];
        all[0].me = true;
        all[1].online = Some(("ben@example.com".into(), "MicrosoftAccount".into()));
        all[2].last_sign_in = Some(1_780_000_000);
        all[3].disabled = true;
        all[3].built_in = true;
        self.all = Some(all);
        self.groups = ["Administrators", "Remote Desktop Users", "Users"]
            .map(|n| people::Group {
                name: n.into(),
                about: "What they may do".into(),
            })
            .to_vec();
        self.open = Some("carl".into());
        self.editing = Editing::Add;
    }

    fn people(&self) -> &[Person] {
        self.all.as_deref().unwrap_or_default()
    }

    fn opened(&self) -> Option<&Person> {
        let open = self.open.as_ref()?;
        self.people().iter().find(|p| p.name == *open)
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(all, groups) => {
                    self.all = Some(all);
                    self.groups = groups;
                }
                Msg::Note(n) => note = n,
            }
        }
        self.doing &= self.worker.busy();
        note
    }

    /// Has it done, then reads everything again.
    fn have_done(&mut self, words: &[&str], good: String) {
        let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        self.doing = true;
        self.worker.then(move |r| {
            let mut all = vec!["people"];
            all.extend(words.iter().map(String::as_str));
            let note = errands::have_done(&all, &good);
            r.send(read());
            r.send(Msg::Note(note));
        });
    }

    fn edit(&mut self, what: Editing, text: &str) {
        self.form.clear();
        self.editing = what;
        self.form.text[NAME].0 = text.into();
        self.form.focus = Some(match what {
            Editing::Password => NEW,
            _ => NAME,
        });
    }

    fn stop(&mut self) {
        self.form.clear();
        self.editing = Editing::Nothing;
        self.new_admin = false;
    }

    /// What was typed is saved; `win` to ask for another click.
    fn save(&mut self, win: Option<Win>) -> Note {
        let bad = |m: &str| Some((m.to_string(), true));
        let (name, new) = (self.form.get(NAME).trim().to_string(), self.form.get(NEW));
        let new = new.to_string();
        if matches!(self.editing, Editing::Add | Editing::Password) && new != self.form.get(AGAIN) {
            return bad("The passwords are not the same");
        }
        if matches!(self.editing, Editing::Add | Editing::SignInName)
            && let Err(e) = people::good_name(&name)
        {
            return bad(e);
        }
        let why = match self.editing {
            Editing::Add if self.new_admin => Some(EVERYTHING),
            Editing::Add | Editing::Password if new.is_empty() => Some(
                "Without a password, whoever sits at this PC can sign in with it. Click Save \
                 again to leave it so.",
            ),
            Editing::Password => Some(
                "Passwords and encrypted files saved by this account are lost to it, unless it \
                 changes its password itself. Click Save again to do it.",
            ),
            _ => None,
        };
        if let Some(why) = why {
            // Enter has to be pressed twice as well.
            let again = match win {
                Some(w) => self.armed.click(SAVE, w),
                None => false,
            };
            if !again {
                return bad(why);
            }
        }
        let editing = self.editing;
        let admin = bit(self.new_admin);
        let who = self.opened().map(|p| p.name.clone());
        let me = self.me.clone();
        self.stop();
        match (editing, who) {
            (Editing::Add, _) => {
                self.have_done(&["add", &name, &new, admin], format!("{name} was added"));
            }
            (Editing::FullName, Some(p)) => {
                self.have_done(&["full", &p, &name], "The name was changed".into());
            }
            (Editing::SignInName, Some(p)) => {
                self.open = Some(name.clone());
                self.have_done(
                    &["rename", &p, &me, &name],
                    format!("It signs in as {name} now"),
                );
            }
            (Editing::Password, Some(p)) => {
                self.have_done(
                    &["password", &p, &me, &new],
                    format!("{p} has a new password"),
                );
            }
            _ => {}
        }
        None
    }

    fn save_buttons(&self, label: &str) -> Vec<Button> {
        let save = match self.armed.is(SAVE) {
            true => self.armed.button(label, SAVE),
            false => primary(label, SAVE),
        };
        vec![button("Cancel", CANCEL), save]
    }

    /// A row with one of the form's boxes.
    fn box_row(&self, title: &str, i: usize, hint: &str) -> Row {
        let mut f = self.form.field(i, hint, BOX + i, 240.0);
        f.secret = i != NAME;
        let glyph = if i == NAME { '\u{E8AC}' } else { '\u{E8D7}' };
        Row::new(glyph, title, "").field(f)
    }

    /// The rows of the open account.
    fn details(&self, p: &Person) -> Vec<Row> {
        let allowed = |c| may(self.people(), p, c);
        let mut rows = Vec::new();
        let kind = Row::new(
            '\u{E7EF}',
            format!("What {} may do", p.shown()),
            match (p.admin, allowed(Change::MakeStandard)) {
                (true, Err(why)) => why,
                (true, Ok(())) => "Everything on this PC, after a question of Windows'",
                (false, _) => "Its own things; changing the PC needs an administrator",
            },
        );
        let mut admin = self.armed.button("Administrator", ADMIN);
        admin.on = p.admin;
        rows.push(kind.with(vec![choice("Standard", !p.admin, STANDARD), admin]));

        rows.push(match self.editing {
            Editing::FullName => self
                .box_row("Name shown", NAME, "Their name")
                .with(self.save_buttons("Save")),
            _ => Row::new('\u{E8AC}', "Name shown", p.shown())
                .with(vec![button("Change", FULL_NAME)]),
        });
        rows.push(match (self.editing, allowed(Change::Rename)) {
            (Editing::SignInName, _) => self
                .box_row("Signs in as", NAME, "A name of up to 20 letters")
                .with(self.save_buttons("Save")),
            (_, Ok(())) => Row::new('\u{E779}', "Signs in as", &p.name)
                .with(vec![button("Change", SIGN_IN_NAME)]),
            (_, Err(_)) => Row::new('\u{E779}', "Signs in as", &p.name),
        });

        if p.me {
            let pw = Row::new(
                '\u{E8D7}',
                "Password",
                "Yours is changed on the Account page",
            );
            rows.push(pw.with(vec![button("Account", MINE)]));
        } else if let Err(why) = allowed(Change::Password) {
            rows.push(Row::new('\u{E8D7}', "Password", why));
        } else {
            if self.editing == Editing::Password {
                rows.push(self.box_row("New password", NEW, "New password"));
                rows.push(
                    self.box_row("New password again", AGAIN, "The same again")
                        .with(self.save_buttons("Save")),
                );
            } else {
                let sub = match p.may_be_empty {
                    true => "It may have none: whoever sits at this PC can then sign in with it",
                    false => "Give it a new one when it was forgotten",
                };
                let tone = match p.may_be_empty {
                    true => Tone::Warning,
                    false => Tone::Plain,
                };
                rows.push(
                    Row::new('\u{E8D7}', "Password", sub)
                        .tone(tone)
                        .with(vec![button("New password", PASSWORD)]),
                );
            }
            rows.push(
                Row::new(
                    '\u{E777}',
                    "A password of its own",
                    "It must choose one when it signs in next",
                )
                .switched(p.must_change, MUST_CHANGE),
            );
        }
        if p.locked {
            let row = Row::new('\u{E72E}', "Locked", "Too many wrong passwords were typed");
            rows.push(
                row.tone(Tone::Warning)
                    .with(vec![button("Let it in", LET_IN)]),
            );
        }
        let show = if self.groups_open { "Close" } else { "Show" };
        rows.push(
            Row::new('\u{E716}', "Groups", p.groups.join(", ")).with(vec![button(show, GROUPS)]),
        );
        if self.groups_open {
            for (i, g) in self.groups.iter().enumerate() {
                let id = GROUP + i;
                let title = match self.armed.is(id) {
                    true => format!("{}   \u{B7}   Click again", g.name),
                    false => format!("{}   \u{B7}   {}", g.name, g.about),
                };
                rows.push(Row::pick(title, p.groups.contains(&g.name), id));
            }
        }
        match allowed(Change::Disable) {
            Ok(()) => rows.push(
                Row::new(
                    '\u{E711}',
                    "Turn it off",
                    "Nobody can sign in with it; everything it has stays",
                )
                .with(vec![self.armed.button("Turn off", OFF)]),
            ),
            Err(why) => rows.push(Row::new('\u{E711}', "Turn it off or remove it", why)),
        }
        if allowed(Change::Remove).is_ok() {
            rows.push(
                Row::new(
                    '\u{E74D}',
                    "Remove it",
                    "Its files stay in its folder in C:\\Users, unless they are deleted too",
                )
                .with(vec![
                    self.armed.button("Remove, keep files", REMOVE),
                    self.armed.button("Remove with files", REMOVE_FILES),
                ]),
            );
        }
        rows
    }

    fn add_rows(&self) -> Vec<Row> {
        if self.editing != Editing::Add {
            let row = Row::new(
                '\u{E8FA}',
                "Add somebody",
                "With a name and a password for this PC only",
            );
            return vec![row.with(vec![button("Add", ADD)])];
        }
        vec![
            self.box_row("Name", NAME, "A name of up to 20 letters"),
            self.box_row("Password", NEW, "Password"),
            self.box_row("Password again", AGAIN, "The same again"),
            Row::new(
                '\u{E7EF}',
                "What it may do",
                match self.new_admin {
                    true => "Everything: this PC's settings and everybody's files",
                    false => "Its own things; changing the PC needs an administrator",
                },
            )
            .with(vec![
                choice("Standard", !self.new_admin, NEW_STANDARD),
                choice("Administrator", self.new_admin, NEW_ADMIN),
            ]),
            Row::new('\u{E8FA}', "Add this account", "").with(self.save_buttons("Add")),
        ]
    }
}

impl Source for UsersPage {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(read()));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn busy(&self) -> bool {
        self.doing
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let Some(all) = &self.all else {
            let row = Row::new('\u{E716}', "Reading\u{2026}", "");
            return vec![Group::new("", vec![row])];
        };
        let (mut on, mut off) = (Vec::new(), Vec::new());
        for (i, p) in all.iter().enumerate() {
            if p.disabled {
                let sub = match p.built_in {
                    true => "One of Windows' own, not needed to sign in",
                    false => "Nobody can sign in with it",
                };
                off.push(
                    Row::new('\u{E77B}', p.shown(), sub)
                        .with(vec![self.armed.button("Turn on", ON + i)]),
                );
                continue;
            }
            let open = self.open.as_ref() == Some(&p.name);
            let label = if open { "Close" } else { "Change" };
            on.push(Row::new('\u{E77B}', p.shown(), about(p)).with(vec![button(label, OPEN + i)]));
            if open {
                on.extend(self.details(p));
            }
        }
        let title = match self.doing {
            true => "Changing it\u{2026}",
            false => "Who may sign in",
        };
        let mut groups = vec![
            Group::new(title, on),
            Group::new("Somebody else", self.add_rows()),
        ];
        if !off.is_empty() {
            groups.push(Group::new("Turned off", off));
        }
        groups.push(Group::default().about(
            "Only Windows' own Settings, which runs only with Explorer, can add a Microsoft \
             account, set up a PIN, a fingerprint or a face, and change the picture of an \
             account.",
        ));
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let warn = |m: &str| Some((m.to_string(), true));
        if id == ADD {
            self.edit(Editing::Add, "");
            return None;
        }
        match id {
            CANCEL => {
                self.stop();
                return None;
            }
            SAVE => return self.save(Some(win)),
            NEW_STANDARD | NEW_ADMIN => {
                self.new_admin = id == NEW_ADMIN;
                return None;
            }
            MINE => {
                crate::go(win, crate::SEC_ACCOUNT);
                return None;
            }
            id if (BOX..BOX + 3).contains(&id) => {
                self.form.focus = Some(id - BOX);
                return None;
            }
            id if (OPEN..ON).contains(&id) => {
                let name = self.people().get(id - OPEN)?.name.clone();
                self.stop();
                self.groups_open = false;
                self.open = (self.open.as_ref() != Some(&name)).then_some(name);
                return None;
            }
            id if (ON..GROUP).contains(&id) => {
                let p = self.people().get(id - ON)?.clone();
                if !self.armed.click(id, win) {
                    return warn(match p.built_in {
                        true => {
                            "Windows' own accounts are known to everybody who attacks a PC, and \
                             may have no password. Click again to turn it on."
                        }
                        false => "Whoever knows its password can sign in again. Click again.",
                    });
                }
                let me = self.me.clone();
                let good = format!("{} can sign in", p.shown());
                self.have_done(&["enable", &p.name, &me, "1"], good);
                return None;
            }
            _ => {}
        }
        // The rest is about the open account.
        let p = self.opened()?.clone();
        let me = self.me.clone();
        let refused = |c| may(self.people(), &p, c).err();
        match id {
            STANDARD if p.admin => {
                if let Some(why) = refused(Change::MakeStandard) {
                    return warn(why);
                }
                let good = format!("{} is a standard user now", p.shown());
                self.have_done(&["admin", &p.name, &me, "0"], good);
            }
            ADMIN if !p.admin => {
                if !self.armed.click(id, win) {
                    return warn(EVERYTHING);
                }
                let good = format!("{} is an administrator now", p.shown());
                self.have_done(&["admin", &p.name, &me, "1"], good);
            }
            FULL_NAME => self.edit(Editing::FullName, p.shown()),
            SIGN_IN_NAME => self.edit(Editing::SignInName, &p.name),
            PASSWORD => self.edit(Editing::Password, ""),
            MUST_CHANGE => {
                let good = match p.must_change {
                    true => "It keeps its password",
                    false => "It is asked for a new password when it signs in",
                };
                let yes = bit(!p.must_change);
                self.have_done(&["must-change", &p.name, yes], good.into());
            }
            LET_IN => {
                self.have_done(&["enable", &p.name, &me, "1"], "It can sign in".into());
            }
            GROUPS => self.groups_open = !self.groups_open,
            OFF => {
                if let Some(why) = refused(Change::Disable) {
                    return warn(why);
                }
                if !self.armed.click(id, win) {
                    return warn("Nobody can sign in with it then. Click again to turn it off.");
                }
                let good = format!("{} was turned off", p.shown());
                self.open = None;
                self.have_done(&["enable", &p.name, &me, "0"], good);
            }
            REMOVE | REMOVE_FILES => {
                if let Some(why) = refused(Change::Remove) {
                    return warn(why);
                }
                let files = id == REMOVE_FILES;
                if !self.armed.click(id, win) {
                    return warn(match files {
                        true => {
                            "The account, its documents, pictures and settings are deleted and \
                             can't be brought back. Click again to do it."
                        }
                        false => {
                            "The account and its saved passwords can't be brought back; its \
                             files stay. Click again to remove it."
                        }
                    });
                }
                let good = format!("{} was removed", p.shown());
                self.open = None;
                self.have_done(&["remove", &p.name, &me, bit(files)], good);
            }
            id if id >= GROUP => {
                let g = self.groups.get(id - GROUP)?.clone();
                let yes = !p.groups.contains(&g.name);
                let admins = people::administrators() == Some(g.name.clone());
                if admins
                    && !yes
                    && let Some(why) = refused(Change::MakeStandard)
                {
                    return warn(why);
                }
                // What a group may do, its members may.
                if yes && !self.armed.click(id, win) {
                    return match admins {
                        true => warn(EVERYTHING),
                        false => warn(&format!(
                            "{} may then do what the group {} may. Click again to add it.",
                            p.shown(),
                            g.name
                        )),
                    };
                }
                let good = match yes {
                    true => format!("{} is in {} now", p.shown(), g.name),
                    false => format!("{} is no longer in {}", p.shown(), g.name),
                };
                self.have_done(&["group", &p.name, &me, &g.name, bit(yes)], good);
            }
            _ => {}
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => {
                // Tab stays among the boxes that show.
                let f = self.form.focus;
                self.form.focus = match self.editing {
                    Editing::Password if f == Some(NAME) => Some(NEW),
                    Editing::FullName | Editing::SignInName => Some(NAME),
                    _ => f,
                };
                Some(None)
            }
            // What takes a second click is saved with the button.
            Typed::Done => Some(self.save(None)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_an_account_is() {
        let mut p = Person {
            admin: true,
            me: true,
            ..Default::default()
        };
        assert_eq!(
            about(&p),
            "Administrator \u{B7} Local account \u{B7} Signed in"
        );
        p.me = false;
        p.online = Some(("anna@example.com".into(), "MicrosoftAccount".into()));
        assert!(about(&p).contains("Microsoft account anna@example.com"));
        assert!(about(&p).ends_with("Never signed in"));
    }
}
