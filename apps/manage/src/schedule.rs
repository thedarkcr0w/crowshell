//! Scheduled tasks: what Task Scheduler shows. The tasks by folder, when each runs and how
//! that went, in words; running, ending, turning off and deleting one.

use std::collections::{BTreeSet, HashSet};

use crow_render::{Color, Rect, Renderer};
use crow_theme::{ACCENT, AMBER, GREEN, MUTED};
use crow_ui::menu::Entry;
use crow_ui::table::{self, Col, Key, Row, Table};
use crow_win32::Win;
use crow_win32::msg::{VK_DOWN, VK_ESCAPE, VK_NEXT, VK_PRIOR, VK_UP};
use crow_win32::tasksched::{self, State, Task, result_words};

use crate::kit::{
    self, Armed, Cx, Field, GAP, Id, Kind, Note, PANE_W, Pane, Tree, TreeRow, Typed, Ui, Worker,
    button,
};
use crate::{Page, Tool};

const TREE: u16 = 20; // and 21, its chevrons
const CTL: u16 = 22;
const C_SEARCH: usize = 0;
const C_HIDDEN: usize = 1;
const C_FAILED: usize = 2;
const C_RUN: usize = 3;
const C_POWER: usize = 4;
const C_DELETE: usize = 5;
const C_COPY: usize = 6;
const C_OLD: usize = 7;

const TREE_W: f32 = 200.0;
/// Keys of the tree that are not folders: the tasks of apps, and all.
const APPS: &str = "*apps";
const ALL: &str = "*all";
/// Where Windows keeps its own.
const WINDOWS: &str = r"\Microsoft\Windows";

enum Reply {
    List(Result<Vec<Task>, String>),
    Done(Note),
}

pub struct Schedule {
    worker: Worker<Reply>,
    list: Vec<Task>,
    error: Option<String>,
    first: bool,
    hidden: bool,
    failed: bool,
    tree: Tree,
    folders: Vec<String>,
    open: HashSet<String>,
    search: Field,
    table: Table,
    area: Rect,
    pane: Pane,
    armed: Armed,
    note: Option<Note>,
}

fn of_windows(folder: &str) -> bool {
    folder == WINDOWS || folder.starts_with(&format!("{WINDOWS}\\"))
}

/// Whether `folder` is `parent` or in it.
fn within(folder: &str, parent: &str) -> bool {
    parent == "\\"
        || folder == parent
        || (folder.starts_with(parent) && folder[parent.len()..].starts_with('\\'))
}

fn bad(t: &Task) -> bool {
    t.last.is_some() && t.state != State::Running && result_words(t.result).1
}

fn state_words(t: &Task) -> (String, Color) {
    match t.state {
        State::Running => ("Running now".into(), ACCENT),
        State::Queued => ("Waiting to run".into(), ACCENT),
        State::Off => ("Turned off".into(), MUTED),
        _ if bad(t) => (
            format!("The last run: {}.", result_words(t.result).0),
            AMBER,
        ),
        _ if t.last.is_none() => ("Ready. It has not run yet.".into(), GREEN),
        _ => ("Ready. The last run worked.".into(), GREEN),
    }
}

/// An account a task runs as, for people.
fn account(a: &str) -> String {
    match a {
        "S-1-5-18" | "SYSTEM" | r"NT AUTHORITY\SYSTEM" => "Windows (SYSTEM)".into(),
        "S-1-5-19" | "LOCAL SERVICE" | r"NT AUTHORITY\LOCAL SERVICE" => {
            "Windows (local service)".into()
        }
        "S-1-5-20" | "NETWORK SERVICE" | r"NT AUTHORITY\NETWORK SERVICE" => {
            "Windows (network service)".into()
        }
        "S-1-5-32-544" | "Administrators" | r"BUILTIN\Administrators" => {
            "Whichever administrator is signed in".into()
        }
        "S-1-5-32-545" | "Users" | r"BUILTIN\Users" => "Whoever is signed in".into(),
        "S-1-5-4" | "INTERACTIVE" | r"NT AUTHORITY\INTERACTIVE" => "Whoever is signed in".into(),
        "S-1-5-11" | "Authenticated Users" => "Whoever is signed in".into(),
        "S-1-1-0" | "Everyone" => "Anyone".into(),
        other => other.into(),
    }
}

impl Schedule {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        let col = |title, width, desc_first| Col {
            title,
            width,
            right: false,
            desc_first,
        };
        let cols = vec![
            col("Task", 0.0, false),
            col("When it runs", 190.0, false),
            col("Next run", 140.0, false),
            col("Last run", 140.0, true),
            col("Result", 120.0, false),
        ];
        let mut table = Table::new(r, cols, 0, false)?;
        table.own_pane = true;
        let mut tree = Tree::new(TREE);
        tree.selected = Some(APPS.into());
        Ok(Self {
            worker: Worker::new(),
            list: Vec::new(),
            error: None,
            first: true,
            hidden: false,
            failed: false,
            tree,
            folders: Vec::new(),
            open: HashSet::from(["\\".to_string()]),
            search: Field::default(),
            table,
            area: Rect::default(),
            pane: Pane::default(),
            armed: Armed::default(),
            note: None,
        })
    }

    fn folder(&self) -> &str {
        self.tree.selected.as_deref().unwrap_or(APPS)
    }

    fn in_folder(t: &Task, folder: &str) -> bool {
        match folder {
            APPS => !of_windows(&t.folder),
            ALL => true,
            f => within(&t.folder, f),
        }
    }

    /// Lays out the folders: after the list changed or one was opened.
    fn arrange(&mut self) {
        let mut all: BTreeSet<String> = BTreeSet::new();
        for t in &self.list {
            let mut f = t.folder.as_str();
            all.insert(f.to_string());
            while let Some((up, _)) = f.rsplit_once('\\') {
                f = if up.is_empty() { "\\" } else { up };
                all.insert(f.to_string());
                if f == "\\" {
                    break;
                }
            }
        }
        // Parents come before children, whatever else their names sort by.
        let mut paths: Vec<String> = all.into_iter().collect();
        paths.sort_by_key(|p| p.to_lowercase().replace('\\', "\u{1}"));
        let count = |f: &str| {
            let shown = |t: &&Task| Self::in_folder(t, f) && (self.hidden || !t.hidden);
            let n = self.list.iter().filter(shown).count();
            n.to_string()
        };
        let row = |key: &str, label: &str, glyph, depth, open| TreeRow {
            key: key.into(),
            depth,
            open,
            glyph: Some((glyph, ACCENT)),
            label: label.into(),
            right: count(key),
            right_color: MUTED,
            dim: false,
        };
        let mut rows = vec![
            row(APPS, "Apps", '\u{E71D}', 0, None),
            row(ALL, "All tasks", '\u{E823}', 0, None),
        ];
        let mut keys = vec![APPS.to_string(), ALL.to_string()];
        for p in &paths {
            let parents_open = {
                let mut f = p.as_str();
                let mut yes = true;
                while f != "\\" {
                    let up = f.rsplit_once('\\').map_or("", |x| x.0);
                    f = if up.is_empty() { "\\" } else { up };
                    yes &= self.open.contains(f);
                }
                yes
            };
            if !parents_open {
                continue;
            }
            let has = paths.iter().any(|c| c != p && within(c, p));
            let (label, depth) = match p.as_str() {
                "\\" => ("Folders", 0),
                f => (
                    f.rsplit('\\').next().unwrap_or(f),
                    f.matches('\\').count() as u16,
                ),
            };
            let open = has.then(|| self.open.contains(p));
            rows.push(row(p, label, '\u{E8B7}', depth, open));
            keys.push(p.clone());
        }
        self.tree.rows = rows;
        self.folders = keys;
    }

    /// Fills the table with the tasks of the folder.
    fn fill(&mut self) {
        let folder = self.folder().to_string();
        let time = |t: Option<u64>| t.map(kit::when).unwrap_or_default();
        let rows = self
            .list
            .iter()
            .filter(|t| {
                Self::in_folder(t, &folder)
                    && (self.hidden || !t.hidden)
                    && (!self.failed || bad(t))
            })
            .map(|t| {
                let when = match t.when.len() {
                    0 => "When it is asked to".to_string(),
                    1 => t.when[0].clone(),
                    n => format!("{} (and {} more)", t.when[0], n - 1),
                };
                let result = match (t.state, t.last) {
                    (State::Running, _) => "Running".into(),
                    (_, None) => String::new(),
                    _ => result_words(t.result).0,
                };
                let dot = match t.state {
                    State::Running | State::Queued => ACCENT,
                    State::Off => MUTED,
                    _ if bad(t) => AMBER,
                    _ => GREEN,
                };
                let next = t.next.filter(|_| t.state != State::Off);
                Row {
                    key: t.path.clone(),
                    sort: vec![
                        Key::Text(t.name.to_lowercase()),
                        Key::Text(when.to_lowercase()),
                        // Those that do not run again come last.
                        Key::Num(next.map_or(i64::MAX, |t| t as i64)),
                        Key::Num(t.last.unwrap_or(0) as i64),
                        Key::Text(result.clone()),
                    ],
                    search: format!(
                        "{} {} {} {} {}",
                        t.path,
                        t.author,
                        t.description,
                        when,
                        t.does.join(" ")
                    )
                    .to_lowercase(),
                    cells: vec![t.name.clone(), when, time(next), time(t.last), result],
                    dot: Some(dot),
                    icon: None,
                }
            })
            .collect();
        self.table.set_rows(rows);
        self.table.set_query(&self.search.text);
        if self.table.selected_row().is_none() {
            self.table.selected = None;
        }
        self.show_selected();
    }

    fn selected(&self) -> Option<&Task> {
        let k = self.table.selected.as_ref()?;
        self.list.iter().find(|t| &t.path == k)
    }

    fn show_selected(&mut self) {
        let Some(t) = self.selected().cloned() else {
            return;
        };
        let sub = match t.folder.as_str() {
            "\\" => "Task".to_string(),
            f => format!("In {}", f.trim_start_matches('\\').replace('\\', " / ")),
        };
        let mut p = Pane::new(t.name.clone(), sub);
        let (words, color) = state_words(&t);
        p.status = Some((color, words));
        p.body = t.description.clone();
        p.fact(
            "When it runs",
            if t.when.is_empty() {
                "When it is asked to".into()
            } else {
                t.when.join("\n")
            },
        );
        p.fact("What it does", t.does.join("\n"));
        let time = |t: Option<u64>| t.map(kit::when).unwrap_or_default();
        p.fact("Next run", time(t.next.filter(|_| t.state != State::Off)));
        p.fact("Last run", time(t.last));
        if t.last.is_some() {
            let (words, _) = result_words(t.result);
            p.fact("Result", words);
        }
        let mut who = account(&t.runs_as);
        if t.highest && !who.is_empty() {
            who.push_str(", with administrator rights");
        }
        p.fact("Runs as", who);
        p.fact("Made by", t.author.clone());
        let on = |glyph, label, id, kind| button(Some(glyph), label, Id::Ctl(CTL, id), kind);
        if t.state == State::Running {
            p.buttons.push(on('\u{E71A}', "End", C_RUN, Kind::Normal));
        } else if t.state != State::Off {
            p.buttons
                .push(on('\u{E768}', "Run now", C_RUN, Kind::Primary));
        }
        p.buttons.push(if t.state == State::Off {
            on('\u{E7E8}', "Turn on", C_POWER, Kind::Primary)
        } else {
            self.armed.button(
                '\u{E7E8}',
                "Turn off",
                &["Really turn off?"],
                &format!("off {}", t.path),
                Id::Ctl(CTL, C_POWER),
            )
        });
        p.buttons.push(self.armed.button(
            '\u{E74D}',
            "Delete",
            &["Really delete?"],
            &format!("delete {}", t.path),
            Id::Ctl(CTL, C_DELETE),
        ));
        p.buttons.push(on('\u{E8C8}', "Copy", C_COPY, Kind::Normal));
        p.buttons
            .push(on('\u{E8A7}', "Task Scheduler", C_OLD, Kind::Normal));
        self.pane.show(p);
    }

    /// Changes the selected task on a worker, then reads them all again.
    fn change(
        &mut self,
        win: Option<Win>,
        did: &'static str,
        could_not: &'static str,
        f: fn(&str) -> crow_win32::Result<()>,
    ) {
        let Some(t) = self.selected() else { return };
        let (path, name) = (t.path.clone(), t.name.clone());
        self.worker.act(win, move |send| {
            send(Reply::Done(match f(&path) {
                Ok(()) => Note::Info(format!("{did} {name}.")),
                Err(e) => Note::failed(&format!("{could_not} {name}"), &e),
            }));
            send(Reply::List(tasksched::list().map_err(|e| e.message())));
        });
    }

    fn act(&mut self, id: usize, cx: &Cx<'_>) {
        let Some(t) = self.selected() else { return };
        let (path, state) = (t.path.clone(), t.state);
        match id {
            C_RUN if state == State::Running => {
                self.change(cx.win, "Ended", "Can't end", tasksched::end);
            }
            C_RUN => self.change(cx.win, "Started", "Can't start", tasksched::run),
            C_POWER if state == State::Off => {
                self.change(cx.win, "Turned on", "Can't turn on", |p| {
                    tasksched::set_enabled(p, true)
                });
            }
            C_POWER => {
                if self.armed.press(&format!("off {path}"), 2) {
                    self.change(cx.win, "Turned off", "Can't turn off", |p| {
                        tasksched::set_enabled(p, false)
                    });
                }
            }
            C_DELETE => {
                if self.armed.press(&format!("delete {path}"), 2) {
                    self.change(cx.win, "Deleted", "Can't delete", tasksched::delete);
                }
            }
            C_COPY => self.note = self.pane.copy(cx),
            _ => {}
        }
        self.show_selected();
    }

    fn select_folder(&mut self, i: usize, chevron: bool) {
        let Some(key) = self.folders.get(i).cloned() else {
            return;
        };
        let has = self.tree.rows[i].open.is_some();
        let again = self.tree.selected.as_ref() == Some(&key);
        if has && (chevron || again) {
            if !self.open.remove(&key) {
                self.open.insert(key.clone());
            }
            self.arrange();
        }
        if !chevron {
            self.tree.selected = Some(key);
            self.fill();
        }
    }
}

impl Tool for Schedule {
    fn refresh(&mut self, win: Option<Win>) {
        self.worker.run(win, |send| {
            send(Reply::List(tasksched::list().map_err(|e| e.message())));
        });
    }

    fn poll(&mut self, _win: Option<Win>) {
        for r in self.worker.poll() {
            self.first = false;
            match r {
                Reply::List(Ok(list)) => {
                    self.error = None;
                    self.list = list;
                    self.arrange();
                    self.fill();
                }
                Reply::List(Err(e)) => self.error = Some(e),
                Reply::Done(note) => self.note = Some(note),
            }
        }
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>, page: Page) {
        if self.armed.waiting() {
            self.show_selected();
        }
        let bar = page.bar;
        let w = 240.0_f32.min(bar.w);
        let field = Rect::new(bar.right() - w, bar.y, w, bar.h);
        let toggle = |g, label, id, on| button(Some(g), label, Id::Ctl(CTL, id), Kind::Toggle(on));
        let buttons = [
            toggle('\u{E7BA}', "Failed", C_FAILED, self.failed),
            toggle('\u{E7B3}', "Hidden", C_HIDDEN, self.hidden),
        ];
        ui.buttons_right(field.x - 8.0, bar.y, bar.h, &buttons);
        let id = Id::Ctl(CTL, C_SEARCH);
        self.search
            .draw(ui, field, id, true, Some('\u{E721}'), "Search tasks");

        let b = page.body;
        let chosen = self.selected().is_some();
        let tree = Rect::new(b.x, b.y, TREE_W, b.h);
        let x = tree.right() + GAP;
        let right = if chosen {
            b.right() - PANE_W - GAP
        } else {
            b.right()
        };
        let list = Rect::new(x, b.y, right - x, b.h);
        self.area = list;
        if let Some(e) = &self.error {
            ui.empty(b, &format!("Windows does not list its tasks: {e}"));
            self.area = Rect::default();
            return;
        }
        if self.first {
            ui.empty(b, "Reading the tasks…");
            return;
        }
        self.tree.draw(ui, tree);
        ui.table(&mut self.table, list);
        if chosen {
            let pane = Rect::new(list.right() + GAP, b.y, PANE_W, b.h);
            self.pane.draw(ui, pane);
        }
    }

    fn table_hit(&self, x: f32, y: f32) -> Option<table::Hit> {
        self.table.hit(self.area, None, x, y)
    }

    fn click(&mut self, id: Id, cx: &Cx<'_>) {
        match id {
            Id::Table(h) => {
                self.armed.clear();
                self.table.click(h);
                self.show_selected();
            }
            Id::Ctl(TREE, i) => self.select_folder(i, false),
            Id::Ctl(k, i) if k == TREE + 1 => self.select_folder(i, true),
            Id::Ctl(CTL, C_SEARCH) => self.search.click(cx),
            Id::Ctl(CTL, C_HIDDEN) => {
                self.hidden = !self.hidden;
                self.arrange();
                self.fill();
            }
            Id::Ctl(CTL, C_FAILED) => {
                self.failed = !self.failed;
                self.fill();
            }
            Id::Ctl(CTL, C_OLD) => {
                if let Err(e) = crow_win32::shell::console("taskschd.msc") {
                    self.note = Some(Note::failed("Can't open Task Scheduler", &e));
                }
            }
            Id::Ctl(CTL, i) => self.act(i, cx),
            _ => {}
        }
    }

    fn menu_key(&self) -> Option<(Id, (f32, f32))> {
        let (h, at) = self.table.selected_at(self.area)?;
        Some((Id::Table(h), at))
    }

    fn menu(&mut self, id: Id, _cx: &Cx<'_>) -> Vec<Entry> {
        let Id::Table(h @ table::Hit::Row(_)) = id else {
            return Vec::new();
        };
        let before = self.table.selected.take();
        self.table.click(h);
        if before != self.table.selected {
            self.armed.clear();
        }
        self.show_selected();
        let Some(t) = self.selected() else {
            return Vec::new();
        };
        let item = |id, glyph, label: &str, danger| Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger,
        };
        let mut v = vec![Entry::Header(t.name.clone())];
        match t.state {
            State::Running => v.push(item(C_RUN, '\u{E71A}', "End", false)),
            State::Off => {}
            _ => v.push(item(C_RUN, '\u{E768}', "Run now", false)),
        }
        if t.state == State::Off {
            v.push(item(C_POWER, '\u{E7E8}', "Turn on", false));
        } else {
            v.push(item(C_POWER, '\u{E7E8}', "Turn off…", true));
        }
        v.push(item(C_DELETE, '\u{E74D}', "Delete…", true));
        v.push(Entry::Separator);
        v.push(item(C_COPY, '\u{E8C8}', "Copy", false));
        v
    }

    fn pick(&mut self, id: usize, cx: &Cx<'_>) {
        self.act(id, cx);
    }

    fn key(&mut self, vk: u16, _ctrl: bool, shift: bool, _cx: &Cx<'_>) -> bool {
        let step = match vk {
            k if k == VK_DOWN.0 => 1,
            k if k == VK_UP.0 => -1,
            k if k == VK_NEXT.0 => 14,
            k if k == VK_PRIOR.0 => -14,
            _ => 0,
        };
        if step != 0 {
            self.armed.clear();
            self.table.step(step, self.area);
            self.show_selected();
            return true;
        }
        if vk == VK_ESCAPE.0 {
            if self.search.text.is_empty() {
                self.table.selected = None;
            }
            self.search.set("");
            self.table.set_query("");
            return true;
        }
        self.search.key(vk, shift) != Typed::No
    }

    fn char(&mut self, c: char, cx: &Cx<'_>) -> bool {
        let t = self.search.char(c, cx.win);
        if t == Typed::Changed {
            self.table.set_query(&self.search.text);
        }
        t != Typed::No
    }

    fn wheel(&mut self, notches: f32, x: f32, y: f32) {
        let in_pane = self.selected().is_some() && self.pane.wheel(notches, x, y);
        if !in_pane && !self.tree.wheel(notches, x, y) {
            self.table.wheel(notches, self.area);
        }
    }

    fn footer(&self) -> String {
        if self.first {
            return String::new();
        }
        let mut s = kit::count(self.table.total(), "task", "tasks");
        if !crow_win32::elevation::elevated() {
            s.push_str(". Some are only shown to administrators.");
        }
        s
    }

    fn note(&mut self) -> &mut Option<Note> {
        &mut self.note
    }

    fn waiting(&self) -> bool {
        self.armed.waiting()
    }

    fn pane_text(&self, line: Option<usize>) -> Option<String> {
        match line {
            Some(i) => self.pane.facts.get(i).map(|f| f.1.clone()),
            None => Some(self.pane.as_text()),
        }
    }

    fn demo(&mut self) {
        if std::env::var_os("CROWSHELL_SNAPSHOT_ALL").is_some() {
            self.open.insert(r"\Microsoft".into());
            self.tree.selected = Some(ALL.into());
            self.arrange();
            self.fill();
        } else {
            self.table.step(0, Rect::new(0.0, 0.0, 400.0, 600.0));
            self.show_selected();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_contain_folders() {
        assert!(within(r"\Microsoft\Windows", r"\Microsoft"));
        assert!(within(r"\Microsoft", r"\Microsoft"));
        assert!(!within(r"\Microsoft Office", r"\Microsoft"));
        assert!(within(r"\Anything", "\\"));
        assert!(of_windows(r"\Microsoft\Windows\Defrag"));
        assert!(!of_windows(r"\Microsoft\Office"));
    }
}
