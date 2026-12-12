//! What the details strip says of a file that the user can change in place, as in Windows 7's
//! details pane: Title, Authors, Tags, Rating, Comments; a song's Artist, Album, Year, Genre,
//! Track; a photo's Date taken (`crow_win32::details`: Windows' own list for the kind of file,
//! written through its property handler). Click a value to change it; Enter or a click
//! elsewhere keeps it, Esc doesn't, Tab goes on to the next one; the stars are clicked (the
//! same star again takes them away). Of several files selected, what all of them have is
//! shown, "(multiple values)" where they differ, and changed in all of them.
//!
//! Read and written on a worker: a file on a share that is gone takes Windows 20 s to say so,
//! and a handler writes a whole copy of a big file. What is shown is what was read for the
//! files selected now; an answer for others is thrown away.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, channel};

use crow_win32::Win;
use crow_win32::details::{self, Change, Detail, Look};

use crate::pathbar::PathEdit;
use crate::worker::Worker;

/// At most so many files selected are read together.
pub const MOST: usize = 100;

/// What several files differ in.
pub const MIXED: &str = "(multiple values)";

/// One value in the strip, of all the files.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub d: Detail,
    /// The files have different values.
    pub mixed: bool,
}

impl Field {
    /// What is shown: the value, or "" for none.
    pub fn shown(&self) -> &str {
        match self.mixed {
            true => MIXED,
            false => &self.d.shown,
        }
    }

    /// How many stars it has, 0 to 5, as Windows counts them.
    pub fn stars(&self) -> u32 {
        stars_of(self.d.stars)
    }
}

/// Windows' value for so many stars (1, 25, 50, 75, 99), and back.
/// <https://learn.microsoft.com/en-us/windows/win32/properties/props-system-rating>
pub fn rating(stars: u32) -> u32 {
    match stars {
        0 => 0,
        1 => 1,
        n => ((n.min(5) - 1) * 25).min(99),
    }
}

pub fn stars_of(rating: u32) -> u32 {
    match rating {
        0 => 0,
        1..=12 => 1,
        13..=37 => 2,
        38..=62 => 3,
        63..=87 => 4,
        _ => 5,
    }
}

/// What all of `each` (the details of one file each) have, as one: writable where all are,
/// mixed where they differ. Of several files only what can be changed is kept. (Pure; unit
/// tested.)
pub fn merge(each: Vec<Vec<Detail>>) -> Vec<Field> {
    let several = each.len() > 1;
    let mut each = each.into_iter();
    let Some(first) = each.next() else {
        return Vec::new();
    };
    let mut fields: Vec<Field> = first
        .into_iter()
        .map(|d| Field { d, mixed: false })
        .collect();
    for other in each {
        fields.retain_mut(|f| {
            let Some(o) = other.iter().find(|o| o.name == f.d.name) else {
                return false;
            };
            f.d.writable &= o.writable;
            f.mixed |= o.text != f.d.text || o.stars != f.d.stars;
            true
        });
    }
    if several {
        fields.retain(|f| f.d.writable);
    }
    for f in fields.iter_mut().filter(|f| f.mixed) {
        f.d.text.clear();
        f.d.stars = 0;
    }
    fields
}

/// A value being typed.
pub struct Editing {
    /// Of [`Fields::list`].
    pub field: usize,
    pub edit: PathEdit,
    /// Of these files, which had this value.
    of: Vec<PathBuf>,
    was: String,
    /// What the field is.
    name: String,
    label: String,
    look: Look,
    mixed: bool,
}

enum Job {
    Read(u64, Vec<PathBuf>),
    Write(Vec<PathBuf>, Vec<(String, Change)>),
}

enum Done {
    Read(u64, Vec<Field>),
    /// The files written, and those that couldn't be, with why.
    Wrote(usize, Vec<(PathBuf, crow_win32::Error)>),
}

fn work(job: Job) -> Done {
    match job {
        Job::Read(n, paths) => Done::Read(n, read(&paths)),
        Job::Write(paths, changes) => {
            let failed = paths
                .iter()
                .filter_map(|p| details::write(p, &changes).err().map(|e| (p.clone(), e)))
                .collect();
            Done::Wrote(paths.len(), failed)
        }
    }
}

fn read(paths: &[PathBuf]) -> Vec<Field> {
    let each: Vec<Vec<Detail>> = paths
        .iter()
        .map(|p| details::read(p).unwrap_or_default())
        .collect();
    merge(each)
}

#[derive(Default)]
pub struct Fields {
    /// The files they are of.
    pub of: Vec<PathBuf>,
    pub list: Vec<Field>,
    /// `of` is being read.
    pub reading: bool,
    pub editing: Option<Editing>,
    /// Writes not yet done.
    pub saving: usize,
    /// What went wrong writing, not yet said.
    said: Option<String>,
    /// What the files wanted were worked out from: the selection's stamps.
    pub wanted_from: Option<[u64; 3]>,
    asked: u64,
    /// The newest read asked for, for the worker: older ones still waiting aren't done (going
    /// through a thousand files with the arrow keys reads one or two).
    newest: Arc<AtomicU64>,
    worker: Option<(Worker<Job>, Receiver<Done>)>,
}

impl Fields {
    /// `msg` is posted to `win` when something was read or written.
    pub fn start(&mut self, win: Win, msg: u32) {
        let (tx, rx) = channel();
        let newest = self.newest.clone();
        let worker = Worker::new("files-fields", move |job: Job| {
            if matches!(job, Job::Read(n, _) if n != newest.load(Relaxed)) {
                return;
            }
            if tx.send(work(job)).is_ok() {
                win.post(msg, 0, 0);
            }
        });
        self.worker = Some((worker, rx));
    }

    fn push(&mut self, job: Job) {
        if let Job::Read(n, _) = job {
            self.newest.store(n, Relaxed);
        }
        match &self.worker {
            Some((w, _)) => {
                w.push(job);
            }
            // A snapshot: at once.
            None => {
                let done = work(job);
                self.hear(done);
            }
        }
    }

    /// Shows the fields of `paths` (none for none). What is being typed for others is kept
    /// first: it is given back to be written.
    pub fn want(&mut self, paths: Vec<PathBuf>) -> Option<Editing> {
        if paths == self.of {
            return None;
        }
        let left = self.editing.take();
        self.of = paths;
        self.list.clear();
        self.asked += 1;
        self.reading = !self.of.is_empty();
        if self.reading {
            self.push(Job::Read(self.asked, self.of.clone()));
        }
        left
    }

    /// Reads them again (after they were written).
    fn again(&mut self) {
        self.asked += 1;
        if !self.of.is_empty() {
            self.reading = true;
            self.push(Job::Read(self.asked, self.of.clone()));
        }
    }

    /// Takes in what the worker did. What went wrong, for the status bar.
    pub fn take(&mut self) -> Option<String> {
        let done: Vec<Done> = match &self.worker {
            Some((_, rx)) => rx.try_iter().collect(),
            None => Vec::new(),
        };
        for d in done {
            self.hear(d);
        }
        self.said.take()
    }

    fn hear(&mut self, d: Done) {
        match d {
            Done::Read(n, list) => {
                if n == self.asked {
                    self.reading = false;
                    // A value being typed stays where it is.
                    self.list = list;
                    if let Some(e) = &self.editing
                        && e.field >= self.list.len()
                    {
                        self.editing = None;
                    }
                }
            }
            Done::Wrote(all, failed) => {
                self.saving = self.saving.saturating_sub(1);
                if let Some(t) = failure(all, &failed) {
                    self.said = Some(t);
                }
                self.again();
            }
        }
    }

    /// Starts typing field `i`, all of it selected.
    pub fn edit(&mut self, i: usize) -> bool {
        let Some(f) = self
            .list
            .get(i)
            .filter(|f| f.d.writable && f.d.look != Look::Stars)
        else {
            return false;
        };
        let mut edit = PathEdit::new(f.d.text.clone());
        edit.select_all();
        self.editing = Some(Editing {
            field: i,
            edit,
            of: self.of.clone(),
            was: f.d.text.clone(),
            name: f.d.name.clone(),
            label: f.d.label.clone(),
            look: f.d.look,
            mixed: f.mixed,
        });
        true
    }

    /// The writable field after (or before) `i` that is typed into.
    pub fn next(&self, i: usize, back: bool) -> Option<usize> {
        let typed = |k: &usize| {
            let f = &self.list[*k];
            f.d.writable && f.d.look != Look::Stars
        };
        match back {
            false => (i + 1..self.list.len()).find(typed),
            true => (0..i).rev().find(typed),
        }
    }

    /// Ends typing: what was typed is written when `keep` and it is another value. Not a
    /// number where one is wanted: it is said, and typing goes on.
    pub fn finish(&mut self, keep: bool) -> Result<(), String> {
        match self.editing.take() {
            Some(e) if keep => self.keep(e),
            _ => Ok(()),
        }
    }

    /// Writes what was typed in `e`: into the files shown, or ones that were (when the
    /// selection moved on meanwhile).
    pub fn keep(&mut self, e: Editing) -> Result<(), String> {
        let typed = e.edit.text.trim().to_string();
        if typed == e.was.trim() || (e.mixed && typed.is_empty()) {
            return Ok(());
        }
        if e.look == Look::Number && !typed.chars().all(|c| c.is_ascii_digit()) {
            let what = format!("{} is a whole number.", e.label);
            if e.of == self.of {
                self.editing = Some(e);
            }
            return Err(what);
        }
        if e.of == self.of
            && let Some(at) = self.list.get_mut(e.field)
        {
            // Shown as it will be at once; read again when written.
            let shown = match e.look {
                Look::Several => details::several(&typed).replace(';', "; "),
                _ => typed.clone(),
            };
            at.d.shown = shown.clone();
            at.d.text = shown;
            at.mixed = false;
        }
        self.saving += 1;
        let changes = vec![(e.name, Change::Text(typed))];
        self.push(Job::Write(e.of, changes));
        Ok(())
    }

    /// Field `i` gets so many stars; the stars it has take them away.
    pub fn rate(&mut self, i: usize, stars: u32) {
        let Some(f) = self.list.get_mut(i).filter(|f| f.d.writable) else {
            return;
        };
        let stars = match !f.mixed && f.stars() == stars {
            true => 0,
            false => stars,
        };
        f.d.stars = rating(stars);
        f.mixed = false;
        let changes = vec![(f.d.name.clone(), Change::Stars(rating(stars)))];
        self.saving += 1;
        self.push(Job::Write(self.of.clone(), changes));
    }
}

/// What to say when not all could be written: why for the first one.
fn failure(all: usize, failed: &[(PathBuf, crow_win32::Error)]) -> Option<String> {
    let (path, e) = failed.first()?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let why = why(e);
    Some(match (all, failed.len()) {
        (1, _) => format!("Couldn't change {name}: {why}"),
        (all, n) => format!("Couldn't change {n} of {all} files. {name}: {why}"),
    })
}

/// Why a file couldn't be written, in words.
fn why(e: &crow_win32::Error) -> String {
    use crow_win32::copying;
    const ERROR_FILE_READ_ONLY: i32 = 0x8007_1779_u32 as i32;
    // STG_E_ACCESSDENIED: what handlers say of a file they can't write.
    const STG_E_ACCESSDENIED: i32 = 0x8003_0005_u32 as i32;
    match e.code().0 {
        _ if copying::in_use(e) => {
            "another program has it open. Close it there, then try again.".into()
        }
        ERROR_FILE_READ_ONLY => "it is read-only.".into(),
        _ if copying::missing(e) => "it isn't there any more.".into(),
        STG_E_ACCESSDENIED => "Windows can't write details into this kind of file.".into(),
        _ => copying::words(e),
    }
}

/// An MP3 of 2 s of silence, with a title, artists, an album, a year and a genre. (Tests.)
#[cfg(test)]
pub(crate) fn song() -> Vec<u8> {
    let mut frames = Vec::new();
    for (id, text) in [
        (b"TIT2", "Salt"),
        (b"TPE1", "Ida; Ole"),
        (b"TALB", "Sea songs"),
        (b"TYER", "2001"),
        (b"TCON", "Folk"),
    ] {
        let mut t = vec![1, 0xFF, 0xFE];
        t.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        frames.extend(id);
        frames.extend((t.len() as u32).to_be_bytes());
        frames.extend([0, 0]);
        frames.extend(t);
    }
    let mut b = b"ID3\x03\0\0\0\0\0".to_vec();
    b.push(frames.len() as u8);
    b.extend(frames);
    let mut frame = vec![0u8; 417];
    frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
    b.extend(frame.repeat(80));
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detail(name: &str, text: &str, writable: bool) -> Detail {
        Detail {
            name: name.into(),
            label: name.into(),
            shown: text.into(),
            text: text.into(),
            stars: 0,
            look: Look::Text,
            invitation: String::new(),
            writable,
        }
    }

    #[test]
    fn stars_are_windows_values() {
        for n in 0..=5 {
            assert_eq!(stars_of(rating(n)), n);
        }
        assert_eq!(rating(4), 75);
        assert_eq!(rating(5), 99);
        assert_eq!(rating(9), 99);
        assert_eq!(stars_of(50), 3);
        assert_eq!(stars_of(13), 2);
    }

    #[test]
    fn several_files_show_what_they_all_have() {
        let one = vec![
            detail("Title", "a", true),
            detail("Album", "x", true),
            detail("Length", "1:00", false),
            detail("Tags", "t", true),
        ];
        let two = vec![
            detail("Album", "x", true),
            detail("Title", "b", true),
            detail("Length", "1:00", false),
        ];
        // One file: all of it, in its order.
        let all = merge(vec![one.clone()]);
        assert_eq!(all.len(), 4);
        assert!(all.iter().all(|f| !f.mixed));
        // Two: what both have and can be changed; where they differ, nothing to type over.
        let both = merge(vec![one.clone(), two]);
        let names: Vec<&str> = both.iter().map(|f| f.d.name.as_str()).collect();
        assert_eq!(names, ["Title", "Album"]);
        assert!(both[0].mixed && both[0].d.text.is_empty());
        assert_eq!(both[0].shown(), MIXED);
        assert!(!both[1].mixed && both[1].shown() == "x");
        // Writable only where it is in all of them.
        let mut three = one.clone();
        three[1].writable = false;
        let names: Vec<String> = merge(vec![one, three])
            .into_iter()
            .map(|f| f.d.name)
            .collect();
        assert_eq!(names, ["Title", "Tags"]);
        assert!(merge(Vec::new()).is_empty());
    }

    /// Fields of no file: what is "written" is only shown.
    fn fields(list: Vec<Field>) -> Fields {
        Fields {
            list,
            ..Fields::default()
        }
    }

    #[test]
    fn typing_is_kept_or_not() {
        let mut year = detail("System.Media.Year", "2001", true);
        year.look = Look::Number;
        let mut f = fields(merge(vec![vec![detail("Title", "a", true), year]]));
        // Nothing typed, or the same: nothing written.
        assert!(f.edit(0));
        assert_eq!(f.editing.as_ref().unwrap().edit.copied(), "a");
        assert_eq!(f.finish(true), Ok(()));
        assert_eq!(f.saving, 0);
        // Esc.
        f.edit(0);
        f.editing.as_mut().unwrap().edit.insert("b");
        assert_eq!(f.finish(false), Ok(()));
        assert_eq!((f.saving, f.list[0].shown()), (0, "a"));
        // Not a number: said, and typing goes on.
        f.edit(1);
        f.editing.as_mut().unwrap().edit.insert("19x9");
        assert!(f.finish(true).unwrap_err().contains("whole number"));
        assert!(f.editing.is_some());
        // Kept: shown at once.
        f.editing.as_mut().unwrap().edit.select_all();
        f.editing.as_mut().unwrap().edit.insert("1999");
        assert_eq!(f.finish(true), Ok(()));
        assert_eq!(f.list[1].shown(), "1999");
        // Of a file that isn't there: said, and what is shown read again.
        f.of = vec![PathBuf::from(r"C:\none\a.mp3")];
        f.edit(0);
        f.editing.as_mut().unwrap().edit.insert("b");
        assert_eq!(f.finish(true), Ok(()));
        let t = f.take().unwrap();
        assert_eq!(t, "Couldn't change a.mp3: it isn't there any more.");
        assert!(f.list.is_empty() && f.saving == 0);
        // Read-only ones and stars aren't typed into; Tab goes past them.
        let mut ro = fields(merge(vec![vec![
            detail("A", "a", true),
            detail("B", "b", false),
            detail("C", "c", true),
        ]]));
        assert!(!ro.edit(1));
        assert_eq!(ro.next(0, false), Some(2));
        assert_eq!(ro.next(2, true), Some(0));
        assert_eq!(ro.next(2, false), None);
        ro.list.clear();
        assert!(!ro.edit(0));
    }

    #[test]
    fn the_same_stars_again_take_them_away() {
        let mut r = detail("System.Rating", "", true);
        r.look = Look::Stars;
        let mut f = fields(merge(vec![vec![r]]));
        f.rate(0, 4);
        assert_eq!((f.list[0].d.stars, f.list[0].stars()), (75, 4));
        f.rate(0, 4);
        assert_eq!(f.list[0].stars(), 0);
        f.rate(0, 1);
        assert_eq!(f.list[0].d.stars, 1);
    }

    #[test]
    fn what_could_not_be_written_is_said() {
        let e = |code: i32| crow_win32::fileinfo::error(std::io::Error::from_raw_os_error(code));
        let p = |n: &str| PathBuf::from(format!(r"C:\x\{n}"));
        let one = failure(1, &[(p("a.mp3"), e(32))]).unwrap();
        assert_eq!(
            one,
            "Couldn't change a.mp3: another program has it open. Close it there, then try again."
        );
        let some = failure(3, &[(p("b.jpg"), e(6009))]).unwrap();
        assert_eq!(
            some,
            "Couldn't change 1 of 3 files. b.jpg: it is read-only."
        );
        assert_eq!(failure(2, &[]), None);
    }
}
