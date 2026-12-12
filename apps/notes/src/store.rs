//! The notes, kept in `%LOCALAPPDATA%\CrowShell\notes.ini`: a section for each, `[note]` or,
//! for 30 days after it was thrown away, `[deleted]`. `CROWSHELL_NOTES_FILE` names another
//! file (checks). The same keys as the sticky notes among CrowShell's gadgets had, which
//! come here by way of `notes-arrived.ini` ([`Store::take_arrived`]).

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::edit::Edit;
use crate::paper;
use crate::place::Place;

/// How long a deleted note can be brought back.
pub const KEPT_DAYS: u64 = 30;
const DAY: u64 = 24 * 60 * 60;

pub const SIZE: (f32, f32) = (232.0, 216.0);
pub const MIN: (f32, f32) = (130.0, 100.0);
pub const MAX: (f32, f32) = (1600.0, 1600.0);
pub const TEXT_SIZE: f32 = 14.0;
pub const TEXT_SIZES: (f32, f32) = (9.0, 40.0);
/// How solid a note can be, in percent.
pub const OPACITIES: [u8; 5] = [100, 80, 60, 40, 20];

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[derive(Clone, PartialEq, Debug)]
pub struct Note {
    pub id: u32,
    /// `None` until it has been put somewhere.
    pub place: Option<Place>,
    pub size: (f32, f32),
    /// One of [`paper::PAPERS`].
    pub color: usize,
    /// `None`: the one notes have by themselves.
    pub font: Option<String>,
    pub text_size: f32,
    pub opacity: u8,
    /// Above all windows.
    pub top: bool,
    /// On the desktop, below all windows.
    pub desktop: bool,
    pub text: String,
    pub looks: String,
    pub lines: String,
    /// When it was last written on.
    pub changed: u64,
    /// When to say so.
    pub remind: Option<u64>,
    /// When it was thrown away.
    pub deleted: Option<u64>,
    /// What this version does not know.
    pub rest: BTreeMap<String, String>,
}

impl Note {
    pub fn new() -> Self {
        Self {
            id: 0,
            place: None,
            size: SIZE,
            color: 0,
            font: None,
            text_size: TEXT_SIZE,
            opacity: 100,
            top: false,
            desktop: false,
            text: String::new(),
            looks: String::new(),
            lines: String::new(),
            changed: now(),
            remind: None,
            deleted: None,
            rest: BTreeMap::new(),
        }
    }

    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    pub fn edit(&self) -> Edit {
        Edit::read(&self.text, &self.looks, &self.lines)
    }

    /// Its first line with something on it, for lists.
    pub fn title(&self) -> String {
        let line = self.text.lines().map(str::trim).find(|l| !l.is_empty());
        let Some(line) = line else {
            return "Empty note".into();
        };
        match line.char_indices().nth(42) {
            Some((i, _)) => format!("{}\u{2026}", line[..i].trim_end()),
            None => line.into(),
        }
    }

    fn read(&mut self, k: &str, v: &str) {
        let yes = v == "yes";
        let number = || v.parse::<f32>().ok().filter(|n| n.is_finite());
        match k {
            "id" => self.id = v.parse().unwrap_or(0),
            "place" => self.place = Place::parse(v),
            "width" => {
                if let Some(n) = number() {
                    self.size.0 = n.clamp(MIN.0, MAX.0);
                }
            }
            "height" => {
                if let Some(n) = number() {
                    self.size.1 = n.clamp(MIN.1, MAX.1);
                }
            }
            "color" => self.color = paper::find(v).unwrap_or(0),
            "font" => self.font = Some(v.into()),
            // The gadgets' notes: in a hand's writing or not.
            "hand" => {
                if v == "no" {
                    self.font = Some("Segoe UI".into());
                }
            }
            "text_size" => {
                if let Some(n) = number() {
                    self.text_size = n.clamp(TEXT_SIZES.0, TEXT_SIZES.1);
                }
            }
            "opacity" => {
                if let Some(n) = v.parse().ok().filter(|n| (10..=100).contains(n)) {
                    self.opacity = n;
                }
            }
            "top" => self.top = yes,
            "desktop" => self.desktop = yes,
            "text" => self.text = v.into(),
            "looks" => self.looks = v.into(),
            "lines" => self.lines = v.into(),
            "changed" => self.changed = v.parse().unwrap_or(0),
            "remind" => self.remind = v.parse().ok(),
            "deleted" => self.deleted = v.parse().ok(),
            _ => {
                self.rest.insert(k.into(), v.into());
            }
        }
    }

    fn write(&self, out: &mut String) {
        let gone = self.deleted.is_some();
        out.push_str(if gone { "\n[deleted]\n" } else { "\n[note]\n" });
        let mut line = |k: &str, v: &str| out.push_str(&format!("{k} = {}\n", escape(v)));
        line("id", &self.id.to_string());
        if let Some(t) = self.deleted {
            line("deleted", &t.to_string());
        }
        if let Some(p) = &self.place {
            line("place", &p.to_text());
        }
        line("width", &self.size.0.to_string());
        line("height", &self.size.1.to_string());
        line("color", paper::PAPERS[self.color].key);
        if let Some(f) = &self.font {
            line("font", f);
        }
        line("text_size", &self.text_size.to_string());
        line("opacity", &self.opacity.to_string());
        line("top", if self.top { "yes" } else { "no" });
        line("desktop", if self.desktop { "yes" } else { "no" });
        line("changed", &self.changed.to_string());
        if let Some(t) = self.remind {
            line("remind", &t.to_string());
        }
        line("text", &self.text);
        if !self.looks.is_empty() {
            line("looks", &self.looks);
        }
        if !self.lines.is_empty() {
            line("lines", &self.lines);
        }
        for (k, v) in &self.rest {
            line(k, v);
        }
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    // Spaces at the ends would be lost with the line's; others than a space or a tab (an
    // ideographic space begins many a Japanese paragraph) as their number.
    let mark = |c: char| match c {
        ' ' => "\\s".to_string(),
        '\t' => "\\t".to_string(),
        c => format!("\\u{{{:x}}}", u32::from(c)),
    };
    if out.starts_with(char::is_whitespace) {
        let c = out.remove(0);
        out.insert_str(0, &mark(c));
    }
    if out.ends_with(char::is_whitespace)
        && let Some(c) = out.pop()
    {
        out.push_str(&mark(c));
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('s') => out.push(' '),
            Some('t') => out.push('\t'),
            Some('u') => {
                let rest = it.as_str();
                let c = rest
                    .strip_prefix('{')
                    .and_then(|r| r.split_once('}'))
                    .and_then(|(hex, _)| u32::from_str_radix(hex, 16).ok())
                    .and_then(char::from_u32);
                match c {
                    Some(c) => {
                        out.push(c);
                        let n = rest.find('}').map_or(0, |i| i + 1);
                        it = rest[n..].chars();
                    }
                    None => out.push('u'),
                }
            }
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

pub struct Store {
    /// The notes were on the screen when the program last ended by itself (or with Windows).
    pub open: bool,
    notes: Vec<Note>,
    next: u32,
    /// Sections this version does not know.
    unknown: String,
    /// Where it is saved; `None`: nowhere.
    path: Option<PathBuf>,
    /// It could not be saved the last time.
    failed: bool,
}

fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell"))
}

/// With a file of its own: a check, not the user's notes.
pub fn checking() -> bool {
    std::env::var_os("CROWSHELL_NOTES_FILE").is_some()
}

pub fn path() -> Option<PathBuf> {
    match std::env::var_os("CROWSHELL_NOTES_FILE") {
        Some(p) => Some(p.into()),
        None => Some(folder()?.join("notes.ini")),
    }
}

/// `notes.ini` and something.
fn beside(path: &Path, end: &str) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(end);
    s.into()
}

/// Writes a file so that it is either the old or the new one, whatever happens.
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = beside(path, ".tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

const HEAD: &str = "# CrowShell's sticky notes.";

impl Store {
    pub fn empty() -> Self {
        Self {
            open: true,
            notes: Vec::new(),
            next: 1,
            unknown: String::new(),
            path: None,
            failed: false,
        }
    }

    /// Reads the notes. An error: there are some that cannot be read now, and must not be
    /// written over.
    pub fn load() -> std::io::Result<Self> {
        let path = path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        Self::load_from(&path)
    }

    /// Reads the notes only to show them: nothing of it is ever saved.
    pub fn look() -> Self {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .map(|b| Self::parse(&String::from_utf8_lossy(&b)))
            .unwrap_or_else(Self::empty)
    }

    fn load_from(path: &Path) -> std::io::Result<Self> {
        let read = |p: &Path| match std::fs::read(p) {
            Ok(b) => Ok(Some(String::from_utf8_lossy(&b).into_owned())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        };
        let backup = beside(path, ".bak");
        let mut s = match read(path)? {
            Some(t)
                if t.trim_start_matches('\u{FEFF}').starts_with(HEAD) || t.contains("[note]") =>
            {
                // As it is now, for the day it is not any more.
                let _ = std::fs::copy(path, &backup);
                Self::parse(&t)
            }
            Some(_) => {
                // Something happened to it: it is put aside, and the last good one used.
                eprintln!("notes.ini is damaged");
                let _ = std::fs::rename(path, beside(path, &format!(".damaged-{}", now())));
                read(&backup)?.map_or_else(Self::empty, |t| Self::parse(&t))
            }
            None => read(&backup)?.map_or_else(Self::empty, |t| Self::parse(&t)),
        };
        s.path = Some(path.into());
        s.forget(now());
        Ok(s)
    }

    /// Lets go of what was deleted long ago.
    fn forget(&mut self, now: u64) {
        self.notes.retain(|n| {
            n.deleted
                .is_none_or(|t| now.saturating_sub(t) < KEPT_DAYS * DAY)
        });
    }

    pub fn parse(text: &str) -> Self {
        let mut s = Self::empty();
        // Whether the section being read is one we know.
        let mut known = None;
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let line = line.trim();
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                let ours = matches!(name, "note" | "deleted");
                known = Some(ours);
                if ours {
                    let mut n = Note::new();
                    n.changed = 0;
                    n.deleted = (name == "deleted").then_some(0);
                    s.notes.push(n);
                    continue;
                }
            }
            match known {
                Some(false) => {
                    s.unknown.push_str(line);
                    s.unknown.push('\n');
                }
                Some(true) => {
                    if let (Some((k, v)), Some(n)) = (line.split_once('='), s.notes.last_mut()) {
                        n.read(k.trim(), &unescape(v.trim()));
                    }
                }
                None => {
                    if let Some((k, v)) = line.split_once('=')
                        && k.trim() == "open"
                    {
                        s.open = v.trim() != "no";
                    }
                }
            }
        }
        s.number();
        s
    }

    /// Every note has an id of its own.
    fn number(&mut self) {
        let mut seen = std::collections::HashSet::new();
        let mut next = 1 + self.notes.iter().map(|n| n.id).max().unwrap_or(0);
        for n in &mut self.notes {
            if n.id == 0 || !seen.insert(n.id) {
                n.id = next;
                seen.insert(next);
                next += 1;
            }
        }
        self.next = next;
    }

    pub fn to_text(&self) -> String {
        let open = if self.open { "yes" } else { "no" };
        let mut out = format!("{HEAD}\nopen = {open}\n");
        for n in &self.notes {
            n.write(&mut out);
        }
        if !self.unknown.is_empty() {
            out.push('\n');
            out.push_str(&self.unknown);
        }
        out
    }

    pub fn save(&mut self) {
        let Some(p) = &self.path else { return };
        let r = write_whole(p, &self.to_text());
        self.failed = r.is_err();
        if let Err(e) = r {
            eprintln!("notes not saved: {e}");
        }
    }

    /// What is on the screen could not be saved.
    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn set_open(&mut self, open: bool) {
        if self.open != open {
            self.open = open;
            self.save();
        }
    }

    /// The notes there are.
    pub fn all(&self) -> impl Iterator<Item = &Note> {
        self.notes.iter().filter(|n| n.deleted.is_none())
    }

    /// The deleted ones, the last one first.
    pub fn deleted(&self) -> Vec<&Note> {
        let mut v: Vec<&Note> = self.notes.iter().filter(|n| n.deleted.is_some()).collect();
        v.sort_by_key(|n| std::cmp::Reverse(n.deleted));
        v
    }

    pub fn get(&self, id: u32) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    /// Adds a note and returns its id.
    pub fn add(&mut self, mut n: Note) -> u32 {
        n.id = self.next;
        self.next += 1;
        self.notes.push(n);
        self.save();
        self.next - 1
    }

    /// Replaces a note and saves, if it changed.
    pub fn update(&mut self, n: &Note) {
        if let Some(x) = self.notes.iter_mut().find(|x| x.id == n.id)
            && (x != n || self.failed)
        {
            *x = n.clone();
            self.save();
        }
    }

    /// Throws a note away: for 30 days, if something is written on it, for good if not.
    pub fn bury(&mut self, id: u32) {
        let now = now();
        for n in self.notes.iter_mut().filter(|n| n.id == id) {
            n.deleted = Some(now);
            n.remind = None;
        }
        self.notes.retain(|n| n.id != id || !n.is_blank());
        self.forget(now);
        self.save();
    }

    /// What was due at `now` is not any more; those notes.
    pub fn take_due(&mut self, now: u64) -> Vec<u32> {
        let mut due = Vec::new();
        for n in self.notes.iter_mut().filter(|n| n.deleted.is_none()) {
            if n.remind.is_some_and(|t| t <= now) {
                n.remind = None;
                due.push(n.id);
            }
        }
        if !due.is_empty() {
            self.save();
        }
        due
    }

    /// Something is still to be reminded of.
    pub fn reminds(&self) -> bool {
        self.all().any(|n| n.remind.is_some())
    }

    /// Takes a thrown away note back.
    pub fn dig(&mut self, id: u32) -> bool {
        let Some(n) = self
            .notes
            .iter_mut()
            .find(|n| n.id == id && n.deleted.is_some())
        else {
            return false;
        };
        n.deleted = None;
        self.save();
        true
    }

    /// Takes in the notes that the gadgets hand over. How many there were.
    pub fn take_arrived(&mut self) -> usize {
        let Some(p) = self.path.as_ref().and_then(|p| arrived(p)) else {
            return 0;
        };
        let Ok(text) = std::fs::read_to_string(&p) else {
            return 0;
        };
        let n = self.take(&text);
        self.save();
        if !self.failed {
            let _ = std::fs::remove_file(&p);
        }
        n
    }

    fn take(&mut self, text: &str) -> usize {
        let came = Self::parse(text).notes;
        let n = came.len();
        for mut note in came {
            note.id = self.next;
            self.next += 1;
            note.changed = now();
            self.notes.push(note);
        }
        n
    }
}

/// Where the gadgets leave their notes, beside ours.
fn arrived(path: &Path) -> Option<PathBuf> {
    Some(path.parent()?.join("notes-arrived.ini"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("crow-notes-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }

        fn file(&self) -> PathBuf {
            self.0.join("notes.ini")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn note(text: &str) -> Note {
        Note {
            text: text.into(),
            ..Note::new()
        }
    }

    #[test]
    fn comes_back_as_it_was_kept() {
        let f = Folder::new("kept");
        let mut s = Store::load_from(&f.file()).unwrap();
        assert!(s.open && s.all().count() == 0);
        let mut n = note(" two\\three\nlines = 4 \n[clock]\t");
        n.place = Place::parse("GSM5B09#5&2c&0&UID123|right|24|top|-8");
        assert!(n.place.is_some());
        n.size = (300.0, 150.5);
        n.color = 3;
        n.font = Some("Ink Free".into());
        n.looks = "4b 2>3".into();
        n.lines = "* oc".into();
        n.desktop = true;
        n.remind = Some(5_000_000_000);
        n.id = s.add(n.clone());
        let other = s.add(note("another"));
        s.bury(other);
        s.set_open(false);
        let mut back = Store::load_from(&f.file()).unwrap();
        assert!(!back.open);
        assert_eq!(back.all().collect::<Vec<_>>(), [&n]);
        assert_eq!(back.deleted()[0].text, "another");
        // And comes back when it is asked for.
        assert!(back.dig(other) && !back.dig(other));
        assert_eq!(back.all().count(), 2);
        let third = back.add(note("third"));
        assert!(third > other);
    }

    /// Japanese paragraphs begin with an ideographic space; a note's text ends where it ends.
    #[test]
    fn every_space_at_the_ends_stays() {
        for text in [
            "\u{3000}日本\u{3000}",
            "\u{a0}a\u{2028}",
            " \t x \t ",
            "\\u{3000}",
            "a\\u{zz}\\u",
        ] {
            let mut s = Store::empty();
            s.add(note(text));
            let back = Store::parse(&s.to_text());
            assert_eq!(back.all().next().unwrap().text, text);
        }
    }

    #[test]
    fn deleted_ones_go_in_time() {
        let mut s = Store::empty();
        let (a, b, c) = (s.add(note("a")), s.add(note("b")), s.add(note("  \n ")));
        s.bury(a);
        s.bury(c); // nothing on it
        assert_eq!(s.deleted().len(), 1);
        s.forget(now() + KEPT_DAYS * DAY - 60);
        assert_eq!(s.deleted().len(), 1);
        s.forget(now() + KEPT_DAYS * DAY + 60);
        assert!(s.deleted().is_empty());
        assert_eq!(s.all().map(|n| n.id).collect::<Vec<_>>(), [b]);
    }

    #[test]
    fn reminders_come_due_once() {
        let mut s = Store::empty();
        let mut n = note("a");
        n.remind = Some(1000);
        let a = s.add(n.clone());
        let gone = s.add(n);
        s.bury(gone);
        assert!(s.take_due(999).is_empty());
        assert!(s.reminds());
        assert_eq!(s.take_due(1000), [a]);
        assert!(s.take_due(5000).is_empty());
        assert!(!s.reminds());
    }

    #[test]
    fn the_gadgets_notes_come_along() {
        let f = Folder::new("gadgets");
        let mut s = Store::load_from(&f.file()).unwrap();
        s.add(note("mine"));
        // As version 0.0.1 of the gadgets wrote them.
        let old = "# CrowShell's gadgets.\n\n[note]\nplace = X|left|40|bottom|80\nsize = 100\n\
                   opacity = 80\ntop = yes\ncolor = pink\nhand = no\nheight = 180\n\
                   text = buy milk\\n\\\\o/ \\s\nwidth = 260\n\n[note]\nsize = 100\ntext = two\n";
        let inbox = f.0.join("notes-arrived.ini");
        std::fs::write(&inbox, old).unwrap();
        assert_eq!(s.take_arrived(), 2);
        assert!(!inbox.exists());
        assert_eq!(s.take_arrived(), 0);
        let back = Store::load_from(&f.file()).unwrap();
        let all: Vec<&Note> = back.all().collect();
        assert_eq!(all.len(), 3);
        let n = all[1];
        assert_eq!(n.text, "buy milk\n\\o/  ");
        assert_eq!(n.place, Place::parse("X|left|40|bottom|80"));
        assert_eq!(
            (n.size, n.opacity, n.top, n.desktop),
            ((260.0, 180.0), 80, true, false)
        );
        assert_eq!(paper::PAPERS[n.color].key, "pink");
        assert_eq!(n.font.as_deref(), Some("Segoe UI"));
        assert_eq!(all[2].font, None);
        // Their ids are their own.
        assert!(all[0].id != all[1].id && all[1].id != all[2].id);
    }

    #[test]
    fn a_damaged_file_costs_nothing() {
        let f = Folder::new("damaged");
        let mut s = Store::load_from(&f.file()).unwrap();
        s.add(note("precious"));
        let _ = Store::load_from(&f.file()).unwrap(); // keeps a copy
        std::fs::write(f.file(), [0u8; 4096]).unwrap();
        let back = Store::load_from(&f.file()).unwrap();
        assert_eq!(back.all().next().unwrap().text, "precious");
        // Gone altogether.
        let _ = std::fs::remove_file(f.file());
        let back = Store::load_from(&f.file()).unwrap();
        assert_eq!(back.all().count(), 1);
    }

    #[test]
    fn keeps_what_it_does_not_know() {
        let s =
            Store::parse("open = no\n[note]\nid = 7\nshape = star\nwidth = NaN\n[radio]\nx = 3\n");
        assert_eq!(s.all().next().unwrap().size, SIZE);
        let again = Store::parse(&s.to_text());
        assert_eq!(again.unknown.trim(), "[radio]\nx = 3");
        let n = again.all().next().unwrap();
        assert_eq!(n.rest.get("shape").map(String::as_str), Some("star"));
        assert!(!again.open && again.next == 8);
    }

    #[test]
    fn first_lines_are_titles() {
        assert_eq!(note("\n  Milk \nEggs").title(), "Milk");
        assert_eq!(note(" ").title(), "Empty note");
        let long = note(&"word ".repeat(40)).title();
        assert!(long.ends_with('\u{2026}') && long.chars().count() <= 43);
    }
}
