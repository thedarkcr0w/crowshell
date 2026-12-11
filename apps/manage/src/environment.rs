//! Environment variables: yours and the PC's. Lists of folders such as Path are lists here,
//! with the folders that are missing marked. Nothing is written before Save.

use std::collections::HashMap;

use crow_render::{Color, Rect};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, FAINT, MUTED, TEXT};
use crow_ui::menu::Entry;
use crow_win32::Win;
use crow_win32::environment::{self, Scope, Variable};
use crow_win32::msg::{VK_DOWN, VK_ESCAPE, VK_RETURN, VK_TAB, VK_UP};
use crow_win32::startup::expand_env;

use crate::kit::{
    self, Armed, Cx, DOT, Field, GAP, Id, Kind, Note, Pane, Tree, TreeRow, Typed, Ui, Worker,
    button,
};
use crate::{Page, Tool};

const TREE: u16 = 40; // and 41, its chevrons
const CTL: u16 = 42;
const C_SEARCH: usize = 0;
const C_NEW_USER: usize = 1;
const C_NEW_SYSTEM: usize = 2;
const C_NAME: usize = 3;
const C_VALUE: usize = 4;
const C_SAVE: usize = 5;
const C_DISCARD: usize = 6;
const C_DELETE: usize = 7;
const C_EXPAND: usize = 8;
const C_LIST: usize = 9;
const C_ADD: usize = 10;
const C_UNDO: usize = 11;
const C_COPY: usize = 12;
const ITEM: u16 = 43;
const UP: u16 = 44;
const DOWN: u16 = 45;
const REMOVE: u16 = 46;

const LIST_W: f32 = 400.0;
const ITEM_H: f32 = 38.0;

/// What was read: the user's variables and the PC's.
type Both = (Result<Vec<Variable>, String>, Result<Vec<Variable>, String>);

enum Reply {
    List(Both),
    /// Which of these paths are there.
    There(HashMap<String, bool>),
    Saved(Note),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Search,
    Name,
    Value,
}

struct Editing {
    scope: Scope,
    /// What it was, unless it is new.
    original: Option<Variable>,
    name: Field,
    expand: bool,
    /// The whole value, or in a list the part being edited.
    value: Field,
    list: Option<Vec<String>>,
    /// The part of the list that is in `value`.
    current: Option<usize>,
}

impl Editing {
    fn new(scope: Scope, original: Option<Variable>) -> Self {
        let v = original.clone().unwrap_or(Variable {
            name: String::new(),
            value: String::new(),
            expand: false,
        });
        let list = is_list(&v).then(|| environment::split(&v.value));
        Self {
            scope,
            original,
            name: Field::with(&v.name),
            expand: v.expand,
            value: Field::with(if list.is_some() { "" } else { &v.value }),
            list,
            current: None,
        }
    }

    /// Takes the part being edited over into the list.
    fn commit(&mut self) {
        let (Some(list), Some(i)) = (&mut self.list, self.current.take()) else {
            return;
        };
        let text = self.value.text.trim().trim_matches('"').to_string();
        // Several at once, when pasted.
        let parts = environment::split(&text);
        if i < list.len() {
            list.splice(i..=i, parts);
        }
        self.value.set("");
    }

    fn edit(&mut self, i: usize) {
        if self.current == Some(i) {
            return;
        }
        let before = self.list.as_ref().map_or(0, Vec::len);
        let at = self.current;
        self.commit();
        let Some(list) = &self.list else { return };
        // Parts before this one may have become more or fewer.
        let moved = if at.is_some_and(|a| a < i) {
            i + list.len() - before.min(i + list.len())
        } else {
            i
        };
        if let Some(text) = list.get(moved) {
            self.value.set(text);
            self.current = Some(moved);
        }
    }

    fn variable(&self) -> Variable {
        let value = match &self.list {
            Some(l) => {
                let mut l = l.clone();
                if let Some(i) = self.current.filter(|&i| i < l.len()) {
                    l[i] = self.value.text.trim().to_string();
                }
                l.retain(|p| !p.is_empty());
                l.join(";")
            }
            None => self.value.text.clone(),
        };
        Variable {
            name: self.name.text.trim().to_string(),
            // A value with variables in it only works with them filled in.
            expand: self.expand,
            value,
        }
    }

    fn dirty(&self) -> bool {
        let now = self.variable();
        match &self.original {
            None => !now.name.is_empty() || !now.value.is_empty(),
            Some(o) => {
                let same = match &self.list {
                    Some(_) => environment::split(&o.value).join(";") == now.value,
                    None => o.value == now.value,
                };
                o.name != now.name || o.expand != now.expand || !same
            }
        }
    }
}

/// Whether a variable is a list of folders or the like.
fn is_list(v: &Variable) -> bool {
    let n = v.name.to_lowercase();
    n == "path" || n == "pathext" || n == "psmodulepath" || environment::split(&v.value).len() > 1
}

/// Whether a part of a list is a folder: "C:\..." or "%SystemRoot%\...".
fn is_path(s: &str) -> bool {
    let b = s.as_bytes();
    s.starts_with('%') || s.starts_with(r"\\") || (b.len() > 2 && b[1] == b':')
}

pub struct Environment {
    worker: Worker<Reply>,
    user: Vec<Variable>,
    system: Vec<Variable>,
    errors: Vec<String>,
    first: bool,
    search: Field,
    focus: Focus,
    tree: Tree,
    /// The variable of each row; none for headings.
    rows: Vec<Option<(Scope, usize)>>,
    editing: Option<Editing>,
    scroll: f32,
    items: Rect,
    there: HashMap<String, bool>,
    /// What to write to take the last change back.
    undo: Option<(Scope, String, Option<Variable>)>,
    armed: Armed,
    note: Option<Note>,
}

impl Environment {
    pub fn new() -> Self {
        Self {
            worker: Worker::new(),
            user: Vec::new(),
            system: Vec::new(),
            errors: Vec::new(),
            first: true,
            search: Field::default(),
            focus: Focus::Search,
            tree: Tree::new(TREE),
            rows: Vec::new(),
            editing: None,
            scroll: 0.0,
            items: Rect::default(),
            there: HashMap::new(),
            undo: None,
            armed: Armed::default(),
            note: None,
        }
    }

    fn of(&self, scope: Scope) -> &[Variable] {
        match scope {
            Scope::User => &self.user,
            Scope::System => &self.system,
        }
    }

    fn arrange(&mut self) {
        let q = self.search.text.to_lowercase();
        let mut rows = Vec::new();
        let mut refs = Vec::new();
        for (scope, title, glyph) in [
            (Scope::User, "Yours", '\u{E77B}'),
            (Scope::System, "The whole PC's", '\u{E977}'),
        ] {
            let all = self.of(scope);
            rows.push(TreeRow {
                key: title.into(),
                depth: 0,
                open: None,
                glyph: Some((glyph, ACCENT)),
                label: title.into(),
                right: all.len().to_string(),
                right_color: MUTED,
                dim: true,
            });
            refs.push(None);
            for (i, v) in all.iter().enumerate() {
                if !q.is_empty()
                    && !v.name.to_lowercase().contains(&q)
                    && !v.value.to_lowercase().contains(&q)
                {
                    continue;
                }
                let missing = is_list(v)
                    && environment::split(&v.value)
                        .iter()
                        .any(|p| is_path(p) && self.there.get(p) == Some(&false));
                rows.push(TreeRow {
                    key: format!("{scope:?}:{}", v.name.to_lowercase()),
                    depth: 1,
                    open: None,
                    glyph: missing.then_some((DOT, AMBER)),
                    label: v.name.clone(),
                    right: if is_list(v) {
                        kit::count(environment::split(&v.value).len(), "entry", "entries")
                    } else {
                        v.value.clone()
                    },
                    right_color: MUTED,
                    dim: false,
                });
                refs.push(Some((scope, i)));
            }
        }
        self.tree.rows = rows;
        self.rows = refs;
    }

    /// Looks on a worker whether the folders in the lists are there.
    fn look(&mut self, win: Option<Win>) {
        let mut paths: Vec<String> = self
            .user
            .iter()
            .chain(&self.system)
            .filter(|v| is_list(v))
            .flat_map(|v| environment::split(&v.value))
            .collect();
        if let Some(l) = self.editing.as_ref().and_then(|e| e.list.as_ref()) {
            paths.extend(l.iter().cloned());
        }
        paths.retain(|p| is_path(p));
        paths.sort();
        paths.dedup();
        self.worker.run(win, move |send| {
            let there = paths
                .into_iter()
                .map(|p| {
                    let yes = std::path::Path::new(&expand_env(&p)).exists();
                    (p, yes)
                })
                .collect();
            send(Reply::There(there));
        });
    }

    /// Whether what is being edited may be left; says so otherwise.
    fn may_leave(&mut self) -> bool {
        match &self.editing {
            Some(e) if e.dirty() => {
                let name = e.variable().name;
                let name = if name.is_empty() {
                    "the new variable".into()
                } else {
                    name
                };
                self.note = Some(Note::Bad(format!("Save or discard {name} first.")));
                false
            }
            _ => true,
        }
    }

    fn select(&mut self, i: usize) {
        let Some(Some((scope, k))) = self.rows.get(i).copied() else {
            return;
        };
        let key = self.tree.rows[i].key.clone();
        if self.tree.selected.as_ref() == Some(&key) && self.editing.is_some() {
            return;
        }
        if !self.may_leave() {
            return;
        }
        self.tree.selected = Some(key);
        self.armed.clear();
        self.scroll = 0.0;
        self.editing = Some(Editing::new(scope, self.of(scope).get(k).cloned()));
        self.focus = Focus::Search;
    }

    fn start_new(&mut self, scope: Scope) {
        if self.may_leave() {
            self.tree.selected = None;
            self.editing = Some(Editing::new(scope, None));
            self.focus = Focus::Name;
        }
    }

    /// Writes on a worker, tells the programs, and reads everything again. `then` is what
    /// the variable was before, for Undo.
    fn write(
        &mut self,
        win: Option<Win>,
        did: String,
        then: Option<(Scope, String, Option<Variable>)>,
        f: impl FnOnce() -> crow_win32::Result<()> + Send + 'static,
    ) {
        self.undo = then;
        self.worker.act(win, move |send| {
            match f() {
                Ok(()) => {
                    send(Reply::Saved(Note::Info(did)));
                    send(Reply::List(read()));
                    environment::announce();
                }
                Err(e) => send(Reply::Saved(Note::failed("Can't save it", &e))),
            };
        });
    }

    /// Whether the rights to change a scope are there; says so otherwise.
    fn allowed(&mut self, scope: Scope) -> bool {
        let yes = scope == Scope::User || crow_win32::elevation::elevated();
        if !yes {
            self.note = Some(Note::Admin(
                "The whole PC's variables need administrator rights.".into(),
            ));
        }
        yes
    }

    fn save(&mut self, win: Option<Win>) {
        let Some(e) = &mut self.editing else { return };
        e.commit();
        let (scope, v, original) = (e.scope, e.variable(), e.original.clone());
        if !e.dirty() {
            return;
        }
        if v.name.is_empty() || v.name.contains('=') {
            self.note = Some(Note::Bad(
                "A variable needs a name, and one without \"=\".".into(),
            ));
            return;
        }
        let old_name = original.as_ref().map(|o| o.name.clone());
        let renamed = !old_name
            .as_ref()
            .is_some_and(|o| o.eq_ignore_ascii_case(&v.name));
        let taken = self
            .of(scope)
            .iter()
            .any(|x| x.name.eq_ignore_ascii_case(&v.name));
        if renamed && taken {
            self.note = Some(Note::Bad(format!("There is a {} already.", v.name)));
            return;
        }
        if !self.allowed(scope) {
            return;
        }
        // Taking a new name back would take two writes: no Undo for that.
        let then = (!renamed || original.is_none()).then(|| (scope, v.name.clone(), original));
        self.tree.selected = Some(format!("{scope:?}:{}", v.name.to_lowercase()));
        self.editing = None;
        let did = format!("Saved {}. Programs started from now on get it.", v.name);
        let name = v.name.clone();
        self.write(win, did, then, move || {
            environment::set(scope, &v)?;
            match old_name {
                Some(o) if !o.eq_ignore_ascii_case(&name) => environment::delete(scope, &o),
                _ => Ok(()),
            }
        });
    }

    fn delete(&mut self, win: Option<Win>) {
        let Some(e) = &self.editing else { return };
        let (scope, Some(o)) = (e.scope, e.original.clone()) else {
            return;
        };
        if !self.allowed(scope) || !self.armed.press(&format!("delete {}", o.name), 2) {
            return;
        }
        self.editing = None;
        self.tree.selected = None;
        let did = format!("Deleted {}.", o.name);
        let name = o.name.clone();
        let then = Some((scope, name.clone(), Some(o)));
        self.write(win, did, then, move || environment::delete(scope, &name));
    }

    fn take_back(&mut self, win: Option<Win>) {
        if !self.may_leave() {
            return;
        }
        let Some((scope, name, was)) = self.undo.take() else {
            return;
        };
        self.editing = None;
        let did = format!("{name} is as it was.");
        self.write(win, did, None, move || match was {
            Some(v) => environment::set(scope, &v),
            None => environment::delete(scope, &name),
        });
    }

    /// Opens the editor again for what is selected, after it was saved.
    fn reopen(&mut self) {
        if self.editing.is_none()
            && let Some(i) = self.tree.selected_at()
        {
            self.tree.selected = None;
            self.select(i);
        }
    }

    fn move_item(&mut self, i: usize, by: isize) {
        let Some(e) = &mut self.editing else { return };
        e.commit();
        if let Some(l) = &mut e.list {
            let to = i as isize + by;
            if i < l.len() && (0..l.len() as isize).contains(&to) {
                l.swap(i, to as usize);
            }
        }
    }

    fn draw_editor(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        let Some(e) = &mut self.editing else {
            let t = if self.first {
                "Reading the variables…"
            } else {
                "Select a variable to see and change it."
            };
            return Pane::draw_empty(ui, r, t);
        };
        ui.c.fill_round_rect(r, 12.0, CARD);
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, BORDER, 1.0);
        let (x, w) = (r.x + 18.0, r.w - 36.0);
        let dirty = e.dirty();
        let whose = match e.scope {
            Scope::User => "Yours: only for the programs you start",
            Scope::System => "The whole PC's: for everyone's programs",
        };
        let at = Rect::new(x, r.y + 14.0, w, 18.0);
        ui.text(whose, &st.small, at, MUTED);
        let at = Rect::new(x, r.y + 38.0, w, 34.0);
        let id = Id::Ctl(CTL, C_NAME);
        let focused = self.focus == Focus::Name;
        e.name.draw(ui, at, id, focused, None, "Name");

        let by = r.bottom() - 48.0;
        let on = |g, label, id, kind| button(Some(g), label, Id::Ctl(CTL, id), kind);
        let mut left = Vec::new();
        if e.original.is_some() {
            let what = format!("delete {}", e.original.as_ref().map_or("", |o| &o.name));
            let id = Id::Ctl(CTL, C_DELETE);
            left.push(
                self.armed
                    .button('\u{E74D}', "Delete", &["Really delete?"], &what, id),
            );
            left.push(on('\u{E8C8}', "Copy", C_COPY, Kind::Normal));
        }
        ui.buttons_left(x, by, 32.0, &left);
        let state = |yes, kind| if yes { kind } else { Kind::Off };
        let right = [
            button(
                None,
                "Discard",
                Id::Ctl(CTL, C_DISCARD),
                state(dirty || e.original.is_none(), Kind::Normal),
            ),
            on('\u{E74E}', "Save", C_SAVE, state(dirty, Kind::Primary)),
        ];
        ui.buttons_right(x + w, by, 32.0, &right);

        // How the value is meant.
        let ty = r.y + 84.0;
        let toggles = [
            button(
                None,
                "Fill in %variables%",
                Id::Ctl(CTL, C_EXPAND),
                Kind::Toggle(e.expand),
            ),
            button(
                None,
                "As a list",
                Id::Ctl(CTL, C_LIST),
                Kind::Toggle(e.list.is_some()),
            ),
        ];
        ui.buttons_left(x, ty, 28.0, &toggles);

        let top = ty + 42.0;
        let Some(list) = &e.list else {
            let at = Rect::new(x, top, w, 34.0);
            let id = Id::Ctl(CTL, C_VALUE);
            let focused = self.focus == Focus::Value;
            e.value.draw(ui, at, id, focused, None, "Value");
            if e.expand && e.value.text.contains('%') {
                let t = format!("Now: {}", expand_env(&e.value.text));
                let at = Rect::new(x, top + 44.0, w, 60.0);
                ui.text(&t, &st.wrap_small, at, MUTED);
            }
            return;
        };
        let add = button(Some('\u{E710}'), "Add", Id::Ctl(CTL, C_ADD), Kind::Normal);
        ui.buttons_right(x + w, ty, 28.0, &[add]);
        let view = Rect::new(x, top, w, by - 12.0 - top);
        self.items = view;
        let content = list.len() as f32 * ITEM_H;
        self.scroll = self.scroll.clamp(0.0, (content - view.h).max(0.0));
        let (scroll, n) = (self.scroll, list.len());
        let value = &mut e.value;
        let focused = self.focus == Focus::Value;
        let there = &self.there;
        ui.clip(view, |ui| {
            for (i, item) in list.iter().enumerate() {
                let y = view.y + i as f32 * ITEM_H - scroll;
                if y > view.bottom() || y + ITEM_H < view.y {
                    continue;
                }
                let row = Rect::new(view.x, y, view.w - 8.0, ITEM_H - 4.0);
                if e.current == Some(i) {
                    let id = Id::Ctl(CTL, C_VALUE);
                    value.draw(ui, row, id, focused, None, "A folder");
                    continue;
                }
                let ids = [
                    Id::Ctl(ITEM, i),
                    Id::Ctl(UP, i),
                    Id::Ctl(DOWN, i),
                    Id::Ctl(REMOVE, i),
                ];
                let hot = ids.iter().any(|id| ui.hot(*id));
                let bg = if hot {
                    CARD_HOVER
                } else {
                    Color::rgba(255, 255, 255, 0.035)
                };
                ui.c.fill_round_rect(row, 8.0, bg);
                ui.hit(row, ids[0]);
                let mut right = row.right() - 8.0;
                if hot {
                    for (id, g, yes) in [
                        (ids[3], '\u{E711}', true),
                        (ids[2], '\u{E70D}', i + 1 < n),
                        (ids[1], '\u{E70E}', i > 0),
                    ] {
                        let b = Rect::new(right - 26.0, row.y + 4.0, 26.0, 26.0);
                        right -= 28.0;
                        let color = match (yes, ui.hot(id)) {
                            (false, _) => FAINT,
                            (true, true) => TEXT,
                            (true, false) => MUTED,
                        };
                        if yes && ui.hot(id) {
                            ui.c.fill_round_rect(b, 6.0, CARD_HOVER);
                        }
                        ui.glyph(g, &st.glyph_small, b, color);
                        ui.hit(b, if yes { id } else { ids[0] });
                    }
                }
                let twice = list[..i].iter().any(|p| p.eq_ignore_ascii_case(item));
                let missing = there.get(item) == Some(&false);
                let mark = match (missing, twice) {
                    (true, _) => "Not there",
                    (_, true) => "Twice",
                    _ => "",
                };
                if !mark.is_empty() {
                    let mw = ui.width(mark, &st.small) + 4.0;
                    let at = Rect::new(right - mw - 4.0, row.y, mw, row.h);
                    ui.text(mark, &st.small_r, at, AMBER);
                    right -= mw + 12.0;
                }
                let at = Rect::new(row.x + 12.0, row.y, right - row.x - 16.0, row.h);
                let color = if missing { MUTED } else { TEXT };
                ui.text(item, &st.body, at, color);
            }
        });
        ui.scrollbar(view, scroll, content);
    }
}

fn read() -> Both {
    let get = |s| environment::list(s).map_err(|e| e.message());
    (get(Scope::User), get(Scope::System))
}

impl Tool for Environment {
    fn refresh(&mut self, win: Option<Win>) {
        self.worker.run(win, |send| send(Reply::List(read())));
    }

    fn poll(&mut self, win: Option<Win>) {
        for r in self.worker.poll() {
            match r {
                Reply::List((user, system)) => {
                    self.first = false;
                    self.errors.clear();
                    let mut take = |r: Result<Vec<Variable>, String>| {
                        r.unwrap_or_else(|e| {
                            self.errors.push(e);
                            Vec::new()
                        })
                    };
                    (self.user, self.system) = (take(user), take(system));
                    self.arrange();
                    // What is shown may be another now: a change that isn't saved stays.
                    if self
                        .editing
                        .as_ref()
                        .is_some_and(|e| e.original.is_some() && !e.dirty())
                    {
                        self.editing = None;
                    }
                    self.reopen();
                    self.look(win);
                }
                Reply::There(t) => {
                    self.there.extend(t);
                    self.arrange();
                }
                Reply::Saved(note) => {
                    // When it worked, the list comes next, with what there is now: opened
                    // before that, the editor would show (and save) what there was.
                    let worked = matches!(note, Note::Info(_));
                    self.note = Some(note);
                    if !worked {
                        self.undo = None;
                        self.reopen();
                    }
                }
            }
        }
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>, page: Page) {
        let bar = page.bar;
        let w = 220.0_f32.min(bar.w);
        let field = Rect::new(bar.right() - w, bar.y, w, bar.h);
        let on = |g, label, id| button(Some(g), label, Id::Ctl(CTL, id), Kind::Normal);
        let mut buttons = vec![
            on('\u{E710}', "New for you", C_NEW_USER),
            on('\u{E710}', "New for the PC", C_NEW_SYSTEM),
        ];
        if self.undo.is_some() {
            buttons.insert(0, on('\u{E7A7}', "Undo", C_UNDO));
        }
        ui.buttons_right(field.x - 8.0, bar.y, bar.h, &buttons);
        let id = Id::Ctl(CTL, C_SEARCH);
        let focused = self.focus == Focus::Search;
        self.search
            .draw(ui, field, id, focused, Some('\u{E721}'), "Search variables");

        let b = page.body;
        let list = Rect::new(b.x, b.y, LIST_W.min(b.w * 0.45), b.h);
        let x = list.right() + GAP;
        self.tree.draw(ui, list);
        self.draw_editor(ui, Rect::new(x, b.y, b.right() - x, b.h));
    }

    fn click(&mut self, id: Id, cx: &Cx<'_>) {
        match id {
            Id::Ctl(TREE, i) => self.select(i),
            Id::Ctl(CTL, C_SEARCH) => {
                self.focus = Focus::Search;
                self.search.click(cx);
            }
            Id::Ctl(CTL, C_NEW_USER) => self.start_new(Scope::User),
            Id::Ctl(CTL, C_NEW_SYSTEM) => self.start_new(Scope::System),
            Id::Ctl(CTL, C_UNDO) => self.take_back(cx.win),
            Id::Ctl(CTL, C_SAVE) => self.save(cx.win),
            Id::Ctl(CTL, C_DELETE) => self.delete(cx.win),
            Id::Ctl(CTL, C_DISCARD) => {
                self.editing = None;
                self.focus = Focus::Search;
                self.reopen();
            }
            Id::Ctl(UP, i) => self.move_item(i, -1),
            Id::Ctl(DOWN, i) => self.move_item(i, 1),
            _ => {
                let Some(e) = &mut self.editing else { return };
                match id {
                    Id::Ctl(CTL, C_NAME) => {
                        self.focus = Focus::Name;
                        e.name.click(cx);
                    }
                    Id::Ctl(CTL, C_VALUE) => {
                        self.focus = Focus::Value;
                        e.value.click(cx);
                    }
                    Id::Ctl(CTL, C_EXPAND) => e.expand = !e.expand,
                    Id::Ctl(CTL, C_LIST) => {
                        e.commit();
                        match e.list.take() {
                            Some(l) => e.value.set(&l.join(";")),
                            None => {
                                e.list = Some(environment::split(&e.value.text));
                                e.value.set("");
                            }
                        }
                    }
                    Id::Ctl(CTL, C_ADD) => {
                        e.commit();
                        if let Some(l) = &mut e.list {
                            l.push(String::new());
                            e.current = Some(l.len() - 1);
                            e.value.set("");
                            self.focus = Focus::Value;
                            self.scroll = f32::MAX;
                        }
                    }
                    Id::Ctl(CTL, C_COPY) => {
                        if let Some(win) = cx.win {
                            let v = e.variable().value;
                            self.note = Some(match crow_win32::clipboard::set_text(win, &v) {
                                Ok(()) => Note::Info("Copied the value".into()),
                                Err(e) => Note::failed("Can't copy", &e),
                            });
                        }
                    }
                    Id::Ctl(ITEM, i) => {
                        e.edit(i);
                        self.focus = Focus::Value;
                        self.look(cx.win);
                    }
                    Id::Ctl(REMOVE, i) => {
                        e.commit();
                        if let Some(l) = &mut e.list
                            && i < l.len()
                        {
                            l.remove(i);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn menu(&mut self, id: Id, _cx: &Cx<'_>) -> Vec<Entry> {
        if let Id::Ctl(TREE, i) = id {
            self.select(i);
        }
        Vec::new()
    }

    fn typing(&self) -> Option<Id> {
        match self.focus {
            Focus::Name => Some(Id::Ctl(CTL, C_NAME)),
            Focus::Value => Some(Id::Ctl(CTL, C_VALUE)),
            _ => None,
        }
    }

    fn key(&mut self, vk: u16, ctrl: bool, shift: bool, cx: &Cx<'_>) -> bool {
        if ctrl && vk == u16::from(b'S') {
            self.save(cx.win);
            return true;
        }
        if vk == VK_TAB.0 {
            // From the search box to what is edited, and from its end on to the buttons.
            let to = match (self.focus, shift) {
                _ if self.editing.is_none() => return false,
                (Focus::Name, false) => Focus::Value,
                (Focus::Value, true) | (Focus::Search, false) => Focus::Name,
                _ => return false,
            };
            self.focus = to;
            return true;
        }
        if self.focus == Focus::Search {
            let step = match vk {
                k if k == VK_DOWN.0 => 1,
                k if k == VK_UP.0 => -1,
                _ => 0,
            };
            if step != 0 {
                let from = self.tree.selected_at().map_or(-1, |i| i as isize);
                let mut to = from + step;
                // Over the headings.
                while let Some(r) = usize::try_from(to).ok().and_then(|t| self.rows.get(t)) {
                    if r.is_some() {
                        self.select(to as usize);
                        self.tree.reveal();
                        break;
                    }
                    to += step;
                }
                return true;
            }
            if vk == VK_ESCAPE.0 {
                self.search.set("");
                self.arrange();
                return true;
            }
            return self.search.key(vk, shift) != Typed::No;
        }
        let Some(e) = &mut self.editing else {
            return false;
        };
        if vk == VK_RETURN.0 || vk == VK_ESCAPE.0 {
            if vk == VK_RETURN.0 {
                e.commit();
                self.look(cx.win);
            } else {
                // A part that was only just added goes again.
                let i = e.current.take();
                if let (Some(l), Some(i)) = (&mut e.list, i)
                    && l.get(i).is_some_and(String::is_empty)
                {
                    l.remove(i);
                }
            }
            self.focus = Focus::Search;
            return true;
        }
        let f = match self.focus {
            Focus::Name => &mut e.name,
            _ => &mut e.value,
        };
        f.key(vk, shift) != Typed::No
    }

    fn char(&mut self, c: char, cx: &Cx<'_>) -> bool {
        let f = match (self.focus, &mut self.editing) {
            (Focus::Name, Some(e)) => &mut e.name,
            (Focus::Value, Some(e)) if e.list.is_none() || e.current.is_some() => &mut e.value,
            _ => {
                let t = self.search.char(c, cx.win);
                if t == Typed::Changed {
                    self.arrange();
                }
                return t != Typed::No;
            }
        };
        f.char(c, cx.win) != Typed::No
    }

    fn wheel(&mut self, notches: f32, x: f32, y: f32) {
        if !self.tree.wheel(notches, x, y) && self.items.contains(x, y) {
            self.scroll =
                (self.scroll - crow_win32::wheel::by(notches, ITEM_H * 2.0, self.items.h)).max(0.0);
        }
    }

    fn footer(&self) -> String {
        match self.errors.first() {
            Some(e) => format!("Windows does not give all of them: {e}"),
            None if self.first => String::new(),
            None => "Programs that are running keep what they started with.".into(),
        }
    }

    fn note(&mut self) -> &mut Option<Note> {
        &mut self.note
    }

    fn waiting(&self) -> bool {
        self.armed.waiting()
    }

    fn demo(&mut self) {
        let path = self.tree.rows.iter().position(|r| r.label == "Path");
        if let Some(i) = path {
            self.select(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(v: &str) -> Editing {
        Editing::new(
            Scope::User,
            Some(Variable {
                name: "Path".into(),
                value: v.into(),
                expand: true,
            }),
        )
    }

    #[test]
    fn lists_are_edited() {
        let mut e = path(r"C:\a;C:\b;");
        assert!(!e.dirty());
        assert_eq!(e.list.as_ref().unwrap().len(), 2);
        e.edit(1);
        assert!(!e.dirty());
        e.value.set(r"C:\c");
        assert!(e.dirty());
        assert_eq!(e.variable().value, r"C:\a;C:\c");
        e.edit(0);
        assert_eq!(e.value.text, r"C:\a");
        e.value.set("");
        e.commit();
        assert_eq!(e.variable().value, r"C:\c");
    }

    #[test]
    fn pasting_several_makes_several() {
        let mut e = path(r"C:\a;C:\b");
        e.edit(0);
        e.value.set(r"X:\1;X:\2");
        e.edit(1);
        assert_eq!(e.list.as_ref().unwrap(), &[r"X:\1", r"X:\2", r"C:\b"]);
        assert_eq!(e.value.text, r"C:\b");
    }

    #[test]
    fn what_was_saved_is_shown() {
        let var = |value: &str| Variable {
            name: "Crow".into(),
            value: value.into(),
            expand: false,
        };
        let all = |value: &str| Reply::List((Ok(vec![var(value)]), Ok(Vec::new())));
        let mut t = Environment::new();
        let hear = |t: &mut Environment, r: Reply| {
            t.worker.run(None, move |send| send(r));
            while t.busy() {
                t.poll(None);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        hear(&mut t, all("old"));
        t.select(1);
        assert_eq!(t.editing.as_ref().unwrap().value.text, "old");
        // Saved: the answer to that comes before the list.
        t.editing = None;
        hear(&mut t, Reply::Saved(Note::Info(String::new())));
        hear(&mut t, all("new"));
        assert_eq!(t.editing.as_ref().unwrap().variable(), var("new"));
        // Changed by another program; what is typed here stays.
        hear(&mut t, all("newer"));
        assert_eq!(t.editing.as_ref().unwrap().variable(), var("newer"));
        t.editing.as_mut().unwrap().value.set("mine");
        hear(&mut t, all("newest"));
        assert_eq!(t.editing.as_ref().unwrap().variable(), var("mine"));
    }

    #[test]
    fn what_is_a_path() {
        assert!(is_path(r"%SystemRoot%\x"));
        assert!(is_path(r"C:\x"));
        assert!(!is_path(".EXE"));
    }
}
