//! The Security page: the owner, and who may do what, in words. An account's own rule is
//! changed with a click and a second one that confirms it.

use std::path::Path;

use crow_render::Rect;
use crow_theme::window::{CARD_HOVER, SELECTED};
use crow_theme::{AMBER, FAINT, MUTED, RED, TEXT};
use crow_ui::field::Field;
use crow_ui::kit::{Kind as Look, Ui, button};
use crow_win32::security::{self, Access, Account, Rule, Security};

use super::{Id as Place, Jobs, M, News, Props, fact, failed, rule};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    /// Account number so many of the list.
    Who(usize),
    Give(Access),
    Sure,
    No,
    Add,
    AddNow,
}

#[derive(Default)]
pub struct Safety {
    pub rules: Option<Result<Security, String>>,
    pub busy: bool,
    picked: Option<Account>,
    /// What is to be confirmed.
    ask: Option<(Account, Access)>,
    pub add: Field,
}

/// Choices for an account, and what they are called.
const CHOICES: [(Access, &str); 5] = [
    (Access::Read, "Read"),
    (Access::Change, "Change"),
    (Access::Full, "Everything"),
    (Access::Deny, "Nothing at all"),
    (Access::Nothing, "No own rule"),
];

/// An account with a word about where it is from.
fn full_name(a: &Account) -> String {
    if a.name == a.sid && a.sid.len() > 10 {
        // Deleted, or another PC's.
        return format!("Unknown account (…{})", &a.sid[a.sid.len() - 10..]);
    }
    match a.domain.as_str() {
        "" | "BUILTIN" | "NT AUTHORITY" => a.name.clone(),
        d if a.name.is_empty() => d.to_string(),
        d => format!("{} ({d})", a.name),
    }
}

impl Safety {
    /// Reads the rules, when they have not been read.
    pub fn start(&mut self, jobs: &Jobs, path: &Path) {
        if self.rules.is_some() {
            return;
        }
        let path = path.to_path_buf();
        jobs.run(move |tell| {
            let r = security::read(&path).map_err(|e| failed("Can't read the rules", &e));
            tell(News::Rules(r));
        });
    }

    fn security(&self) -> Option<&Security> {
        self.rules.as_ref()?.as_ref().ok()
    }

    /// The accounts with rules, and their rules.
    fn accounts(&self) -> Vec<(&Account, Vec<&Rule>)> {
        let mut out: Vec<(&Account, Vec<&Rule>)> = Vec::new();
        for r in self.security().map_or(&[][..], |s| &s.rules) {
            match out.iter_mut().find(|(a, _)| a.sid == r.who.sid) {
                Some((_, rules)) => rules.push(r),
                None => out.push((&r.who, vec![r])),
            }
        }
        out
    }
}

/// What an account's rules amount to.
fn words_of(rules: &[&Rule]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in rules {
        let what = security::words(r.mask);
        let mut t = match (r.allow, what) {
            (true, w) => w.to_string(),
            (false, "Full control") => "May do nothing at all".into(),
            (false, w) => format!("May not: {}", w.to_lowercase()),
        };
        if r.below_only {
            t.push_str(" (only what is inside)");
        }
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

impl Props {
    pub(super) fn draw_safety(&mut self, ui: &mut Ui<'_, '_, Place>, top: f32) -> f32 {
        let (w, _) = ui.size();
        let right = w - M;
        let mut y = top;
        let s = &mut self.safety;
        let place = Place::Safety;
        match &s.rules {
            None => {
                let at = Rect::new(M, y, right - M, 20.0);
                ui.text("Reading…", &ui.st.body, at, MUTED);
                return y + 30.0;
            }
            Some(Err(e)) => {
                let at = Rect::new(M, y, right - M, 60.0);
                return y + ui.wrapped(e, &ui.st.wrap, at, RED);
            }
            Some(Ok(s)) => {
                let owner = s.owner.as_ref().map_or("Nobody known".into(), full_name);
                y += fact(ui, y, "Owner", &owner, right);
                if s.open {
                    y += fact(
                        ui,
                        y,
                        "Rules",
                        "There are none: everyone may do everything.",
                        right,
                    );
                }
                if s.protected {
                    let t = "Rules of the folder above don't count here.";
                    let at = Rect::new(M, y, right - M, 20.0);
                    ui.text(t, &ui.st.small, at, FAINT);
                    y += 24.0;
                }
            }
        }
        rule(ui, y);
        y += 8.0;
        for (i, (who, rules)) in s.accounts().into_iter().enumerate() {
            let lines = words_of(&rules);
            let h = 28.0 + lines.len() as f32 * 18.0;
            let r = Rect::new(M - 8.0, y, right - M + 16.0, h);
            let id = place(Id::Who(i));
            if s.picked.as_ref().is_some_and(|p| p.sid == who.sid) {
                ui.c.fill_round_rect(r, 8.0, SELECTED);
            } else if ui.hot(id) {
                ui.c.fill_round_rect(r, 8.0, CARD_HOVER);
            }
            ui.hit(r, id);
            let group = rules.iter().any(|r| r.who.domain == "BUILTIN");
            let glyph = if group { '\u{E716}' } else { '\u{E77B}' };
            let at = Rect::new(M, y + 5.0, 22.0, 22.0);
            ui.glyph(glyph, &ui.st.glyph, at, MUTED);
            let at = Rect::new(M + 32.0, y + 5.0, right - M - 130.0, 20.0);
            ui.text(&full_name(who), &ui.st.strong, at, TEXT);
            let own = rules.iter().any(|r| !r.inherited);
            let tag = if own {
                "its own rule"
            } else {
                "from the folder"
            };
            let at = Rect::new(right - 110.0, y + 5.0, 110.0, 20.0);
            ui.text(tag, &ui.st.small_r, at, FAINT);
            for (k, t) in lines.iter().enumerate() {
                let color = if t.starts_with("May ") { RED } else { MUTED };
                let at = Rect::new(M + 32.0, y + 24.0 + k as f32 * 18.0, right - M - 32.0, 18.0);
                ui.text(t, &ui.st.small, at, color);
            }
            y += h + 2.0;
        }
        y += 6.0;
        rule(ui, y);
        y += 14.0;
        if s.busy {
            let at = Rect::new(M, y, right - M, 24.0);
            ui.text("Changing the rules…", &ui.st.body, at, MUTED);
            y += 36.0;
        } else if let Some((who, access)) = &s.ask {
            let name = full_name(who);
            let t = match access {
                Access::Read => format!("Let {name} read and run it?"),
                Access::Change => format!("Let {name} read, change and delete it?"),
                Access::Full => format!("Let {name} do everything with it?"),
                Access::Deny => format!(
                    "Keep {name} from doing anything with it? If you are one of them, that includes you."
                ),
                Access::Nothing => format!("Take away the rule {name} has here?"),
            };
            let color = if *access == Access::Deny { AMBER } else { TEXT };
            let at = Rect::new(M, y, right - M, 60.0);
            y += ui.wrapped(&t, &ui.st.wrap, at, color) + 10.0;
            let look = match access {
                Access::Deny => Look::Danger,
                _ => Look::Primary,
            };
            ui.buttons_left(
                M,
                y,
                30.0,
                &[
                    button(None, "Yes, change it", place(Id::Sure), look),
                    button(None, "No", place(Id::No), Look::Normal),
                ],
            );
            y += 42.0;
        } else if let Some(who) = &s.picked {
            let t = format!("{} may:", full_name(who));
            let at = Rect::new(M, y, right - M, 20.0);
            ui.text(&t, &ui.st.body, at, TEXT);
            let buttons = CHOICES.map(|(a, t)| button(None, t, place(Id::Give(a)), Look::Normal));
            ui.buttons_left(M, y + 28.0, 30.0, &buttons[..3]);
            ui.buttons_left(M, y + 64.0, 30.0, &buttons[3..]);
            y += 106.0;
        }
        let b = button(None, "Add", place(Id::AddNow), Look::Normal);
        let at = Rect::new(M, y, right - M - 76.0, 30.0);
        let id = place(Id::Add);
        let focused = self.focus == Some(id);
        let hint = "Another account: its name";
        s.add.draw(ui, at, id, focused, Some('\u{E77B}'), hint);
        ui.button(Rect::new(right - 68.0, y, 68.0, 30.0), &b);
        y + 36.0
    }

    pub(super) fn click_safety(&mut self, id: Id) {
        self.note = None;
        let s = &mut self.safety;
        match id {
            Id::Who(i) => {
                let who = s.accounts().get(i).map(|(a, _)| (*a).clone());
                s.picked = who;
                s.ask = None;
            }
            Id::Give(a) => s.ask = s.picked.clone().map(|who| (who, a)),
            Id::No => s.ask = None,
            Id::Sure => {
                let Some((who, access)) = s.ask.take() else {
                    return;
                };
                s.busy = true;
                let path = self.first().to_path_buf();
                self.jobs.run(move |tell| {
                    let r = security::set(&path, &who, access);
                    let r = r.map_err(|e| failed("Can't change the rules", &e));
                    tell(News::Ruled(r));
                });
            }
            Id::Add => {}
            Id::AddNow => match security::find(&s.add.text) {
                Ok(who) => {
                    s.picked = Some(who);
                    s.ask = None;
                    s.add.set("");
                }
                Err(_) => {
                    let t = format!("There is no account called \u{201C}{}\u{201D}", s.add.text);
                    self.note = Some((t, true));
                }
            },
        }
    }

    pub(super) fn demo_safety(&mut self) {
        self.click_safety(Id::Who(0));
    }
}
