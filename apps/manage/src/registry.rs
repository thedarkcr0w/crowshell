//! Registry: what the Registry Editor shows. The keys as a tree read as it is opened, the
//! values of the selected one, an address bar, searching, exporting. A value can be taken
//! back after it was changed, and a key is exported before it is deleted.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crow_render::{Rect, Renderer};
use crow_theme::window::{BORDER, CARD};
use crow_theme::{ACCENT, MUTED, TEXT};
use crow_ui::menu::Entry;
use crow_ui::table::{self, Col, Key as SortKey, Row, Table};
use crow_win32::Win;
use crow_win32::msg::{VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_UP};
use crow_win32::registry::{self, Child, Found, Key, Kind as ValueKind, Root, Value};

use crate::kit::{
    self, Armed, Cx, Field, GAP, Id, Kind, Note, Tree, TreeRow, Typed, Ui, Worker, button,
};
use crate::{Page, Tool};

const TREE: u16 = 50; // and 51, its chevrons
const CTL: u16 = 52;
const C_ADDRESS: usize = 0;
const C_SEARCH: usize = 1;
const C_NEW_KEY: usize = 2;
const C_NEW_VALUE: usize = 3;
const C_RENAME_KEY: usize = 4;
const C_DELETE_KEY: usize = 5;
const C_EXPORT: usize = 6;
const C_STOP: usize = 7;
const C_CLOSE: usize = 8;
const C_NAME: usize = 9;
const C_SAVE: usize = 10;
const C_CANCEL: usize = 11;
const C_RENAME_VALUE: usize = 12;
const C_DELETE_VALUE: usize = 13;
const C_COPY: usize = 14;
const C_UNDO: usize = 15;
const C_COPY_PATH: usize = 16;
const C_ADD_LINE: usize = 17;
const C_SHOW: usize = 18;
const LINE: u16 = 53;
const KIND: u16 = 54;

const TREE_W: f32 = 290.0;
const MOST_FOUND: usize = 1000;
/// Lines of a list that show at once.
const LINES: usize = 5;

enum Reply {
    Kids(Key, Result<Vec<Child>, Note>),
    Values(Key, Result<Vec<Value>, Note>),
    /// Something changed: say so and read the key (and the keys in it) again. Then the key it
    /// was asked for in, and the one to go to.
    Done(Note, Option<(Key, Key)>),
    Size(Key, usize, usize),
    /// Of search number `.0`.
    Found(u64, Vec<Found>),
    At(u64, String),
    Searched(u64, usize),
    Missing(String),
    /// What is written where, after a change of a value.
    Undo(Key, String, Option<Value>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Search,
    Address,
    Name,
    /// A line of the data.
    Line(usize),
}

/// What the card below the values does.
enum Card {
    /// Change the data of a value.
    Value(Value),
    NewValue(ValueKind),
    NewKey,
    RenameKey,
    RenameValue(String),
}

pub struct Registry {
    worker: Worker<Reply>,
    kids: HashMap<Key, Vec<Child>>,
    asked: HashSet<Key>,
    open: HashSet<Key>,
    tree: Tree,
    keys: Vec<Key>,
    current: Key,
    values: Vec<Value>,
    error: Option<Note>,
    table: Table,
    area: Rect,
    /// Select this value when the values arrive.
    wanted: Option<(Key, String)>,
    /// Scroll to the selected value.
    reveal: bool,
    address: Field,
    search: Field,
    focus: Focus,
    card: Option<Card>,
    name: Field,
    lines: Vec<Field>,
    /// Keys and values in the key, when that was counted for deleting it.
    size: Option<(Key, usize, usize)>,
    undo: Option<(Key, String, Option<Value>)>,
    // Searching, and in which key.
    searched: Key,
    results: Table,
    found: Vec<Found>,
    showing_results: bool,
    number: u64,
    stop: Arc<AtomicBool>,
    searching: bool,
    at: String,
    armed: Armed,
    note: Option<Note>,
    /// Where keys are kept before they are deleted.
    keep_in: PathBuf,
}

fn value_name(v: &Value) -> &str {
    if v.name.is_empty() {
        "(Default)"
    } else {
        &v.name
    }
}

/// Whether `key` is `up`, or somewhere in it.
fn within(key: &Key, up: &Key) -> bool {
    key == up
        || key.root == up.root
            && (up.path.is_empty() || key.path.starts_with(&format!("{}\\", up.path)))
}

/// Whether what was asked for in `from`, and is in `to` now, is shown: not when the user is
/// somewhere else meanwhile, unless that went with it.
fn follows(current: &Key, from: &Key, to: &Key) -> bool {
    current == from || within(current, from) && !within(to, from)
}

/// A name that can be a file's.
fn file_name(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| {
            if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                '-'
            } else {
                c
            }
        })
        .take(60)
        .collect();
    s.trim_matches([' ', '.']).to_string()
}

/// A path in `dir` for the export of `key` that nothing has yet.
fn export_path(dir: &std::path::Path, key: &Key) -> PathBuf {
    let n = crow_win32::clock::now();
    let stem = format!(
        "{} {}-{:02}-{:02} {:02}-{:02}-{:02}",
        file_name(key.name()),
        n.year(),
        n.month(),
        n.day(),
        n.hour(),
        n.minute(),
        n.second()
    );
    let mut path = dir.join(format!("{stem}.reg"));
    let mut i = 2;
    while path.exists() {
        path = dir.join(format!("{stem} ({i}).reg"));
        i += 1;
    }
    path
}

fn backups() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA") {
        Some(base) => PathBuf::from(base).join("CrowShell").join("registry"),
        None => std::env::temp_dir(),
    }
}

/// Exports a key into a file of its own in `dir`.
fn export_into(dir: &std::path::Path, key: &Key) -> Result<PathBuf, String> {
    let text = registry::export(key).map_err(|e| e.message())?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = export_path(dir, key);
    registry::write_reg_file(&path, &text).map_err(|e| e.to_string())?;
    Ok(path)
}

impl Registry {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        let col = |title, width| Col {
            title,
            width,
            right: false,
            desc_first: false,
        };
        let mut table = Table::new(
            r,
            vec![col("Name", 210.0), col("Data", 0.0), col("Kind", 130.0)],
            0,
            false,
        )?;
        table.own_pane = true;
        let mut results = Table::new(
            r,
            vec![col("Found", 200.0), col("Data", 190.0), col("Key", 0.0)],
            2,
            false,
        )?;
        results.own_pane = true;
        let current = Key::new(Root::CurrentUser, "");
        let mut tree = Tree::new(TREE);
        tree.selected = Some(current.to_string());
        Ok(Self {
            worker: Worker::new(),
            kids: HashMap::new(),
            asked: HashSet::new(),
            open: HashSet::new(),
            tree,
            keys: Vec::new(),
            address: Field::with(&current.to_string()),
            current,
            values: Vec::new(),
            error: None,
            table,
            area: Rect::default(),
            wanted: None,
            reveal: false,
            search: Field::default(),
            focus: Focus::Search,
            card: None,
            name: Field::default(),
            lines: Vec::new(),
            size: None,
            undo: None,
            searched: Key::new(Root::CurrentUser, ""),
            results,
            found: Vec::new(),
            showing_results: false,
            number: 0,
            stop: Arc::new(AtomicBool::new(false)),
            searching: false,
            at: String::new(),
            armed: Armed::default(),
            note: None,
            keep_in: backups(),
        })
    }

    /// Lays the tree out again.
    fn arrange(&mut self) {
        let mut rows = Vec::new();
        let mut keys = Vec::new();
        for root in Root::ALL {
            let key = Key::new(root, "");
            rows.push(TreeRow {
                key: key.to_string(),
                depth: 0,
                open: Some(self.open.contains(&key)),
                glyph: Some((
                    match root {
                        Root::CurrentUser => '\u{E77B}',
                        Root::Users => '\u{E716}',
                        _ => '\u{E977}',
                    },
                    ACCENT,
                )),
                label: match root {
                    Root::ClassesRoot => "File types (HKCR)",
                    Root::CurrentUser => "You (HKCU)",
                    Root::LocalMachine => "This PC (HKLM)",
                    Root::Users => "All accounts (HKU)",
                    Root::CurrentConfig => "Hardware now (HKCC)",
                }
                .into(),
                right: String::new(),
                right_color: MUTED,
                dim: false,
            });
            keys.push(key.clone());
            self.add_rows(&key, 1, &mut rows, &mut keys);
        }
        self.tree.rows = rows;
        self.keys = keys;
    }

    fn add_rows(&self, of: &Key, depth: u16, rows: &mut Vec<TreeRow>, keys: &mut Vec<Key>) {
        if !self.open.contains(of) {
            return;
        }
        for c in self.kids.get(of).into_iter().flatten() {
            let key = of.child(&c.name);
            let open = self.open.contains(&key);
            rows.push(TreeRow {
                key: key.to_string(),
                depth,
                open: c.keys.then_some(open),
                glyph: Some((if open { '\u{E838}' } else { '\u{E8B7}' }, MUTED)),
                label: c.name.clone(),
                right: String::new(),
                right_color: MUTED,
                dim: false,
            });
            keys.push(key.clone());
            self.add_rows(&key, depth + 1, rows, keys);
        }
    }

    /// Reads the keys in `key`, if that was not done yet.
    fn read_kids(&mut self, key: &Key, win: Option<Win>) {
        if !self.asked.insert(key.clone()) {
            return;
        }
        let key = key.clone();
        self.worker.run(win, move |send| {
            let r = registry::keys(&key).map_err(|e| Note::failed("Can't read this key", &e));
            send(Reply::Kids(key, r));
        });
    }

    fn read_values(&mut self, win: Option<Win>) {
        let key = self.current.clone();
        self.worker.run(win, move |send| {
            let r = registry::values(&key).map_err(|e| Note::failed("Can't read this key", &e));
            send(Reply::Values(key, r));
        });
    }

    /// Shows a key: opens the ones above it, and reads what is in it.
    fn go(&mut self, key: Key, win: Option<Win>) {
        let mut up = key.parent();
        while let Some(k) = up {
            self.open.insert(k.clone());
            self.read_kids(&k, win);
            up = k.parent();
        }
        if self.current != key {
            self.card = None;
            self.armed.clear();
            self.table.selected = None;
            self.values.clear();
            self.fill();
        }
        self.error = None;
        self.address.set(&key.to_string());
        self.tree.selected = Some(key.to_string());
        self.current = key;
        self.arrange();
        self.tree.reveal();
        self.read_values(win);
    }

    fn toggle(&mut self, key: &Key, win: Option<Win>) {
        if !self.open.remove(key) {
            self.open.insert(key.clone());
            self.read_kids(key, win);
        }
        self.arrange();
    }

    /// Goes where the address bar says.
    fn go_to_address(&mut self, win: Option<Win>) {
        match Key::parse(&self.address.text) {
            Some(key) => {
                self.focus = Focus::Search;
                // Whether it is there, before everything closes for it.
                let (k, from) = (key.clone(), self.current.clone());
                self.worker.run(win, move |send| {
                    let k = registry::spelled(&k);
                    send(match registry::values(&k) {
                        Err(e) if !crow_win32::elevation::denied(&e) => {
                            Reply::Missing(format!("There is no key {k}."))
                        }
                        _ => Reply::Done(Note::Info(String::new()), Some((from, k))),
                    });
                });
            }
            None => {
                self.note = Some(Note::Bad(
                    "A key starts with HKCU, HKLM, HKCR, HKU or HKCC.".into(),
                ));
            }
        }
    }

    fn fill(&mut self) {
        let rows = self
            .values
            .iter()
            .map(|v| {
                let mut text = v.text();
                if text.chars().count() > 300 {
                    text = text.chars().take(300).collect();
                }
                let name = value_name(v).to_string();
                Row {
                    key: format!("v:{}", v.name),
                    sort: vec![
                        // The default value comes first.
                        SortKey::Text(v.name.to_lowercase()),
                        SortKey::Text(text.to_lowercase()),
                        SortKey::Text(v.kind.label().into()),
                    ],
                    search: String::new(),
                    cells: vec![name, text.replace(['\r', '\n'], " "), v.kind.label().into()],
                    dot: None,
                    icon: None,
                }
            })
            .collect();
        self.table.set_rows(rows);
    }

    fn fill_results(&mut self) {
        let rows = self
            .found
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let (what, data) = match &f.value {
                    Some(v) => (value_name(v).to_string(), v.text()),
                    None => (f.key.name().to_string(), "(a key)".into()),
                };
                let data: String = data.chars().take(120).collect();
                // Where in the key that was searched: the start is the same for all.
                let path = f.key.path.get(self.searched.path.len()..).unwrap_or("");
                let path = match path.trim_start_matches('\\') {
                    "" => "(this key)".to_string(),
                    p => p.to_string(),
                };
                Row {
                    key: i.to_string(),
                    sort: vec![
                        SortKey::Text(what.to_lowercase()),
                        SortKey::Text(data.to_lowercase()),
                        SortKey::Num(i as i64),
                    ],
                    search: String::new(),
                    cells: vec![what, data, path],
                    dot: Some(if f.value.is_some() { MUTED } else { ACCENT }),
                    icon: None,
                }
            })
            .collect();
        self.results.set_rows(rows);
    }

    fn selected(&self) -> Option<&Value> {
        let k = self.table.selected.as_ref()?.strip_prefix("v:")?;
        self.values.iter().find(|v| v.name == k)
    }

    /// Opens the card for the selected value.
    fn edit_selected(&mut self) {
        self.armed.clear();
        match self.selected().cloned() {
            Some(v) => {
                self.set_lines(&v.editable(), v.kind);
                self.focus = Focus::Line(0);
                if let Some(f) = self.lines.first_mut() {
                    f.select_all();
                }
                self.card = Some(Card::Value(v));
            }
            None => {
                self.card = None;
                self.focus = Focus::Search;
            }
        }
    }

    fn set_lines(&mut self, text: &str, kind: ValueKind) {
        self.lines = if kind == ValueKind::List {
            text.lines().map(Field::with).collect()
        } else {
            vec![Field::with(text)]
        };
        if self.lines.is_empty() {
            self.lines.push(Field::default());
        }
    }

    fn data(&self) -> String {
        let all: Vec<&str> = self.lines.iter().map(|f| f.text.as_str()).collect();
        all.join("\n")
    }

    fn start(&mut self, card: Card, name: &str) {
        self.armed.clear();
        self.name.set(name);
        self.name.select_all();
        self.lines = vec![Field::default()];
        self.card = Some(card);
        self.focus = Focus::Name;
    }

    /// Runs a change on a worker, says how it went, and shows `go` (or this key) again.
    fn change(
        &mut self,
        win: Option<Win>,
        did: String,
        could_not: &'static str,
        go: Option<Key>,
        f: impl FnOnce(&dyn Fn(Reply)) -> crow_win32::Result<()> + Send + 'static,
    ) {
        let from = self.current.clone();
        let go = go.map(|to| (from, to));
        self.worker.act(win, move |send| match f(send) {
            Ok(()) => send(Reply::Done(Note::Info(did), go)),
            Err(e) => send(Reply::Done(Note::failed(could_not, &e), None)),
        });
    }

    /// Writes a value, keeping what it was for Undo.
    fn write(&mut self, win: Option<Win>, v: Value) {
        let key = self.current.clone();
        let shown = value_name(&v).to_string();
        self.wanted = Some((key.clone(), v.name.clone()));
        let did = format!("Saved {shown}.");
        self.change(
            win,
            did,
            "Can't save the value",
            Some(key.clone()),
            move |send| {
                let was = registry::value(&key, &v.name)?;
                registry::set(&key, &v)?;
                send(Reply::Undo(key, v.name, was));
                Ok(())
            },
        );
    }

    fn save(&mut self, win: Option<Win>) {
        let key = self.current.clone();
        let name = self.name.text.clone();
        let data = self.data();
        match &self.card {
            Some(Card::Value(v)) => match Value::parse(&v.name, v.kind, &data) {
                Ok(new) if new == *v => {}
                Ok(new) => self.write(win, new),
                Err(e) => self.note = Some(Note::Bad(e.into())),
            },
            Some(Card::NewValue(kind)) => {
                if self
                    .values
                    .iter()
                    .any(|v| v.name.eq_ignore_ascii_case(&name))
                {
                    self.note = Some(Note::Bad("There is a value with that name.".into()));
                    return;
                }
                // A number that was not given is 0.
                let data = match kind {
                    ValueKind::Number | ValueKind::BigNumber if data.is_empty() => "0".into(),
                    _ => data,
                };
                match Value::parse(&name, *kind, &data) {
                    Ok(v) => {
                        self.write(win, v);
                        self.card = None;
                        self.focus = Focus::Search;
                    }
                    Err(e) => self.note = Some(Note::Bad(e.into())),
                }
            }
            Some(Card::NewKey) => {
                if name.is_empty() || name.contains('\\') {
                    let m = "A key needs a name, and one without backslashes.";
                    self.note = Some(Note::Bad(m.into()));
                    return;
                }
                let new = key.child(&name);
                self.open.insert(key);
                self.card = None;
                self.focus = Focus::Search;
                let did = format!("Made {name}.");
                self.change(
                    win,
                    did,
                    "Can't make the key",
                    Some(new.clone()),
                    move |_| registry::create_key(&new),
                );
            }
            Some(Card::RenameKey) => {
                if name.is_empty() || name.contains('\\') || name == key.name() {
                    return;
                }
                let Some(parent) = key.parent() else { return };
                self.card = None;
                self.focus = Focus::Search;
                let did = format!("It is called {name} now.");
                let new = parent.child(&name);
                self.change(win, did, "Can't rename the key", Some(new), move |_| {
                    registry::rename_key(&key, &name)
                });
            }
            Some(Card::RenameValue(from)) => {
                let from = from.clone();
                if name == from || name.is_empty() {
                    return;
                }
                self.wanted = Some((key.clone(), name.clone()));
                self.card = None;
                self.focus = Focus::Search;
                let did = format!("It is called {name} now.");
                let go = Some(key.clone());
                self.change(win, did, "Can't rename the value", go, move |_| {
                    registry::rename_value(&key, &from, &name)
                });
            }
            None => {}
        }
    }

    fn delete_value(&mut self, win: Option<Win>) {
        let Some(Card::Value(v)) = &self.card else {
            return;
        };
        let name = v.name.clone();
        if !self.armed.press(&format!("value {name}"), 2) {
            return;
        }
        let key = self.current.clone();
        let did = format!("Deleted {}.", value_name(v));
        self.card = None;
        self.focus = Focus::Search;
        let go = Some(key.clone());
        self.change(win, did, "Can't delete the value", go, move |send| {
            let was = registry::value(&key, &name)?;
            registry::delete_value(&key, &name)?;
            send(Reply::Undo(key, name, was));
            Ok(())
        });
    }

    fn delete_key(&mut self, win: Option<Win>) {
        let key = self.current.clone();
        if key.essential() {
            self.note = Some(Note::Bad(
                "This key stays: Windows could not run without it.".into(),
            ));
            return;
        }
        let what = format!("key {key}");
        if self.armed.level(&what) == 0 {
            // What is in it, for the question.
            let k = key.clone();
            self.size = None;
            self.worker.run(win, move |send| {
                let (keys, values) = registry::size(&k);
                send(Reply::Size(k, keys, values));
            });
        }
        if !self.armed.press(&what, 3) {
            return;
        }
        self.card = None;
        let parent = key.parent();
        self.note = Some(Note::Info("Keeping a copy, then deleting…".into()));
        let dir = self.keep_in.clone();
        self.worker.act(win, move |send| {
            let kept = match export_into(&dir, &key) {
                Ok(p) => p,
                Err(e) => {
                    let m = format!("Not deleted: no copy of it could be kept ({e}).");
                    return send(Reply::Done(Note::Bad(m), None));
                }
            };
            match registry::delete_key(&key) {
                Ok(()) => {
                    let m = format!("Deleted {}. A copy is in {}", key.name(), kept.display());
                    send(Reply::Done(Note::Info(m), parent.map(|p| (key, p))));
                }
                Err(e) => {
                    // Parts of it may be gone, so the copy stays.
                    send(Reply::Done(
                        Note::failed("Can't delete all of it", &e),
                        None,
                    ));
                }
            }
        });
    }

    fn export(&mut self, win: Option<Win>) {
        let key = self.current.clone();
        self.note = Some(Note::Info("Exporting…".into()));
        self.worker.act(win, move |send| {
            use crow_win32::files::{Known, known_folder};
            let dir = known_folder(Known::Documents)
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            send(Reply::Done(
                match export_into(&dir, &key) {
                    Ok(p) => Note::Info(format!("Exported to {}", p.display())),
                    Err(e) => Note::Bad(format!("Can't export it: {e}")),
                },
                None,
            ));
        });
    }

    fn take_back(&mut self, win: Option<Win>) {
        let Some((key, name, was)) = self.undo.take() else {
            return;
        };
        self.card = None;
        self.wanted = was.as_ref().map(|v| (key.clone(), v.name.clone()));
        let did = "The value is as it was.".to_string();
        let go = Some(key.clone());
        self.change(win, did, "Can't take it back", go, move |_| match was {
            Some(v) => registry::set(&key, &v),
            None => registry::delete_value(&key, &name),
        });
    }

    fn start_search(&mut self, win: Option<Win>) {
        let what = self.search.text.trim().to_string();
        if what.is_empty() {
            return;
        }
        self.stop.store(true, Ordering::Relaxed); // the one before
        self.stop = Arc::new(AtomicBool::new(false));
        self.number += 1;
        self.found.clear();
        self.results.selected = None;
        self.fill_results();
        self.showing_results = true;
        self.searching = true;
        self.card = None;
        self.at = self.current.to_string();
        self.searched = self.current.clone();
        let (n, stop, key) = (self.number, self.stop.clone(), self.current.clone());
        self.worker.run(win, move |send| {
            use std::cell::{Cell, RefCell};
            const PAUSE: Duration = Duration::from_millis(150);
            let batch: RefCell<Vec<Found>> = RefCell::new(Vec::new());
            let last = Cell::new(Instant::now());
            let total = Cell::new(0);
            let denied = registry::search(
                &key,
                &what,
                |f| {
                    batch.borrow_mut().push(f);
                    total.set(total.get() + 1);
                    total.get() < MOST_FOUND && !stop.load(Ordering::Relaxed)
                },
                |k| {
                    if last.get().elapsed() > PAUSE {
                        last.set(Instant::now());
                        send(Reply::At(n, k.to_string()));
                        let found = batch.take();
                        if !found.is_empty() {
                            send(Reply::Found(n, found));
                        }
                    }
                    !stop.load(Ordering::Relaxed)
                },
            );
            send(Reply::Found(n, batch.take()));
            send(Reply::Searched(n, denied));
        });
    }

    fn close_results(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.searching = false;
        self.showing_results = false;
        self.found.clear();
    }

    /// Goes to what is selected in the results; `leave` closes them.
    fn show_found(&mut self, win: Option<Win>, leave: bool) {
        let at = self.results.selected.as_ref().and_then(|s| s.parse().ok());
        let Some(f) = at.and_then(|i: usize| self.found.get(i)).cloned() else {
            return;
        };
        if leave {
            self.close_results();
        }
        self.wanted = f.value.map(|v| (f.key.clone(), v.name));
        self.go(f.key, win);
    }

    fn copy(&mut self, cx: &Cx<'_>, text: &str, did: &str) {
        if let Some(win) = cx.win {
            self.note = Some(match crow_win32::clipboard::set_text(win, text) {
                Ok(()) => Note::Info(did.into()),
                Err(e) => Note::failed("Can't copy", &e),
            });
        }
    }

    fn card_height(&self) -> f32 {
        let lines = self.lines.len().clamp(1, LINES) as f32 * 38.0;
        match &self.card {
            None => 0.0,
            Some(Card::Value(_)) => 100.0 + lines,
            Some(Card::NewValue(_)) => 182.0 + lines,
            Some(_) => 138.0,
        }
    }

    fn draw_card(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let Some(card) = &self.card else { return };
        let st = ui.st;
        ui.c.fill_round_rect(r, 12.0, CARD);
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, BORDER, 1.0);
        let (x, w) = (r.x + 16.0, r.w - 32.0);
        let (title, sub) = match card {
            Card::Value(v) => (
                value_name(v).to_string(),
                format!("{}, {}", v.kind.label(), v.kind.windows_name()),
            ),
            Card::NewValue(_) => ("New value".into(), format!("in {}", self.current.name())),
            Card::NewKey => ("New key".into(), format!("in {}", self.current.name())),
            Card::RenameKey => (
                "Rename the key".into(),
                "Programs that look for the old name will not find it.".into(),
            ),
            Card::RenameValue(n) => (
                format!("Rename {n}"),
                "Programs that look for the old name will not find it.".into(),
            ),
        };
        let tw = ui.width(&title, &st.strong).min(w * 0.5) + 10.0;
        ui.text(&title, &st.strong, Rect::new(x, r.y + 12.0, tw, 22.0), TEXT);
        let at = Rect::new(x + tw, r.y + 12.0, w - tw, 22.0);
        ui.text(&sub, &st.small, at, MUTED);

        let mut y = r.y + 44.0;
        if !matches!(card, Card::Value(_)) {
            let at = Rect::new(x, y, w, 34.0);
            let hint = if matches!(card, Card::NewValue(_)) {
                "Name (empty: the key's default value)"
            } else {
                "Name"
            };
            let focused = self.focus == Focus::Name;
            let id = Id::Ctl(CTL, C_NAME);
            self.name.draw(ui, at, id, focused, None, hint);
            y += 42.0;
        }
        let kind = match card {
            Card::Value(v) => Some(v.kind),
            Card::NewValue(k) => {
                let chips: Vec<_> = ValueKind::NEW
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        let on = Kind::Toggle(n == k);
                        button(None, n.label(), Id::Ctl(KIND, i), on)
                    })
                    .collect();
                ui.buttons_left(x, y, 30.0, &chips);
                y += 40.0;
                Some(*k)
            }
            _ => None,
        };
        if let Some(kind) = kind {
            let hint = match kind {
                ValueKind::Number | ValueKind::BigNumber => "A number, or 0x and a hexadecimal one",
                ValueKind::Binary | ValueKind::Other(_) => "Bytes, such as 01 ff",
                ValueKind::List => "A line of the list",
                _ => "Text",
            };
            // The lines around the one being edited.
            let at = match self.focus {
                Focus::Line(i) => i,
                _ => 0,
            };
            let first = (at + 1).saturating_sub(LINES);
            let shown = self.lines.iter_mut().enumerate().skip(first).take(LINES);
            for (i, f) in shown {
                let at = Rect::new(x, y, w, 34.0);
                let focused = self.focus == Focus::Line(i);
                f.draw(ui, at, Id::Ctl(LINE, i), focused, None, hint);
                y += 38.0;
            }
        }

        let by = r.bottom() - 44.0;
        let on = |label: &str, id, kind| button(None, label, Id::Ctl(CTL, id), kind);
        let mut left = Vec::new();
        if let Card::Value(v) = card {
            let what = format!("value {}", v.name);
            let id = Id::Ctl(CTL, C_DELETE_VALUE);
            left.push(
                self.armed
                    .button('\u{E74D}', "Delete", &["Really delete?"], &what, id),
            );
            if !v.name.is_empty() {
                left.push(on("Rename", C_RENAME_VALUE, Kind::Normal));
            }
            left.push(on("Copy", C_COPY, Kind::Normal));
        }
        if kind == Some(ValueKind::List) {
            left.push(button(
                Some('\u{E710}'),
                "Line",
                Id::Ctl(CTL, C_ADD_LINE),
                Kind::Normal,
            ));
        }
        ui.buttons_left(x, by, 32.0, &left);
        let save = match card {
            Card::Value(_) => "Save",
            Card::NewKey | Card::NewValue(_) => "Make",
            _ => "Rename",
        };
        let same = match card {
            Card::Value(v) => Value::parse(&v.name, v.kind, &self.data()).as_ref() == Ok(v),
            Card::NewValue(_) => false,
            _ => self.name.text.is_empty(),
        };
        let right = [
            on("Cancel", C_CANCEL, Kind::Normal),
            on(save, C_SAVE, if same { Kind::Off } else { Kind::Primary }),
        ];
        ui.buttons_right(x + w, by, 32.0, &right);
    }

    fn field(&mut self) -> &mut Field {
        match self.focus {
            Focus::Search => &mut self.search,
            Focus::Address => &mut self.address,
            Focus::Name => &mut self.name,
            Focus::Line(i) => match self.lines.get_mut(i) {
                Some(f) => f,
                None => &mut self.search,
            },
        }
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Tool for Registry {
    fn refresh(&mut self, win: Option<Win>) {
        self.asked.clear();
        let mut open: Vec<Key> = self.open.iter().cloned().collect();
        open.sort_by_key(|k| k.path.len());
        // The roots always show that they can be opened.
        for k in open {
            self.read_kids(&k, win);
        }
        let key = self.current.clone();
        if !self.open.contains(&key) && key.path.is_empty() {
            self.open.insert(key.clone());
            self.read_kids(&key, win);
        }
        self.arrange();
        self.read_values(win);
    }

    fn poll(&mut self, win: Option<Win>) {
        for r in self.worker.poll() {
            match r {
                Reply::Kids(key, Ok(kids)) => {
                    self.kids.insert(key, kids);
                    self.arrange();
                    self.tree.reveal();
                }
                Reply::Kids(key, Err(_)) => {
                    self.asked.remove(&key);
                    self.kids.remove(&key);
                }
                Reply::Values(key, _) if key != self.current => {}
                Reply::Values(_, Ok(values)) => {
                    self.values = values;
                    self.fill();
                    if let Some((_, w)) = self.wanted.take_if(|w| w.0 == self.current) {
                        let there = self.values.iter().find(|v| v.name.eq_ignore_ascii_case(&w));
                        self.table.selected = there.map(|v| format!("v:{}", v.name));
                        self.reveal = true;
                        self.edit_selected();
                    } else if self.table.selected.is_some() && self.selected().is_none() {
                        self.table.selected = None;
                        self.card = None;
                    }
                }
                Reply::Values(_, Err(e)) => {
                    self.values.clear();
                    self.fill();
                    self.error = Some(e);
                }
                Reply::Done(note, go) => {
                    if note != Note::Info(String::new()) {
                        self.note = Some(note);
                    }
                    if let Some((from, key)) = go {
                        // What is in the keys above may be different now.
                        let mut k = Some(key.clone());
                        while let Some(up) = k {
                            self.asked.remove(&up);
                            if self.open.contains(&up) {
                                self.read_kids(&up, win);
                            }
                            k = up.parent();
                        }
                        if follows(&self.current, &from, &key) {
                            self.go(key, win);
                        } else if self.current == key {
                            self.read_values(win);
                        }
                    }
                }
                Reply::Size(key, keys, values) => self.size = Some((key, keys, values)),
                Reply::Undo(key, name, was) => self.undo = Some((key, name, was)),
                Reply::Missing(m) => self.note = Some(Note::Bad(m)),
                Reply::Found(n, _) | Reply::At(n, _) | Reply::Searched(n, _)
                    if n != self.number => {}
                Reply::Found(_, f) => {
                    self.found.extend(f);
                    self.fill_results();
                }
                Reply::At(_, at) => self.at = at,
                Reply::Searched(_, denied) => {
                    self.searching = false;
                    if denied > 0 && self.note.is_none() && self.showing_results {
                        self.note = Some(Note::Info(format!(
                            "{} found; {} could not be read.",
                            self.found.len(),
                            kit::count(denied, "key", "keys")
                        )));
                    }
                }
            }
        }
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>, page: Page) {
        // The address, and the search.
        let bar = page.bar;
        let sw = 230.0_f32.min(bar.w);
        let field = Rect::new(bar.right() - sw, bar.y, sw, bar.h);
        let id = Id::Ctl(CTL, C_SEARCH);
        let focused = self.focus == Focus::Search;
        self.search.draw(
            ui,
            field,
            id,
            focused,
            Some('\u{E721}'),
            "Search in this key",
        );
        // Not under the window's buttons.
        let a = Rect::new(bar.x, bar.y, field.x - 8.0 - bar.x, bar.h);
        let id = Id::Ctl(CTL, C_ADDRESS);
        let focused = self.focus == Focus::Address;
        let glyph = Some('\u{E8B7}');
        self.address
            .draw(ui, a, id, focused, glyph, "HKEY_CURRENT_USER\\...");

        let b = page.body;
        let tree = Rect::new(b.x, b.y, TREE_W, b.h);
        self.tree.draw(ui, tree);
        let x = tree.right() + GAP;
        let right = Rect::new(x, b.y, b.right() - x, b.h);

        // What can be done with the key.
        let on = |g, label: &str, id, kind| button(Some(g), label, Id::Ctl(CTL, id), kind);
        let mut top = right.y;
        if self.showing_results {
            let mut v = Vec::new();
            if self.searching {
                v.push(on('\u{E71A}', "Stop", C_STOP, Kind::Normal));
            }
            v.push(on('\u{E711}', "Close results", C_CLOSE, Kind::Normal));
            let some = self.results.selected.is_some();
            let kind = if some { Kind::Primary } else { Kind::Off };
            v.push(on('\u{E8A7}', "Go there", C_SHOW, kind));
            let x = ui.buttons_left(right.x, top, 32.0, &v);
            let at = Rect::new(x + 8.0, top, right.right() - x - 8.0, 32.0);
            let t = if self.searching {
                format!("{} found, looking in {}", self.found.len(), self.at)
            } else if self.found.len() >= MOST_FOUND {
                format!("The first {MOST_FOUND}")
            } else {
                format!("{} found", self.found.len())
            };
            ui.text(&t, &ui.st.small, at, MUTED);
        } else {
            let essential = self.current.essential();
            let what = format!("key {}", self.current);
            let ask = match &self.size {
                Some((k, keys, values)) if *k == self.current => format!(
                    "Delete it, {} and {}?",
                    kit::count(*keys, "key", "keys"),
                    kit::count(*values, "value", "values")
                ),
                _ => "Delete it and all in it?".into(),
            };
            let delete = if essential {
                on('\u{E74D}', "Delete", C_DELETE_KEY, Kind::Off)
            } else {
                let asks = [ask.as_str(), "Really delete it all?"];
                let id = Id::Ctl(CTL, C_DELETE_KEY);
                self.armed.button('\u{E74D}', "Delete", &asks, &what, id)
            };
            let rename = if essential { Kind::Off } else { Kind::Normal };
            let mut v = vec![
                on('\u{E8F4}', "New key", C_NEW_KEY, Kind::Normal),
                on('\u{E710}', "New value", C_NEW_VALUE, Kind::Normal),
                on('\u{E8AC}', "Rename", C_RENAME_KEY, rename),
                delete,
                on('\u{E74E}', "Export", C_EXPORT, Kind::Normal),
            ];
            if self.undo.is_some() {
                v.push(on('\u{E7A7}', "Undo", C_UNDO, Kind::Normal));
            }
            // Only what fits.
            let mut used = 0.0;
            v.retain(|b| {
                used += ui.button_w(b) + 8.0;
                used <= right.w + 8.0
            });
            ui.buttons_left(right.x, top, 32.0, &v);
        }
        top += 32.0 + 8.0;
        let h = self.card_height();
        let bottom = if h > 0.0 {
            right.bottom() - h - GAP
        } else {
            right.bottom()
        };
        let list = Rect::new(right.x, top, right.w, (bottom - top).max(0.0));
        self.area = list;
        if self.showing_results {
            if self.found.is_empty() {
                self.area = Rect::default();
                let t = if self.searching {
                    "Searching…"
                } else {
                    "Nothing found."
                };
                ui.empty(list, t);
            } else {
                ui.table(&mut self.results, list);
            }
        } else if let Some(e) = &self.error {
            self.area = Rect::default();
            let (Note::Info(t) | Note::Bad(t) | Note::Admin(t)) = e;
            ui.empty(list, t);
        } else if self.values.is_empty() {
            self.area = Rect::default();
            ui.empty(list, "No values in this key.");
        } else {
            if std::mem::take(&mut self.reveal) && self.table.selected.is_some() {
                self.table.step(0, list);
            }
            ui.table(&mut self.table, list);
        }
        if h > 0.0 {
            let at = Rect::new(right.x, right.bottom() - h, right.w, h);
            self.draw_card(ui, at);
        }
    }

    fn table_hit(&self, x: f32, y: f32) -> Option<table::Hit> {
        if self.area.w <= 0.0 {
            return None;
        }
        let t = if self.showing_results {
            &self.results
        } else {
            &self.table
        };
        t.hit(self.area, None, x, y)
    }

    fn click(&mut self, id: Id, cx: &Cx<'_>) {
        match id {
            Id::Table(h) if self.showing_results => {
                self.results.click(h);
                self.show_found(cx.win, false);
            }
            Id::Table(h) => {
                self.table.click(h);
                if matches!(h, table::Hit::Row(_)) {
                    self.edit_selected();
                }
            }
            Id::Ctl(TREE, i) => {
                let Some(key) = self.keys.get(i).cloned() else {
                    return;
                };
                if self.showing_results {
                    self.close_results();
                }
                if key == self.current && self.tree.rows[i].open.is_some() {
                    self.toggle(&key, cx.win);
                } else {
                    self.go(key, cx.win);
                }
                self.focus = Focus::Search;
            }
            Id::Ctl(k, i) if k == TREE + 1 => {
                if let Some(key) = self.keys.get(i).cloned() {
                    self.toggle(&key, cx.win);
                }
            }
            Id::Ctl(LINE, i) => {
                self.focus = Focus::Line(i);
                if let Some(f) = self.lines.get_mut(i) {
                    f.click(cx);
                }
            }
            Id::Ctl(KIND, i) => {
                if let Some(k) = ValueKind::NEW.get(i) {
                    self.card = Some(Card::NewValue(*k));
                    if *k != ValueKind::List {
                        self.lines.truncate(1);
                    }
                }
            }
            Id::Ctl(CTL, C_ADDRESS) => {
                if self.focus == Focus::Address {
                    self.address.click(cx);
                } else {
                    self.focus = Focus::Address;
                    self.address.select_all();
                }
            }
            Id::Ctl(CTL, C_SEARCH) => {
                self.focus = Focus::Search;
                self.search.click(cx);
            }
            Id::Ctl(CTL, C_NAME) => {
                self.focus = Focus::Name;
                self.name.click(cx);
            }
            Id::Ctl(CTL, C_NEW_KEY) => self.start(Card::NewKey, ""),
            Id::Ctl(CTL, C_NEW_VALUE) => self.start(Card::NewValue(ValueKind::Text), ""),
            Id::Ctl(CTL, C_RENAME_KEY) => {
                if !self.current.essential() {
                    let name = self.current.name().to_string();
                    self.start(Card::RenameKey, &name);
                }
            }
            Id::Ctl(CTL, C_RENAME_VALUE) => {
                if let Some(Card::Value(v)) = &self.card {
                    let name = v.name.clone();
                    self.start(Card::RenameValue(name.clone()), &name);
                }
            }
            Id::Ctl(CTL, C_DELETE_KEY) => self.delete_key(cx.win),
            Id::Ctl(CTL, C_DELETE_VALUE) => self.delete_value(cx.win),
            Id::Ctl(CTL, C_EXPORT) => self.export(cx.win),
            Id::Ctl(CTL, C_UNDO) => self.take_back(cx.win),
            Id::Ctl(CTL, C_SAVE) => self.save(cx.win),
            Id::Ctl(CTL, C_CANCEL) => {
                self.card = None;
                self.table.selected = None;
                self.focus = Focus::Search;
            }
            Id::Ctl(CTL, C_ADD_LINE) => {
                self.lines.push(Field::default());
                self.focus = Focus::Line(self.lines.len() - 1);
            }
            Id::Ctl(CTL, C_COPY) => {
                let data = self.data();
                self.copy(cx, &data, "Copied the data");
            }
            Id::Ctl(CTL, C_COPY_PATH) => {
                let path = self.current.to_string();
                self.copy(cx, &path, "Copied the path");
            }
            Id::Ctl(CTL, C_STOP) => self.stop.store(true, Ordering::Relaxed),
            Id::Ctl(CTL, C_CLOSE) => self.close_results(),
            Id::Ctl(CTL, C_SHOW) => self.show_found(cx.win, true),
            _ => {}
        }
    }

    fn menu_key(&self) -> Option<(Id, (f32, f32))> {
        self.tree.menu_place()
    }

    fn menu(&mut self, id: Id, cx: &Cx<'_>) -> Vec<Entry> {
        let key = match id {
            Id::Ctl(k, i) if k == TREE || k == TREE + 1 => self.keys.get(i).cloned(),
            _ => None,
        };
        let Some(key) = key else {
            return Vec::new();
        };
        let item = |id, glyph, label: &str, danger| Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger,
        };
        let essential = key.essential();
        let mut v = vec![Entry::Header(key.name().to_string())];
        if key != self.current {
            self.go(key, cx.win);
        }
        v.push(item(C_NEW_KEY, '\u{E8F4}', "New key", false));
        v.push(item(C_NEW_VALUE, '\u{E710}', "New value", false));
        if !essential {
            v.push(item(C_RENAME_KEY, '\u{E8AC}', "Rename", false));
            v.push(item(C_DELETE_KEY, '\u{E74D}', "Delete…", true));
        }
        v.push(Entry::Separator);
        v.push(item(C_COPY_PATH, '\u{E8C8}', "Copy path", false));
        v.push(item(C_EXPORT, '\u{E74E}', "Export", false));
        v
    }

    fn pick(&mut self, id: usize, cx: &Cx<'_>) {
        self.click(Id::Ctl(CTL, id), cx);
    }

    fn key(&mut self, vk: u16, ctrl: bool, shift: bool, cx: &Cx<'_>) -> bool {
        match vk {
            k if k == VK_RETURN.0 => {
                match self.focus {
                    Focus::Search => self.start_search(cx.win),
                    Focus::Address => self.go_to_address(cx.win),
                    Focus::Line(i) => {
                        let list = match &self.card {
                            Some(Card::Value(v)) => v.kind == ValueKind::List,
                            Some(Card::NewValue(k)) => *k == ValueKind::List,
                            _ => false,
                        };
                        if list && !ctrl {
                            self.lines.insert(i + 1, Field::default());
                            self.focus = Focus::Line(i + 1);
                        } else {
                            self.save(cx.win);
                        }
                    }
                    Focus::Name => match &self.card {
                        Some(Card::NewValue(_)) => self.focus = Focus::Line(0),
                        _ => self.save(cx.win),
                    },
                }
                return true;
            }
            k if k == VK_ESCAPE.0 => {
                if self.card.is_some() {
                    self.card = None;
                    self.table.selected = None;
                } else if self.focus == Focus::Address {
                    self.address.set(&self.current.to_string());
                } else if self.showing_results {
                    self.close_results();
                } else {
                    self.search.set("");
                }
                self.focus = Focus::Search;
                return true;
            }
            // As in a browser, and as regedit has it.
            k if ctrl && (k == u16::from(b'L') || k == u16::from(b'D')) => {
                self.focus = Focus::Address;
                self.address.select_all();
                return true;
            }
            _ => {}
        }
        if let Focus::Line(i) = self.focus {
            let n = self.lines.len();
            if (vk == VK_UP.0 || vk == VK_DOWN.0) && (n > 1 || !self.showing_results) {
                let to = if vk == VK_UP.0 {
                    i.saturating_sub(1)
                } else {
                    (i + 1).min(n.saturating_sub(1))
                };
                self.focus = Focus::Line(to);
                return true;
            }
        }
        let step = match vk {
            k if k == VK_DOWN.0 => 1,
            k if k == VK_UP.0 => -1,
            k if k == VK_NEXT.0 => 14,
            k if k == VK_PRIOR.0 => -14,
            _ => 0,
        };
        if step != 0 {
            if self.showing_results {
                self.results.step(step, self.area);
                self.show_found(cx.win, false);
            } else if self.tree.step(step)
                && let Some(key) = self
                    .tree
                    .selected_at()
                    .and_then(|i| self.keys.get(i))
                    .cloned()
            {
                self.go(key, cx.win);
            }
            return true;
        }
        if self.focus == Focus::Search
            && self.search.text.is_empty()
            && (vk == VK_LEFT.0 || vk == VK_RIGHT.0)
        {
            let key = self.current.clone();
            let row = self.tree.selected_at().and_then(|i| self.tree.rows[i].open);
            match (vk == VK_RIGHT.0, row) {
                (true, Some(false)) | (false, Some(true)) => self.toggle(&key, cx.win),
                (false, _) => {
                    if let Some(up) = key.parent() {
                        self.go(up, cx.win);
                    }
                }
                _ => {}
            }
            return true;
        }
        self.field().key(vk, shift) != Typed::No
    }

    fn char(&mut self, c: char, cx: &Cx<'_>) -> bool {
        self.field().char(c, cx.win) != Typed::No
    }

    fn wheel(&mut self, notches: f32, x: f32, y: f32) {
        if self.tree.wheel(notches, x, y) {
            return;
        }
        let area = self.area;
        if self.showing_results {
            self.results.wheel(notches, area);
        } else {
            self.table.wheel(notches, area);
        }
    }

    fn footer(&self) -> String {
        let n = kit::count(self.values.len(), "value", "values");
        format!("{n} in {}. Changes here take effect at once.", self.current)
    }

    fn note(&mut self) -> &mut Option<Note> {
        &mut self.note
    }

    fn waiting(&self) -> bool {
        self.armed.waiting()
    }

    fn demo(&mut self) {
        match std::env::var("CROWSHELL_SNAPSHOT_SEARCH") {
            Ok(what) => {
                let key = Key::new(Root::CurrentUser, r"Software\Microsoft\Windows");
                self.go(key, None);
                self.search.set(&what);
                self.start_search(None);
            }
            Err(_) => {
                self.wanted = Some((self.current.clone(), "UserPreferencesMask".into()));
                let key = Key::new(Root::CurrentUser, r"Control Panel\Desktop");
                self.go(key, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::Styles;

    #[test]
    fn file_names_are_allowed_ones() {
        assert_eq!(file_name(r#"a\b:c*"d""#), "a-b-c--d-");
        assert_eq!(file_name(" .x. "), "x");
    }

    /// The tool without a window, used as a person would.
    struct Rig {
        t: Registry,
        r: Renderer,
        st: Styles,
        dir: PathBuf,
        hits: Vec<(Rect, Id)>,
    }

    impl Rig {
        fn new() -> Self {
            let r = Renderer::new().unwrap();
            let dir = std::env::temp_dir().join(format!("crow-manage-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let mut t = Registry::new(&r).unwrap();
            t.keep_in = dir.clone();
            t.refresh(None);
            let mut rig = Self {
                st: Styles::new(&r).unwrap(),
                t,
                r,
                dir,
                hits: Vec::new(),
            };
            rig.settle();
            rig
        }

        /// Waits for the workers, and draws.
        fn settle(&mut self) {
            let end = Instant::now() + Duration::from_secs(20);
            while self.t.busy() && Instant::now() < end {
                self.t.poll(None);
                std::thread::sleep(Duration::from_millis(2));
            }
            self.t.poll(None);
            assert!(!self.t.busy());
            let Rig {
                t,
                r,
                st,
                dir,
                hits,
            } = self;
            hits.clear();
            let path = dir.join("frame.png");
            r.snapshot(1280, 800, 96, &path.to_string_lossy(), |c| {
                let page = Page {
                    bar: Rect::new(400.0, 38.0, 852.0, 36.0),
                    body: Rect::new(248.0, 92.0, 1004.0, 664.0),
                };
                t.draw(&mut Ui::new(c, r, st, None, hits), page);
            })
            .unwrap();
        }

        /// Clicks on something, which must be there.
        fn click(&mut self, id: Id) {
            let (at, _) = *self
                .hits
                .iter()
                .find(|(_, i)| *i == id)
                .unwrap_or_else(|| panic!("{id:?} is not to be seen"));
            let cx = Cx {
                win: None,
                r: &self.r,
                st: &self.st,
                at: (at.x + at.w / 2.0, at.y + at.h / 2.0),
            };
            self.t.note = None;
            self.t.click(id, &cx);
            self.settle();
        }

        fn ctl(&mut self, id: usize) {
            self.click(Id::Ctl(CTL, id));
        }

        fn write(&mut self, s: &str) {
            let Rig { t, r, st, .. } = self;
            let cx = Cx {
                win: None,
                r,
                st,
                at: (0.0, 0.0),
            };
            // Over what is there.
            t.char('\u{1}', &cx);
            for c in s.chars() {
                t.char(c, &cx);
            }
        }

        fn enter(&mut self) {
            let Rig { t, r, st, .. } = self;
            let cx = Cx {
                win: None,
                r,
                st,
                at: (0.0, 0.0),
            };
            t.key(VK_RETURN.0, false, false, &cx);
            self.settle();
        }
    }

    fn test_key() -> String {
        format!("manage-{}", std::process::id())
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
            let above = Key::new(Root::CurrentUser, r"Software\CrowShellTest");
            let _ = registry::delete_key(&above.child(&test_key()));
            // Unless another test still uses it.
            if registry::keys(&above).is_ok_and(|k| k.is_empty()) {
                let _ = registry::delete_key(&above);
            }
        }
    }

    /// Everything that changes something, in a key of its own that is deleted.
    #[test]
    fn what_changed_is_shown_where_the_user_still_is() {
        let key = |p| Key::new(Root::CurrentUser, p);
        let (a, b, ab, c) = (key("A"), key(r"A\B"), key(r"A\B\C"), key("Ab"));
        // A value was saved in A.
        assert!(follows(&a, &a, &a));
        assert!(!follows(&b, &a, &a) && !follows(&c, &a, &a));
        // A\B was made in A.
        assert!(follows(&a, &a, &b) && !follows(&c, &a, &b));
        // A\B was deleted, and with it what is in it.
        assert!(follows(&b, &b, &a) && follows(&ab, &b, &a));
        assert!(!follows(&a, &b, &a) && !follows(&c, &b, &a));
    }

    #[test]
    fn a_key_from_beginning_to_end() {
        let _com = crow_win32::com::init_sta();
        let above = Key::new(Root::CurrentUser, r"Software\CrowShellTest");
        let name = test_key();
        let key = above.child(&name);
        let _ = registry::create_key(&above);
        let mut rig = Rig::new();

        // Goes there by the address bar, and makes a key.
        rig.ctl(C_ADDRESS);
        rig.write(r"hkcu\software\CrowShellTest");
        rig.enter();
        assert_eq!(rig.t.note, None);
        rig.ctl(C_NEW_KEY);
        rig.write(&name);
        rig.enter();
        assert_eq!(rig.t.current.name(), name);
        assert!(registry::values(&key).unwrap().is_empty());
        assert!(rig.t.tree.selected_at().is_some(), "not in the tree");

        // A value: text, then changed, taken back, renamed.
        rig.ctl(C_NEW_VALUE);
        rig.write("color");
        rig.enter();
        rig.write("blue");
        rig.enter();
        let text = |n: &str| registry::value(&key, n).unwrap().map(|v| v.text());
        assert_eq!(text("color").as_deref(), Some("blue"));
        assert!(matches!(rig.t.card, Some(Card::Value(_))));
        rig.click(Id::Ctl(LINE, 0));
        rig.write("red");
        rig.settle();
        rig.ctl(C_SAVE);
        assert_eq!(text("color").as_deref(), Some("red"));
        rig.ctl(C_UNDO);
        assert_eq!(text("color").as_deref(), Some("blue"));
        rig.ctl(C_RENAME_VALUE);
        rig.write("hue");
        rig.enter();
        assert_eq!(text("color"), None);
        assert_eq!(text("hue").as_deref(), Some("blue"));

        // A number that is none is not saved.
        rig.ctl(C_NEW_VALUE);
        rig.write("count");
        rig.click(Id::Ctl(KIND, 3));
        rig.click(Id::Ctl(LINE, 0));
        rig.write("many");
        rig.settle();
        rig.ctl(C_SAVE);
        assert!(matches!(rig.t.note, Some(Note::Bad(_))));
        rig.write("0x20");
        rig.settle();
        rig.ctl(C_SAVE);
        assert_eq!(text("count").as_deref(), Some("32 (0x20)"));

        // Deleting a value takes two clicks.
        rig.ctl(C_DELETE_VALUE);
        assert!(text("count").is_some());
        rig.t.armed.later();
        rig.ctl(C_DELETE_VALUE);
        assert_eq!(text("count"), None);

        // Searching finds the value.
        rig.ctl(C_SEARCH);
        rig.write("BLUE");
        rig.enter();
        assert_eq!(rig.t.found.len(), 1);
        rig.ctl(C_CLOSE);

        // Deleting the key takes three, says what goes, and keeps a copy.
        rig.ctl(C_DELETE_KEY);
        assert_eq!(rig.t.size, Some((key.clone(), 0, 1)));
        rig.t.armed.later();
        rig.ctl(C_DELETE_KEY);
        assert!(registry::values(&key).is_ok());
        rig.t.armed.later();
        rig.ctl(C_DELETE_KEY);
        assert!(registry::values(&key).is_err());
        assert_eq!(rig.t.current.path, r"Software\CrowShellTest");
        let kept = std::fs::read_dir(&rig.dir).unwrap().flatten();
        let reg: Vec<_> = kept
            .filter(|f| f.path().extension().is_some_and(|e| e == "reg"))
            .collect();
        assert_eq!(reg.len(), 1);
        // What is Windows' own has no button that deletes.
        rig.t.go(Key::new(Root::LocalMachine, "SOFTWARE"), None);
        rig.settle();
        assert!(!rig.hits.iter().any(|h| h.1 == Id::Ctl(CTL, C_DELETE_KEY)));
    }
}
