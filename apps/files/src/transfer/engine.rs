//! Copying, moving and deleting. Everything is looked at before anything is done: how much
//! there is, and which names are taken at the other end, which is asked about first.
//!
//! What never happens: a file there is never written over unless the user said so for that
//! file; a file of some size is copied under a name of its own and only gets its real one when
//! it is whole (its size is checked; a small one is written in one go); what is moved to another drive is only deleted once its copy is
//! whole and on the disk; a link to a folder is never followed when something is deleted.
//!
//! Nothing here shows anything: a [`Judge`] hears how it goes and answers questions.

use std::ffi::OsString;
use std::os::windows::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::archive::{self, Fail, Index};
use crate::listing;
use crate::phone;

use super::many::{self, End, Job};

use crow_win32::copying::{self, Helper, Step};
use crow_win32::fileinfo::{self, long, plain};
use crow_win32::{Error, files};

/// What is to be done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Copy,
    Move,
    Recycle,
    Delete,
    /// Items in the Recycle Bin, for good.
    Purge,
    /// All of the Recycle Bin.
    Empty,
    /// Out of an archive: the archive itself, or things in it, into a folder (which is made
    /// when it isn't there).
    Unpack,
    /// Into a new ZIP file.
    Pack,
    /// Into a ZIP file that is there, or a folder in it.
    Add,
    /// Deletes things in a ZIP file.
    TakeOut,
    /// Gives something in a ZIP file another path in it.
    RenameIn,
    /// Items in the Recycle Bin, back to where they were.
    Restore,
}

#[derive(Clone, Debug)]
pub struct Task {
    pub what: What,
    pub items: Vec<PathBuf>,
    pub dest: Option<PathBuf>,
}

/// A file or folder, for a question about it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Item {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    /// File time.
    pub changed: u64,
}

impl Item {
    fn of(p: &Path) -> Self {
        use std::os::windows::fs::MetadataExt;
        let m = std::fs::symlink_metadata(long(p)).ok();
        Self {
            path: plain(p),
            is_dir: m.as_ref().is_some_and(is_folder),
            size: m.as_ref().map_or(0, |m| m.len()),
            changed: m.as_ref().map_or(0, |m| m.last_write_time()),
        }
    }
}

/// Two files for one name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clash {
    pub new: Item,
    pub there: Item,
}

impl Clash {
    /// A folder can't take the place of a file, or the other way around.
    pub fn can_replace(&self) -> bool {
        !self.new.is_dir && !self.there.is_dir
    }
}

/// What becomes of the new file of a [`Clash`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Replace,
    Skip,
    /// It gets another name.
    Both,
}

/// Why files would be deleted for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The user wants to.
    Asked,
    /// They don't fit into the Recycle Bin, or their drive has none.
    NoBin,
    /// All of the Recycle Bin.
    All,
}

/// Something that didn't work.
#[derive(Clone, Debug)]
pub struct Trouble {
    /// "copy", "delete": what the user wanted.
    pub verb: &'static str,
    pub path: PathBuf,
    /// Why not, in Windows' words.
    pub reason: String,
    /// A program has it open.
    pub in_use: bool,
    /// Administrator rights might help.
    pub admin: bool,
}

#[derive(Clone, Debug)]
pub enum Question {
    /// Names that are taken.
    Clashes(Vec<Clash>),
    Trouble(Trouble),
    /// Deleting for good.
    Nuke(Why, Vec<PathBuf>),
    /// How many bytes are missing, and where.
    Space(u64, PathBuf),
    /// An archive's password; whether the last one was wrong.
    Password(PathBuf, bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// One for each clash.
    Choices(Vec<Choice>),
    /// Go on, or try again.
    Yes,
    Skip,
    /// This one, and everything else that fails.
    SkipAll,
    Admin,
    Password(String),
    /// Nothing more is to be done.
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Phase {
    /// Looking at what there is.
    #[default]
    Counting,
    Working,
    /// Windows does it, and doesn't say how far it is.
    Waiting,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub phase: Phase,
    /// Files and folders, and their bytes.
    pub items: u64,
    pub bytes: u64,
    pub items_done: u64,
    pub bytes_done: u64,
    /// The file being worked on.
    pub now: PathBuf,
}

pub trait Judge {
    fn ask(&mut self, q: Question) -> Answer;
    /// How it goes; waits while the user has it paused. False: stop.
    fn heard(&mut self, p: &Progress) -> bool;
}

#[derive(Debug, Default)]
pub struct Outcome {
    /// What is there now that wasn't (the things asked for, not what is in them).
    pub created: Vec<PathBuf>,
    /// The user stopped it.
    pub stopped: bool,
    /// How many things were left as they were, because the user said so or they failed.
    pub skipped: u64,
    /// Links to folders that were left alone.
    pub links: u64,
    /// What went to the Recycle Bin.
    pub thrown: Thrown,
}

/// What went to the Recycle Bin, so that just that can be brought back: there may be others
/// of their names.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Thrown {
    /// Where they were, and what they are called there, as far as Windows said so.
    pub items: Vec<(PathBuf, Option<String>)>,
    /// From when to when they went (file times).
    pub when: (u64, u64),
    /// How many could not, and were deleted for good.
    pub for_good: u64,
}

impl Thrown {
    /// Those of `todo` that are there no more have gone; `gone` is what Windows said of some.
    fn note(&mut self, todo: Vec<PathBuf>, gone: &[(PathBuf, String)], is: &dyn Fn(&Path) -> bool) {
        for p in todo {
            if is(&p) {
                continue;
            }
            let s = p.to_string_lossy();
            let mut all = gone.iter();
            let of = all.find(|(q, _)| q.to_string_lossy().eq_ignore_ascii_case(&s));
            let name = of.map(|(_, name)| name.clone());
            self.items.push((p, name));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Folder,
    File,
    /// Something that goes as a whole, by getting another name on the same drive.
    Whole,
}

/// One thing to be copied or moved.
struct Node {
    /// The folder it is in, among the nodes.
    parent: Option<usize>,
    from: PathBuf,
    name: OsString,
    kind: Kind,
    size: u64,
    choice: Option<Choice>,
    /// What to call it beside another of its name.
    copy_of_itself: bool,
    /// The folder it goes to isn't there yet, so its name can't be taken.
    fresh: bool,
    /// Where it went.
    to: Option<PathBuf>,
}

/// Something in the Recycle Bin that goes back.
struct Back {
    to: PathBuf,
    is_dir: bool,
    /// Where its name is taken.
    choice: Option<Choice>,
}

/// Where something is to go, as far as that is known while looking.
#[derive(Clone, Copy)]
struct Place<'a> {
    target: &'a Path,
    /// It is there already: it gets a name beside itself.
    beside: bool,
    /// The folder isn't there yet.
    fresh: bool,
}

/// What became of one step.
enum Did {
    Yes,
    Skipped,
    /// The name is taken.
    Taken,
    Stop,
}

/// How copied files are called while they are not whole.
pub const PART: &str = ".crowpart";

/// How often the judge hears of it.
const EVERY: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 80 });

pub struct Engine<'a> {
    judge: &'a mut dyn Judge,
    what: What,
    dest: PathBuf,
    nodes: Vec<Node>,
    p: Progress,
    out: Outcome,
    skip_all: bool,
    /// Does what needs administrator rights, once the user agreed.
    helper: Option<Helper>,
    told: Option<Instant>,
    /// Move by copying, also on the same drive (tests).
    by_copy: bool,
}

/// Does it.
pub fn run(task: &Task, judge: &mut dyn Judge) -> Outcome {
    start(task, judge, false)
}

fn start(task: &Task, judge: &mut dyn Judge, by_copy: bool) -> Outcome {
    let mut e = Engine {
        judge,
        what: task.what,
        // In the form that takes every name there is.
        dest: task.dest.as_deref().map(long).unwrap_or_default(),
        nodes: Vec::new(),
        p: Progress::default(),
        out: Outcome::default(),
        skip_all: false,
        helper: None,
        told: None,
        by_copy,
    };
    let went = match task.what {
        What::Copy | What::Move => e.transfer(&task.items),
        What::Recycle => e.recycle(&task.items),
        What::Delete => e.delete(&task.items, Why::Asked),
        What::Purge => e.purge(&task.items),
        What::Empty => e.empty(),
        What::Unpack => e.unpack(&task.items, task.dest.as_deref().unwrap_or(Path::new(""))),
        What::Pack => e.pack(&task.items, task.dest.as_deref().unwrap_or(Path::new(""))),
        What::Add => e.add(&task.items, task.dest.as_deref().unwrap_or(Path::new(""))),
        What::TakeOut => e.take_out(&task.items),
        What::Restore => e.restore(&task.items),
        What::RenameIn => e.rename_in(&task.items, task.dest.as_deref().unwrap_or(Path::new(""))),
    };
    e.out.stopped = went.is_none();
    e.out
}

/// Passes on how far an archive is: bytes, and one thing more when there are none.
fn hear<'a>(
    p: &'a mut Progress,
    judge: &'a mut dyn Judge,
    told: &'a mut Option<Instant>,
) -> impl FnMut(u64, &Path) -> bool + 'a {
    move |n, now| {
        p.bytes_done += n;
        p.items_done += u64::from(n == 0);
        if told.is_some_and(|t| t.elapsed() < EVERY) {
            return true;
        }
        p.now = now.to_path_buf();
        *told = Some(Instant::now());
        judge.heard(p)
    }
}

fn name_of(p: &Path) -> OsString {
    match p.file_name() {
        Some(n) => n.to_os_string(),
        // A drive: "C:\" becomes "C".
        // A share: "\\PC\Music" becomes "Music".
        None => {
            let p = p.to_string_lossy();
            let p = p.trim_matches([':', '\\', '?', '.']);
            OsString::from(p.rsplit('\\').next().unwrap_or(p))
        }
    }
}

fn there(p: &Path) -> Option<std::fs::Metadata> {
    std::fs::symlink_metadata(long(p)).ok()
}

/// Whether it is a folder, or a link to one.
fn is_folder(m: &std::fs::Metadata) -> bool {
    m.is_dir() || m.file_type().is_symlink_dir()
}

/// A name for a file or folder in `dir` that isn't taken: "name (2).ext", or "name -
/// Copy.ext" beside the one it is a copy of.
fn free_name(dir: &Path, name: &OsString, is_dir: bool, copy_of_itself: bool) -> PathBuf {
    let name = name.to_string_lossy();
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && !is_dir => name.split_at(i),
        _ => (&*name, ""),
    };
    (1u64..)
        .map(|n| {
            dir.join(match (copy_of_itself, n) {
                (true, 1) => format!("{stem} - Copy{ext}"),
                (true, n) => format!("{stem} - Copy ({n}){ext}"),
                (false, n) => format!("{stem} ({}){ext}", n + 1),
            })
        })
        .find(|p| there(p).is_none())
        .unwrap_or_else(|| dir.join(&*name))
}

/// Things of one name, from several folders, get names of their own for one archive.
fn distinct(names: &mut [(PathBuf, String)], taken: &dyn Fn(&str) -> bool) {
    let mut had = std::collections::HashSet::new();
    for (_, name) in names {
        let first = name.clone();
        let mut n = 1;
        while !had.insert(name.to_lowercase()) || n > 1 && taken(name) {
            n += 1;
            *name = archive::numbered(&first, n);
        }
    }
}

/// A name in a folder of an archive.
fn join(folder: &str, name: &str) -> String {
    match folder {
        "" => name.to_string(),
        f => format!("{f}\\{name}"),
    }
}

/// The attributes a copy of a folder gets.
fn kept_attributes(from: &Path, a: u32) -> u32 {
    // A drive says of itself that it is hidden: a folder made of one is not.
    match from.file_name() {
        Some(_) => a & (fileinfo::HIDDEN | fileinfo::SYSTEM | fileinfo::READ_ONLY),
        None => 0,
    }
}

/// Has something put where something is already: that keeps its name, the new one gets
/// another. `None`: the one there can't be moved out of the way.
fn put_beside<T>(to: &Path, is_dir: bool, put: impl FnOnce() -> T) -> Option<T> {
    let dir = to.parent().unwrap_or(to);
    // (Under a name one would find it by, should this end in the middle.)
    let name = name_of(to);
    let free = || free_name(dir, &name, is_dir, false);
    let aside = free();
    copying::rename(to, &aside, false).ok()?;
    let did = put();
    let new = free();
    let moved = copying::rename(to, &new, false).is_ok();
    // Back, whatever happened.
    if copying::rename(&aside, to, false).is_ok() && moved {
        let _ = copying::rename(&new, &aside, false);
    }
    Some(did)
}

/// Gives a folder the dates of the one it was moved from.
fn keep_dates(m: &std::fs::Metadata, to: &Path) {
    use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000; // to open a folder
    let mut t = std::fs::FileTimes::new();
    if let Ok(x) = m.modified() {
        t = t.set_modified(x);
    }
    if let Ok(x) = m.created() {
        t = t.set_created(x);
    }
    let open = std::fs::OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(long(to));
    if let Ok(f) = open {
        let _ = f.set_times(t);
    }
}

impl Engine<'_> {
    /// Tells the judge how it goes, now and then. `None`: stop.
    fn tell(&mut self, now: bool) -> Option<()> {
        if !now && self.told.is_some_and(|t| t.elapsed() < EVERY) {
            return Some(());
        }
        self.told = Some(Instant::now());
        self.judge.heard(&self.p).then_some(())
    }

    fn verb(&self) -> &'static str {
        match self.what {
            What::Copy => "copy",
            What::Move => "move",
            What::Unpack => "extract",
            What::Pack | What::Add => "compress",
            What::TakeOut | What::RenameIn => "change",
            What::Restore => "restore",
            _ => "delete",
        }
    }

    /// Asks what to do about something that didn't work: whether to try again (`Some(true)`)
    /// or leave it (`Some(false)`). `None`: stop.
    fn trouble(&mut self, path: &Path, e: &Error) -> Option<bool> {
        let t = Trouble {
            verb: self.verb(),
            path: plain(path),
            reason: copying::words(e),
            in_use: copying::in_use(e),
            admin: copying::denied(e)
                && !crow_win32::elevation::elevated()
                && self.helper.is_none(),
        };
        self.trouble_is(t)
    }

    /// Windows says a name is taken, and it isn't.
    fn riddle(&mut self, path: &Path) -> Option<bool> {
        let e = std::io::Error::other("Windows says that there is a file of that name already.");
        self.trouble(path, &fileinfo::error(e))
    }

    fn trouble_is(&mut self, t: Trouble) -> Option<bool> {
        if self.skip_all {
            self.out.skipped += 1;
            return Some(false);
        }
        loop {
            match self.judge.ask(Question::Trouble(t.clone())) {
                Answer::Stop => return None,
                Answer::Admin => match Helper::start() {
                    Ok(h) => {
                        self.helper = Some(h);
                        return Some(true);
                    }
                    // The user said no to Windows: the same question again.
                    Err(e) => eprintln!("no administrator rights: {e}"),
                },
                Answer::SkipAll => {
                    self.skip_all = true;
                    self.out.skipped += 1;
                    return Some(false);
                }
                Answer::Skip => {
                    self.out.skipped += 1;
                    return Some(false);
                }
                _ => return Some(true),
            }
        }
    }

    /// Does one step, and asks when it fails. `path` is what the question is about.
    fn step(&mut self, step: &Step, path: &Path) -> Did {
        let before = self.p.bytes_done;
        loop {
            self.p.bytes_done = before;
            let r = {
                let (judge, p, told) = (&mut *self.judge, &mut self.p, &mut self.told);
                step.run(&mut |n| {
                    p.bytes_done = before + n;
                    if told.is_some_and(|t| t.elapsed() < EVERY) {
                        return true;
                    }
                    *told = Some(Instant::now());
                    judge.heard(p)
                })
            };
            let r = match (r, &mut self.helper) {
                (Err(e), Some(h)) if copying::denied(&e) => h.run(step).map(|()| true),
                (r, _) => r,
            };
            match r {
                Ok(true) => return Did::Yes,
                Ok(false) => return Did::Stop,
                Err(e) if copying::exists(&e) => return Did::Taken,
                Err(e) => match self.trouble(path, &e) {
                    None => return Did::Stop,
                    Some(false) => {
                        self.p.bytes_done = before;
                        return Did::Skipped;
                    }
                    Some(true) => {}
                },
            }
        }
    }

    // --- Copying and moving -----------------------------------------------------------------

    fn transfer(&mut self, items: &[PathBuf]) -> Option<()> {
        let dest = self.dest.clone();
        self.tell(true)?;
        for from in items {
            if !self.fits(from, &dest)? {
                continue;
            }
            let beside = copying::same_file(from.parent().unwrap_or(from), &dest);
            if beside && self.what == What::Move {
                continue; // it is there already
            }
            let whole = self.what == What::Move
                && !self.by_copy
                && copying::volume_of(from).is_some_and(|v| Some(v) == copying::volume_of(&dest));
            let place = Place {
                target: &dest,
                beside,
                fresh: false,
            };
            self.look(long(from), name_of(from), None, whole, place, None)?;
        }
        self.clashes()?;
        self.room()?;
        self.p.phase = Phase::Working;
        self.tell(true)?;
        let r = self.put_all(items);
        self.finish();
        r
    }

    /// Copies or moves everything: what nobody has to be asked about first, then the rest.
    fn put_all(&mut self, items: &[PathBuf]) -> Option<()> {
        let mut done = vec![false; self.nodes.len()];
        self.put_many(items, &mut done)?;
        let mut i = 0;
        while i < self.nodes.len() {
            // There may be more of them than there were.
            if !done.get(i).is_some_and(|d| *d) {
                self.put(i)?;
            }
            i += 1;
        }
        Some(())
    }

    /// Makes the folders, and copies the files whose names are free, several at a time.
    fn put_many(&mut self, items: &[PathBuf], done: &mut [bool]) -> Option<()> {
        let easy = |n: &Node| n.kind == Kind::File && n.choice.is_none();
        if self.nodes.iter().filter(|n| easy(n)).count() < 2 {
            return Some(());
        }
        for (i, done) in done.iter_mut().enumerate() {
            if self.nodes[i].kind == Kind::Folder {
                self.put(i)?;
                *done = true;
            }
        }
        let (mut at, mut jobs) = (Vec::new(), Vec::new());
        for (i, n) in self.nodes.iter().enumerate().filter(|(_, n)| easy(n)) {
            let base = match n.parent {
                None => Some(&self.dest),
                Some(p) => self.nodes[p].to.as_ref(),
            };
            let Some(base) = base else { continue };
            at.push(i);
            jobs.push(Job {
                from: n.from.clone(),
                to: base.join(&n.name),
                part: (n.size > many::SMALL).then(|| self.part_name(base, i)),
                size: n.size,
            });
        }
        let mut places: Vec<String> = std::iter::once(&self.dest)
            .chain(items)
            .filter_map(|p| copying::volume_of(p))
            .collect();
        places.sort();
        places.dedup();
        let quick = places.iter().all(|v| crow_win32::disks::no_seeks(v));
        let (bytes, files) = (self.p.bytes_done, self.p.items_done);
        let (judge, p) = (&mut *self.judge, &mut self.p);
        let every = EVERY.max(Duration::from_millis(1));
        let moving = self.what == What::Move;
        let (ends, on) = many::run(&jobs, moving, quick, every, &mut |b, f, now| {
            p.bytes_done = bytes + b;
            p.items_done = files + f;
            p.now = plain(now);
            judge.heard(p)
        });
        for ((&i, job), end) in at.iter().zip(&jobs).zip(&ends) {
            if *end == End::Not {
                continue;
            }
            done[i] = true;
            if self.nodes[i].parent.is_none() {
                self.out.created.push(plain(&job.to));
            }
            self.nodes[i].to = Some(job.to.clone());
        }
        if !on {
            return None;
        }
        for (job, end) in jobs.iter().zip(&ends) {
            // The copy is whole: that the other one can't go loses nothing.
            if *end == End::Kept
                && let Did::Stop = self.step(&Step::DeleteFile(job.from.clone()), &job.from)
            {
                return None;
            }
        }
        Some(())
    }

    /// Whether an item can go into `dest` at all; `Some(false)` leaves it out.
    fn fits(&mut self, from: &Path, dest: &Path) -> Option<bool> {
        let inside = dest.ancestors().any(|a| copying::same_file(a, from));
        if !inside || !from.is_dir() {
            return Some(true);
        }
        let t = Trouble {
            verb: self.verb(),
            path: from.to_path_buf(),
            reason: "The folder it is to go to is inside it.".into(),
            in_use: false,
            admin: false,
        };
        loop {
            // Trying again changes nothing.
            if !self.trouble_is(t.clone())? {
                return Some(false);
            }
        }
    }

    /// Adds a file or folder, and what is in it, to what is to be done. `target` is the folder
    /// it goes to, as far as that is known now.
    fn look(
        &mut self,
        from: PathBuf,
        name: OsString,
        parent: Option<usize>,
        whole: bool,
        place: Place<'_>,
        known: Option<std::fs::Metadata>,
    ) -> Option<()> {
        let Place {
            target,
            beside,
            fresh,
        } = place;
        let m = loop {
            if let Some(m) = known {
                break m;
            }
            match std::fs::symlink_metadata(&from) {
                Ok(m) => break m,
                Err(e) => {
                    if !self.trouble(&from, &fileinfo::error(e))? {
                        return Some(());
                    }
                }
            }
        };
        // Not followed, whatever is to be done.
        if m.file_type().is_symlink_dir() && !whole {
            self.out.links += 1;
            return Some(());
        }
        let to = target.join(&name);
        let taken = if fresh { None } else { there(&to) };
        let inside = fresh || taken.is_none();
        let is_dir = m.is_dir();
        // Its own name in another case is not taken.
        let taken = taken.filter(|_| beside || !copying::same_file(&from, &to));
        let (kind, choice) = match &taken {
            _ if beside => (Kind::File, Some(Choice::Both)),
            // Folders of the same name become one.
            Some(t) if t.is_dir() && is_dir => (Kind::Folder, None),
            _ => (Kind::File, None),
        };
        let kind = match kind {
            Kind::Folder => Kind::Folder,
            _ if whole => Kind::Whole,
            _ if is_dir => Kind::Folder,
            _ => Kind::File,
        };
        let size = if is_dir || kind == Kind::Whole {
            0
        } else {
            m.len()
        };
        let at = self.nodes.len();
        self.nodes.push(Node {
            parent,
            from: from.clone(),
            name,
            kind,
            size,
            choice,
            copy_of_itself: beside,
            fresh,
            to: None,
        });
        self.p.items += 1;
        self.p.bytes += size;
        self.p.now = plain(&from);
        self.tell(false)?;
        if kind != Kind::Folder {
            return Some(());
        }
        let list = loop {
            let read = std::fs::read_dir(&from).and_then(|d| d.collect::<Result<Vec<_>, _>>());
            match read {
                Ok(list) => break list,
                Err(e) => {
                    if !self.trouble(&from, &fileinfo::error(e))? {
                        return Some(());
                    }
                }
            }
        };
        let place = Place {
            target: &to,
            beside: false,
            fresh: inside,
        };
        for e in list {
            // What the folder says of it, so that it needn't be asked.
            let m = e.metadata().ok();
            self.look(e.path(), e.file_name(), Some(at), whole, place, m)?;
        }
        Some(())
    }

    /// The names that are taken at the other end: asks about them before anything is done.
    fn clashes(&mut self) -> Option<()> {
        let mut at: Vec<usize> = Vec::new();
        let mut list = Vec::new();
        let mut places: Vec<PathBuf> = Vec::with_capacity(self.nodes.len());
        for (i, n) in self.nodes.iter().enumerate() {
            let base = n.parent.map_or(&self.dest, |p| &places[p]);
            let to = base.join(&n.name);
            if n.choice.is_none()
                && !n.fresh
                && let Some(t) = there(&to)
                && !(n.kind == Kind::Folder && t.is_dir())
                && !copying::same_file(&n.from, &to)
            {
                at.push(i);
                list.push(Clash {
                    new: Item::of(&n.from),
                    there: Item::of(&to),
                });
            }
            places.push(to);
        }
        if list.is_empty() {
            return Some(());
        }
        let choices = self.ask_clashes(list)?;
        for (i, c) in at.into_iter().zip(choices) {
            self.nodes[i].choice = Some(c);
        }
        Some(())
    }

    fn ask_clashes(&mut self, list: Vec<Clash>) -> Option<Vec<Choice>> {
        let n = list.len();
        match self.judge.ask(Question::Clashes(list)) {
            Answer::Choices(c) if c.len() == n => Some(c),
            Answer::Skip | Answer::SkipAll => Some(vec![Choice::Skip; n]),
            _ => None,
        }
    }

    /// Whether there is enough room for it.
    fn room(&mut self) -> Option<()> {
        // What it takes the place of makes none: it stays until the new one is whole.
        let need = self.p.bytes;
        while need > 0
            && let Some((free, _)) = files::free_space(&plain(&self.dest).to_string_lossy())
            && free < need
        {
            let q = Question::Space(need - free, plain(&self.dest));
            match self.judge.ask(q) {
                Answer::Skip => break, // go on anyway
                Answer::Yes => {}
                _ => return None,
            }
        }
        Some(())
    }

    /// Copies or moves one thing to where it goes.
    fn put(&mut self, i: usize) -> Option<()> {
        let n = &self.nodes[i];
        let base = match n.parent {
            None => self.dest.clone(),
            Some(p) => match &self.nodes[p].to {
                Some(to) => to.clone(),
                None => return Some(()), // its folder was left out
            },
        };
        let (top, kind) = (n.parent.is_none(), n.kind);
        self.p.now = plain(&n.from);
        self.tell(false)?;
        let done = match kind {
            Kind::Folder => self.put_folder(i, &base)?,
            _ => self.put_file(i, &base)?,
        };
        self.p.items_done += 1;
        match done {
            Some((to, new)) => {
                if top && new {
                    self.out.created.push(plain(&to));
                }
                self.nodes[i].to = Some(to);
            }
            // What was not done is done with.
            None => self.p.bytes_done += self.nodes[i].size,
        }
        Some(())
    }

    /// Makes a folder: where it is, and whether it is new. `Some(None)` when it is left out.
    fn put_folder(&mut self, i: usize, base: &Path) -> Option<Option<(PathBuf, bool)>> {
        loop {
            let n = &self.nodes[i];
            let to = match n.choice {
                Some(Choice::Skip) => return Some(None),
                Some(Choice::Both) => free_name(base, &n.name, true, n.copy_of_itself),
                _ => base.join(&n.name),
            };
            let from = n.from.clone();
            match there(&to) {
                Some(t) if t.is_dir() => return Some(Some((to, false))),
                Some(_) => self.clash_now(i, &to)?,
                None => match self.step(&Step::MakeFolder(to.clone()), &from) {
                    Did::Yes => return Some(Some((to, true))),
                    Did::Taken if there(&to).is_none() && !self.riddle(&from)? => {
                        return Some(None);
                    }
                    Did::Taken => {}
                    Did::Skipped => return Some(None),
                    Did::Stop => return None,
                },
            }
        }
    }

    /// A name was taken while we were at it.
    fn clash_now(&mut self, i: usize, to: &Path) -> Option<()> {
        let clash = Clash {
            new: Item::of(&self.nodes[i].from),
            there: Item::of(to),
        };
        let c = self.ask_clashes(vec![clash])?;
        self.nodes[i].choice = c.first().copied();
        if self.nodes[i].choice == Some(Choice::Skip) {
            self.out.skipped += 1;
        }
        Some(())
    }

    fn put_file(&mut self, i: usize, base: &Path) -> Option<Option<(PathBuf, bool)>> {
        loop {
            let n = &self.nodes[i];
            let from = n.from.clone();
            let whole = n.kind == Kind::Whole;
            let is_dir = whole && there(&from).is_some_and(|m| is_folder(&m));
            let to = match n.choice {
                Some(Choice::Skip) => return Some(None),
                Some(Choice::Both) => free_name(base, &n.name, is_dir, n.copy_of_itself),
                _ => base.join(&n.name),
            };
            let replace = n.choice == Some(Choice::Replace);
            let was = there(&to);
            if let Some(t) = &was
                && copying::same_file(&from, &to)
            {
                // The same file by another way: copying or moving it onto itself would
                // only be a chance to lose it.
                return Some(t.is_file().then_some((to, false)));
            }
            if was.is_some() && !replace {
                self.clash_now(i, &to)?;
                continue;
            }
            if replace && was.as_ref().is_some_and(|m| is_dir || is_folder(m)) {
                // A file never takes the place of a folder, nor a folder a file's.
                self.clash_now(i, &to)?;
                continue;
            }
            let did = if whole {
                match copying::rename(&from, &to, replace) {
                    Ok(()) => Did::Yes,
                    Err(e) if copying::other_drive(&e) => {
                        return self.expand(i, base);
                    }
                    Err(e) if copying::exists(&e) => Did::Taken,
                    Err(_) => {
                        self.unlock(&to, replace);
                        let step = Step::Rename {
                            from: from.clone(),
                            to: to.clone(),
                            replace,
                        };
                        self.step(&step, &from)
                    }
                }
            } else {
                self.copy_file(i, &from, &to, replace)
            };
            match did {
                Did::Yes => return Some(Some((to, was.is_none()))),
                Did::Taken if there(&to).is_none() => {
                    if !self.riddle(&from)? {
                        return Some(None);
                    }
                }
                Did::Taken => {
                    // Taken just now; another free name is tried without asking.
                    if self.nodes[i].choice != Some(Choice::Both) {
                        self.clash_now(i, &to)?;
                    }
                }
                Did::Skipped => return Some(None),
                Did::Stop => return None,
            }
        }
    }

    /// A file that is only to be read can't be written over; it may be now.
    fn unlock(&self, to: &Path, replace: bool) {
        if replace {
            let _ = fileinfo::set_attributes(to, 0, fileinfo::READ_ONLY);
        }
    }

    /// Something that couldn't go as a whole after all: it is copied piece by piece.
    fn expand(&mut self, i: usize, base: &Path) -> Option<Option<(PathBuf, bool)>> {
        let (from, name) = (self.nodes[i].from.clone(), self.nodes[i].name.clone());
        let (choice, parent) = (self.nodes[i].choice, self.nodes[i].parent);
        let m = there(&from);
        if !m.as_ref().is_some_and(|m| m.is_dir()) {
            let n = &mut self.nodes[i];
            n.kind = Kind::File;
            n.size = m.map_or(0, |m| m.len());
            self.p.bytes += n.size;
            return self.put_file(i, base);
        }
        let at = self.nodes.len();
        let place = Place {
            target: base,
            beside: false,
            fresh: false,
        };
        self.look(from, name, parent, false, place, None)?;
        if let Some(n) = self.nodes.get_mut(at) {
            n.choice = choice;
        }
        // Its turn comes at the end; this node is done.
        Some(None)
    }

    /// Copies a file under another name, and gives it its own when it is whole.
    fn copy_file(&mut self, i: usize, from: &Path, to: &Path, replace: bool) -> Did {
        let size = self.nodes[i].size;
        let before = self.p.bytes_done;
        let part = self.part_name(to.parent().unwrap_or(to), i);
        let copy = Step::Copy {
            from: from.to_path_buf(),
            to: part.clone(),
        };
        let throw_away = |e: &mut Self| {
            let step = Step::DeleteFile(part.clone());
            if step.run(&mut |_| true).is_err()
                && let Some(h) = &mut e.helper
            {
                let _ = h.run(&step);
            }
        };
        loop {
            match self.step(&copy, from) {
                Did::Yes => {}
                Did::Taken => {
                    // Left from another time: it is ours to delete.
                    let left = there(&part).is_some();
                    throw_away(self);
                    if left && there(&part).is_none() {
                        continue;
                    }
                    match self.riddle(from) {
                        None => return Did::Stop,
                        Some(false) => return Did::Skipped,
                        Some(true) => continue,
                    }
                }
                other => {
                    throw_away(self);
                    return other;
                }
            }
            let (a, b) = (there(from), there(&part));
            let same = match (&a, &b) {
                (Some(a), Some(b)) => a.len() == b.len(),
                _ => false,
            };
            if same {
                break;
            }
            throw_away(self);
            self.p.bytes_done = before;
            let e = fileinfo::error(std::io::Error::other(
                "The copy is not as big as the file it was made from.",
            ));
            match self.trouble(from, &e) {
                None => return Did::Stop,
                Some(false) => return Did::Skipped,
                Some(true) => {}
            }
        }
        if self.what == What::Move {
            // On the disk, before the other one is deleted.
            if let Err(e) = copying::settle(&part) {
                // The drive may have gone, or be failing: nothing is deleted.
                throw_away(self);
                self.p.bytes_done = before;
                return match self.trouble(from, &fileinfo::error(e)) {
                    None => Did::Stop,
                    Some(_) => Did::Skipped,
                };
            }
        }
        self.unlock(to, replace);
        let give = Step::Rename {
            from: part.clone(),
            to: to.to_path_buf(),
            replace,
        };
        match self.step(&give, to) {
            Did::Yes => {}
            other => {
                throw_away(self);
                self.p.bytes_done = before;
                return other;
            }
        }
        self.p.bytes_done = before + size;
        if self.what == What::Move {
            // The copy is whole and has its name: the other one may go. If it can't, it
            // stays, which loses nothing.
            match self.step(&Step::DeleteFile(from.to_path_buf()), from) {
                Did::Stop => return Did::Stop,
                Did::Yes | Did::Taken | Did::Skipped => {}
            }
            self.p.bytes_done = before + size;
        }
        Did::Yes
    }

    fn part_name(&self, dir: &Path, i: usize) -> PathBuf {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        dir.join(format!("~{:x}-{i:x}-{t:x}{PART}", std::process::id()))
    }

    /// The folders: copies look like the ones they were made from, and moved ones go.
    fn finish(&mut self) {
        for n in self.nodes.iter().rev() {
            let (Kind::Folder, Some(to)) = (n.kind, &n.to) else {
                continue;
            };
            if let Ok(m) = std::fs::symlink_metadata(&n.from)
                && !copying::same_file(&n.from, to)
            {
                use std::os::windows::fs::MetadataExt;
                let a = kept_attributes(&n.from, m.file_attributes());
                if a != 0 {
                    let _ = fileinfo::set_attributes(to, a, 0);
                }
                let empty = || std::fs::read_dir(&n.from).is_ok_and(|mut d| d.next().is_none());
                if self.what == What::Move {
                    keep_dates(&m, to);
                }
                if self.what == What::Move && empty() {
                    let step = Step::DeleteFolder(n.from.clone());
                    if step.run(&mut |_| true).is_err()
                        && let Some(h) = &mut self.helper
                    {
                        let _ = h.run(&step);
                    }
                }
            }
        }
    }

    // --- Deleting ---------------------------------------------------------------------------

    fn recycle(&mut self, items: &[PathBuf]) -> Option<()> {
        let begin = listing::now();
        let r = self.recycle_all(items);
        self.out.thrown.when = (begin, listing::now());
        r
    }

    fn recycle_all(&mut self, items: &[PathBuf]) -> Option<()> {
        self.p.phase = Phase::Waiting;
        self.p.items = items.len() as u64;
        self.p.now = items.first().cloned().unwrap_or_default();
        self.tell(true)?;
        // Sticks and network drives have no Recycle Bin.
        let has_bin = |p: &PathBuf| {
            copying::volume_of(p).is_some_and(|v| {
                let root: String = v.chars().take(3).collect();
                fileinfo::has_recycle_bin(&root)
            })
        };
        let (mut todo, mut nuke): (Vec<PathBuf>, Vec<PathBuf>) =
            items.iter().cloned().partition(has_bin);
        let mut admin = false;
        while !todo.is_empty() {
            let r = match copying::recycle(&todo, admin) {
                Ok(r) => r,
                Err(e) => {
                    let first = todo[0].clone();
                    if !self.trouble(&first, &e)? {
                        break;
                    }
                    continue;
                }
            };
            let mut went = std::mem::take(&mut todo);
            went.retain(|p| !r.kept.contains(p));
            nuke.extend(r.kept);
            let is = |p: &Path| there(p).is_some();
            self.out.thrown.note(went, &r.gone, &is);
            for (p, e) in r.failed {
                let t = Trouble {
                    verb: self.verb(),
                    path: p.clone(),
                    reason: copying::words(&e),
                    in_use: copying::in_use(&e),
                    admin: copying::denied(&e) && !crow_win32::elevation::elevated(),
                };
                if self.skip_all {
                    self.out.skipped += 1;
                    continue;
                }
                match self.judge.ask(Question::Trouble(t)) {
                    Answer::Stop => return None,
                    Answer::Admin => {
                        admin = true;
                        todo.push(p);
                    }
                    Answer::Skip => self.out.skipped += 1,
                    Answer::SkipAll => {
                        self.skip_all = true;
                        self.out.skipped += 1;
                    }
                    _ => todo.push(p),
                }
            }
        }
        if nuke.is_empty() {
            return Some(());
        }
        let r = self.delete(&nuke, Why::NoBin);
        let gone = nuke.iter().filter(|p| there(p).is_none());
        self.out.thrown.for_good = gone.count() as u64;
        r
    }

    /// Deletes files and folders for good, after asking.
    fn delete(&mut self, items: &[PathBuf], why: Why) -> Option<()> {
        let q = Question::Nuke(why, items.to_vec());
        if self.judge.ask(q) != Answer::Yes {
            return None;
        }
        self.p = Progress {
            items: items.len() as u64,
            ..Default::default()
        };
        self.tell(true)?;
        let mut all = Vec::new();
        for p in items {
            self.look_to_delete(long(p), &mut all)?;
        }
        self.p.phase = Phase::Working;
        self.p.items = all.len() as u64;
        self.tell(true)?;
        // What is in a folder comes after it in the list.
        for (p, is_dir, size) in all.into_iter().rev() {
            self.p.now = plain(&p);
            self.tell(false)?;
            let step = if is_dir {
                Step::DeleteFolder(p.clone())
            } else {
                Step::DeleteFile(p.clone())
            };
            // A folder that isn't empty because something in it was left.
            let left = is_dir
                && self.out.skipped > 0
                && there(&p).is_some_and(|m| m.is_dir())
                && std::fs::read_dir(&p).is_ok_and(|mut d| d.next().is_some());
            if !left && there(&p).is_some() {
                match self.step(&step, &p) {
                    Did::Stop => return None,
                    Did::Yes | Did::Taken | Did::Skipped => {}
                }
            }
            self.p.items_done += 1;
            self.p.bytes_done += size;
        }
        Some(())
    }

    /// Lists what is to be deleted: folders before what is in them. Links are not followed.
    fn look_to_delete(&mut self, p: PathBuf, all: &mut Vec<(PathBuf, bool, u64)>) -> Option<()> {
        let Ok(m) = std::fs::symlink_metadata(&p) else {
            return Some(()); // gone
        };
        let size = if m.is_dir() { 0 } else { m.len() };
        // A link to a folder goes the way a folder does, and nothing else.
        let link = m.file_type().is_symlink_dir();
        all.push((p.clone(), m.is_dir() || link, size));
        self.p.items = all.len() as u64;
        self.p.bytes += size;
        self.p.now = plain(&p);
        self.tell(false)?;
        if !m.is_dir() {
            return Some(());
        }
        loop {
            let read = std::fs::read_dir(&p).and_then(|d| d.collect::<Result<Vec<_>, _>>());
            match read {
                Ok(list) => {
                    for e in list {
                        self.look_to_delete(e.path(), all)?;
                    }
                    return Some(());
                }
                Err(e) => {
                    if !self.trouble(&p, &fileinfo::error(e))? {
                        return Some(());
                    }
                }
            }
        }
    }

    // --- Archives ---------------------------------------------------------------------------

    /// Something with an archive didn't work: whether to try again.
    fn failed(&mut self, path: &Path, e: &Fail) -> Option<bool> {
        if let Fail::Stopped = e {
            return None;
        }
        self.trouble_is(Trouble {
            verb: self.verb(),
            path: path.to_path_buf(),
            reason: e.words(),
            in_use: false,
            admin: false,
        })
    }

    /// What is in an archive; `Some(None)`: it is left alone.
    fn index(&mut self, file: &Path) -> Option<Option<Index>> {
        self.p.now = file.to_path_buf();
        self.tell(true)?;
        loop {
            match Index::read(file) {
                Ok(i) => return Some(Some(i)),
                Err(e) => {
                    if !self.failed(file, &e)? {
                        return Some(None);
                    }
                }
            }
        }
    }

    /// Out of a phone or camera, into a folder.
    fn fetch(&mut self, items: &[PathBuf], dest: &Path) -> Option<()> {
        self.p.now = items.first().cloned().unwrap_or_default();
        self.tell(true)?;
        let near = match dest.is_dir() {
            true => dest,
            false => dest.parent().unwrap_or(dest),
        };
        let ours = long(&self.part_name(near, 0));
        loop {
            let _ = std::fs::remove_dir_all(&ours);
            (self.p.bytes_done, self.p.items_done) = (0, 0);
            let r = phone::Load::of(items).and_then(|load| {
                (self.p.items, self.p.bytes) = load.amount();
                self.p.phase = Phase::Working;
                std::fs::create_dir_all(&ours)?;
                let mut on = hear(&mut self.p, self.judge, &mut self.told);
                load.copy(&ours, &mut on)
            });
            let Err(e) = r else {
                return self.settle(&ours, dest);
            };
            let again = self.failed(items.first().unwrap_or(&ours), &e);
            if again != Some(true) {
                let _ = std::fs::remove_dir_all(&ours);
                return again.map(drop);
            }
        }
    }

    /// Onto a phone.
    fn send(&mut self, items: &[PathBuf], dest: &Path) -> Option<()> {
        self.tell(true)?;
        let add: Vec<(PathBuf, String)> =
            items.iter().map(|p| (p.clone(), String::new())).collect();
        self.count(&add);
        self.p.phase = Phase::Working;
        // One after the other: what is there already is not sent again.
        for p in items {
            loop {
                let before = self.p.bytes_done;
                let r = {
                    let mut on = hear(&mut self.p, self.judge, &mut self.told);
                    phone::send(std::slice::from_ref(p), dest, &mut on)
                };
                let Err(e) = r else { break };
                self.p.bytes_done = before;
                if !self.failed(p, &e)? {
                    break;
                }
            }
        }
        Some(())
    }

    fn unpack(&mut self, items: &[PathBuf], dest: &Path) -> Option<()> {
        if items.first().is_some_and(|p| phone::is_phone(p)) {
            return self.fetch(items, dest);
        }
        let at: Vec<(PathBuf, String)> = items.iter().filter_map(|p| archive::split(p)).collect();
        let Some((file, first)) = at.first().cloned() else {
            return Some(());
        };
        let want: Vec<String> = match at.iter().any(|(_, inner)| inner.is_empty()) {
            true => Vec::new(), // all of it
            false => at.into_iter().map(|a| a.1).collect(),
        };
        let base = match want.is_empty() {
            true => "",
            false => first.rsplit_once('\\').map_or("", |b| b.0),
        };
        let Some(index) = self.index(&file)? else {
            return Some(());
        };
        let there_is = dest.is_dir();
        let near = match there_is {
            true => dest,
            false => dest.parent().unwrap_or(dest),
        };
        self.dest = long(near);
        (self.p.items, self.p.bytes) = index.amount(&want);
        self.room()?;
        self.p.phase = Phase::Working;
        // Everything goes into a folder of its own first, so that nothing is half there.
        let ours = long(&self.part_name(near, 0));
        let done = self.unpack_to(&index, &file, &want, base, &ours);
        if done != Some(true) {
            let _ = std::fs::remove_dir_all(&ours);
            return done.map(drop);
        }
        self.settle(&ours, dest)
    }

    /// Everything is there, in a folder of ours: it goes where it is to go.
    fn settle(&mut self, ours: &Path, dest: &Path) -> Option<()> {
        if !dest.is_dir() && copying::rename(ours, &long(dest), false).is_ok() {
            self.out.created.push(dest.to_path_buf());
            return Some(());
        }
        let _ = std::fs::create_dir_all(long(dest));
        let all = std::fs::read_dir(ours).into_iter().flatten().flatten();
        let all: Vec<PathBuf> = all.map(|e| e.path()).collect();
        (self.what, self.dest) = (What::Move, long(dest));
        let went = self.transfer(&all);
        let _ = std::fs::remove_dir_all(ours);
        went
    }

    /// Unpacks into a new folder, asking for a password where it takes one. `Some(false)`:
    /// it is left alone.
    fn unpack_to(
        &mut self,
        index: &Index,
        file: &Path,
        want: &[String],
        base: &str,
        to: &Path,
    ) -> Option<bool> {
        let mut password: Option<String> = None;
        loop {
            let _ = std::fs::remove_dir_all(to);
            (self.p.bytes_done, self.p.items_done) = (0, 0);
            let r = match std::fs::create_dir(to) {
                Err(e) => Err(Fail::from(e)),
                // What is asked for is asked for at once.
                Ok(()) if password.is_none() && index.locked(want) => Err(Fail::Password),
                Ok(()) => {
                    let mut on = hear(&mut self.p, self.judge, &mut self.told);
                    index.unpack(want, base, to, password.as_deref(), &mut on)
                }
            };
            match r {
                Ok(left) => {
                    self.out.skipped += left;
                    return Some(true);
                }
                Err(Fail::Password) => {
                    let wrong = password.is_some();
                    match self
                        .judge
                        .ask(Question::Password(file.to_path_buf(), wrong))
                    {
                        Answer::Password(p) => password = Some(p),
                        _ => return None,
                    }
                }
                Err(e) => {
                    if !self.failed(file, &e)? {
                        return Some(false);
                    }
                }
            }
        }
    }

    /// Writes a file under a name of its own, and gives it its real one when it is whole.
    fn make(
        &mut self,
        to: &Path,
        replace: bool,
        write: &dyn Fn(std::fs::File, &mut archive::On<'_>) -> Result<(), Fail>,
    ) -> Option<bool> {
        let dir = to.parent().unwrap_or(to);
        let part = long(&self.part_name(dir, 0));
        self.p.phase = Phase::Working;
        loop {
            (self.p.bytes_done, self.p.items_done) = (0, 0);
            let r = match std::fs::File::create(&part) {
                Err(e) => Err(Fail::from(e)),
                Ok(f) => {
                    let mut on = hear(&mut self.p, self.judge, &mut self.told);
                    write(f, &mut on)
                }
            };
            let r = r.and_then(|()| {
                copying::rename(&part, &long(to), replace)
                    .map_err(|e| Fail::Other(copying::words(&e)))
            });
            match r {
                Ok(()) => return Some(true),
                Err(e) => {
                    let _ = std::fs::remove_file(&part);
                    if !self.failed(to, &e)? {
                        return Some(false);
                    }
                }
            }
        }
    }

    fn pack(&mut self, items: &[PathBuf], zip: &Path) -> Option<()> {
        self.tell(true)?;
        let mut add: Vec<(PathBuf, String)> = items
            .iter()
            .map(|p| (p.clone(), name_of(p).to_string_lossy().into_owned()))
            .collect();
        distinct(&mut add, &|_| false);
        self.count(&add);
        // Taken since it was chosen.
        let zip = match there(zip) {
            Some(_) => free_name(zip.parent().unwrap_or(zip), &name_of(zip), false, false),
            None => zip.to_path_buf(),
        };
        if self.make(&zip, false, &|f, on| archive::pack(f, &add, on))? {
            self.out.created.push(zip);
        }
        Some(())
    }

    fn count(&mut self, add: &[(PathBuf, String)]) {
        for (p, _) in add {
            let (n, b) = archive::amount_of(p);
            self.p.items += n;
            self.p.bytes += b;
        }
    }

    fn add(&mut self, items: &[PathBuf], dest: &Path) -> Option<()> {
        if phone::is_phone(dest) {
            return self.send(items, dest);
        }
        let Some((file, inner)) = archive::split(dest) else {
            return Some(());
        };
        let Some(index) = self.index(&file)? else {
            return Some(());
        };
        let there: Vec<listing::Entry> = index.list(&inner).unwrap_or_default();
        let taken = |name: &str| there.iter().find(|e| e.lower() == name.to_lowercase());
        let mut names: Vec<(PathBuf, String)> = items
            .iter()
            // Not itself.
            .filter(|p| !copying::same_file(p, &file))
            .map(|p| (p.clone(), name_of(p).to_string_lossy().into_owned()))
            .collect();
        let mut at = Vec::new();
        let mut clashes = Vec::new();
        for (i, (p, name)) in names.iter().enumerate() {
            if let Some(e) = taken(name) {
                at.push(i);
                clashes.push(Clash {
                    new: Item::of(p),
                    there: Item {
                        path: e.path.clone(),
                        is_dir: e.is_dir,
                        size: e.size.unwrap_or(0),
                        changed: e.modified.unwrap_or(0),
                    },
                });
            }
        }
        let mut out: Vec<String> = Vec::new();
        if !clashes.is_empty() {
            let choices = self.ask_clashes(clashes)?;
            for (i, c) in at.into_iter().zip(choices).rev() {
                match c {
                    Choice::Skip => {
                        names.remove(i);
                    }
                    Choice::Replace => out.push(join(&inner, &names[i].1)),
                    Choice::Both => {
                        let name = names[i].1.clone();
                        let (stem, ext) = match name.rfind('.') {
                            Some(d) if d > 0 && !names[i].0.is_dir() => name.split_at(d),
                            _ => (&*name, ""),
                        };
                        let free = (2..)
                            .map(|n| format!("{stem} ({n}){ext}"))
                            .find(|n| taken(n).is_none());
                        names[i].1 = free.unwrap_or(name);
                    }
                }
            }
        }
        if names.is_empty() {
            return Some(());
        }
        distinct(&mut names, &|n| taken(n).is_some());
        for (_, n) in &mut names {
            *n = join(&inner, n);
        }
        self.count(&names);
        self.change(&file, &index, &out, None, &names)?;
        Some(())
    }

    /// Writes an archive again ([`Index::rewrite`]).
    fn change(
        &mut self,
        file: &Path,
        index: &Index,
        out: &[String],
        renamed: Option<(&str, &str)>,
        add: &[(PathBuf, String)],
    ) -> Option<bool> {
        self.p.bytes += there(file).map_or(0, |m| m.len());
        let gone = |p: &str| out.iter().any(|o| archive::is_in(p, o));
        self.make(file, true, &|f, on| {
            let still = || match index.current() {
                true => Ok(()),
                false => Err(Fail::Other("The archive was changed meanwhile".into())),
            };
            still()?;
            index.rewrite(f, &gone, renamed, add, on)?;
            // It may have taken long.
            still()
        })
    }

    fn take_out(&mut self, items: &[PathBuf]) -> Option<()> {
        let q = Question::Nuke(Why::Asked, items.to_vec());
        if self.judge.ask(q) != Answer::Yes {
            return None;
        }
        let at: Vec<(PathBuf, String)> = items.iter().filter_map(|p| archive::split(p)).collect();
        let Some(file) = at.first().map(|a| a.0.clone()) else {
            return Some(());
        };
        let Some(index) = self.index(&file)? else {
            return Some(());
        };
        let out: Vec<String> = at
            .into_iter()
            .map(|a| a.1)
            .filter(|i| !i.is_empty())
            .collect();
        if !out.is_empty() {
            self.change(&file, &index, &out, None, &[])?;
        }
        Some(())
    }

    fn rename_in(&mut self, items: &[PathBuf], to: &Path) -> Option<()> {
        let from = items.first().and_then(|p| archive::split(p));
        let (Some((file, from)), Some((_, to))) = (from, archive::split(to)) else {
            return Some(());
        };
        let Some(index) = self.index(&file)? else {
            return Some(());
        };
        self.change(&file, &index, &[], Some((&from, &to)), &[])?;
        Some(())
    }

    /// Puts items in the Recycle Bin back where they were. (Windows does it, and would ask in
    /// a window of its own about names that are taken by now: that is asked here first.)
    fn restore(&mut self, items: &[PathBuf]) -> Option<()> {
        self.p.phase = Phase::Waiting;
        self.p.items = items.len() as u64;
        self.p.now = items.first().cloned().unwrap_or_default();
        self.tell(true)?;
        let bin = crow_win32::recycle::list().unwrap_or_default();
        // What each one is, and where it goes.
        let mut all: Vec<(String, Option<Back>)> = Vec::new();
        let mut clashes = Vec::new();
        let mut at = Vec::new();
        for p in items {
            let parsing = p.to_string_lossy().into_owned();
            let r = bin.iter().find(|r| r.parsing == parsing);
            let back = r.and_then(|r| {
                Some(Back {
                    to: Path::new(r.from.as_ref()?).join(r.file()),
                    is_dir: r.is_dir,
                    choice: None,
                })
            });
            if let (Some(r), Some(b)) = (r, &back)
                && there(&b.to).is_some()
            {
                at.push(all.len());
                clashes.push(Clash {
                    new: Item {
                        path: p.clone(),
                        is_dir: r.is_dir,
                        size: r.size.unwrap_or(0),
                        changed: Item::of(p).changed,
                    },
                    there: Item::of(&b.to),
                });
            }
            all.push((parsing, back));
        }
        if !clashes.is_empty() {
            let choices = self.ask_clashes(clashes)?;
            for (i, c) in at.into_iter().zip(choices) {
                if let Some(b) = &mut all[i].1 {
                    b.choice = Some(c);
                }
            }
        }
        for (parsing, back) in all {
            if !self.tell_item(&parsing) {
                return None;
            }
            let names = [parsing.clone()];
            let Some(b) = back.filter(|b| b.choice.is_some()) else {
                // Nothing is in its way.
                self.put_back(&names)?;
                continue;
            };
            match b.choice {
                Some(Choice::Skip) | None => self.out.skipped += 1,
                Some(Choice::Replace) => {
                    // The one there goes to the Recycle Bin in its place.
                    let went = copying::recycle(std::slice::from_ref(&b.to), false);
                    if went.is_ok() && there(&b.to).is_none() {
                        self.put_back(&names)?;
                    } else {
                        self.out.skipped += 1;
                    }
                }
                Some(Choice::Both) => {
                    // The one there makes way for a moment.
                    match put_beside(&b.to, b.is_dir, || self.put_back(&names)) {
                        Some(went) => went?,
                        None => self.out.skipped += 1,
                    }
                }
            }
        }
        Some(())
    }

    /// The next one's turn: whether to go on.
    fn tell_item(&mut self, name: &str) -> bool {
        self.p.now = PathBuf::from(name);
        self.p.items_done += 1;
        self.tell(false).is_some()
    }

    /// Has Windows restore something.
    fn put_back(&mut self, parsing: &[String]) -> Option<()> {
        loop {
            match crow_win32::recycle::restore(None, parsing) {
                Ok(()) => return Some(()),
                Err(e) => {
                    let first = PathBuf::from(parsing.first().cloned().unwrap_or_default());
                    if !self.trouble(&first, &e)? {
                        return Some(());
                    }
                }
            }
        }
    }

    fn purge(&mut self, items: &[PathBuf]) -> Option<()> {
        let q = Question::Nuke(Why::Asked, items.to_vec());
        if self.judge.ask(q) != Answer::Yes {
            return None;
        }
        self.p.phase = Phase::Waiting;
        self.tell(true)?;
        let names: Vec<String> = items
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        loop {
            match crow_win32::recycle::delete_quietly(&names) {
                Ok(()) => return Some(()),
                Err(e) => {
                    let first = items.first().cloned().unwrap_or_default();
                    if !self.trouble(&first, &e)? {
                        return Some(());
                    }
                }
            }
        }
    }

    fn empty(&mut self) -> Option<()> {
        if self.judge.ask(Question::Nuke(Why::All, Vec::new())) != Answer::Yes {
            return None;
        }
        self.p.phase = Phase::Waiting;
        self.tell(true)?;
        loop {
            match crow_win32::recycle::empty_quietly() {
                Ok(()) => return Some(()),
                Err(e) => {
                    if !self.trouble(Path::new("The Recycle Bin"), &e)? {
                        return Some(());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// Answers questions from a list, and stops after so many reports.
    #[derive(Default)]
    struct Script {
        answers: VecDeque<Answer>,
        asked: Vec<Question>,
        heard: u64,
        stop_at: Option<u64>,
        last: Progress,
    }

    impl Judge for Script {
        fn ask(&mut self, q: Question) -> Answer {
            self.asked.push(q);
            self.answers.pop_front().unwrap_or(Answer::Stop)
        }

        fn heard(&mut self, p: &Progress) -> bool {
            self.heard += 1;
            self.last = p.clone();
            self.stop_at.is_none_or(|n| p.bytes_done < n)
        }
    }

    #[test]
    fn archives_are_made_and_taken_apart() {
        let t = Temp::new("archive");
        let src = t.dir("src");
        std::fs::write(src.join("a.txt"), "alpha").unwrap();
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub").join("b.txt"), "beta").unwrap();
        let zip = t.0.join("x.zip");
        let go = |what, items: &[PathBuf], dest: Option<&Path>, answers: &[Answer]| {
            let mut s = script(answers);
            let task = Task {
                what,
                items: items.to_vec(),
                dest: dest.map(Path::to_path_buf),
            };
            let out = run(&task, &mut s);
            (out, s)
        };
        let (out, s) = go(What::Pack, std::slice::from_ref(&src), Some(&zip), &[]);
        assert_eq!(out.created, std::slice::from_ref(&zip));
        assert!(s.last.bytes_done <= 9);
        // All of it, into a folder that is made for it.
        let (out, _) = go(
            What::Unpack,
            std::slice::from_ref(&zip),
            Some(&t.0.join("new")),
            &[],
        );
        assert_eq!(out.created, [t.0.join("new")]);
        assert_eq!(std::fs::read(t.0.join(r"new\src\a.txt")).unwrap(), b"alpha");
        // One thing of it, where there is one of that name already.
        let dest = t.dir("dest");
        std::fs::write(dest.join("a.txt"), "old").unwrap();
        let inside = zip.join(r"src\a.txt");
        let (out, s) = go(
            What::Unpack,
            std::slice::from_ref(&inside),
            Some(&dest),
            &[all(Choice::Both, 1)],
        );
        assert!(matches!(&s.asked[0], Question::Clashes(c) if c.len() == 1));
        assert_eq!(out.created, [dest.join("a (2).txt")]);
        assert_eq!(std::fs::read(dest.join("a.txt")).unwrap(), b"old");
        assert_eq!(std::fs::read(dest.join("a (2).txt")).unwrap(), b"alpha");
        // Nothing of ours is left behind.
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 2);

        // Adding, renaming, deleting.
        std::fs::write(t.0.join("c.txt"), "gamma").unwrap();
        let (out, _) = go(
            What::Add,
            &[t.0.join("c.txt")],
            Some(&zip.join(r"src\sub")),
            &[],
        );
        assert!(!out.stopped);
        let (_, s) = go(
            What::Add,
            &[t.0.join("c.txt")],
            Some(&zip.join(r"src\sub")),
            &[all(Choice::Skip, 1)],
        );
        assert_eq!(s.asked.len(), 1);
        go(
            What::RenameIn,
            &[zip.join(r"src\sub")],
            Some(&zip.join(r"src\other")),
            &[],
        );
        go(What::TakeOut, &[inside], None, &[Answer::Yes]);
        let i = Index::read(&zip).unwrap();
        let mut names: Vec<String> = i.items.into_iter().map(|i| i.path).collect();
        names.sort();
        assert_eq!(
            names,
            ["src", r"src\other", r"src\other\b.txt", r"src\other\c.txt"]
        );
        // Two of one name, and a folder the archive itself is in.
        let (x, y) = (t.file("p\\same.txt", "one"), t.file("q\\same.txt", "two"));
        let (out, _) = go(What::Pack, &[x, y], Some(&t.0.join("two.zip")), &[]);
        assert_eq!(out.created.len(), 1);
        let i = Index::read(&t.0.join("two.zip")).unwrap();
        let names: Vec<&str> = i.items.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(names, ["same.txt", "same (2).txt"]);
        let inner = t.dir("p").join("in.zip");
        std::fs::rename(t.0.join("two.zip"), &inner).unwrap();
        let (out, _) = go(What::Add, &[t.0.join("p")], Some(&inner), &[]);
        assert!(!out.stopped && out.skipped == 0);
        assert_eq!(Index::read(&inner).unwrap().items.len(), 5);
        // What is no archive.
        std::fs::write(t.0.join("bad.7z"), "nothing").unwrap();
        let (out, s) = go(
            What::Unpack,
            &[t.0.join("bad.7z")],
            Some(&t.0.join("bad")),
            &[Answer::Skip],
        );
        assert!(matches!(s.asked[0], Question::Trouble(_)));
        assert!(out.created.is_empty() && !t.0.join("bad").exists());
    }

    fn script(answers: &[Answer]) -> Script {
        Script {
            answers: answers.iter().cloned().collect(),
            ..Default::default()
        }
    }

    fn all(c: Choice, n: usize) -> Answer {
        Answer::Choices(vec![c; n])
    }

    /// An empty folder of the test's own, deleted afterwards.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("crow-tx-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            // Its real name, without "..\" and such.
            Self(plain(&d.canonicalize().unwrap()))
        }

        fn dir(&self, p: &str) -> PathBuf {
            let d = self.0.join(p);
            std::fs::create_dir_all(&d).unwrap();
            d
        }

        fn file(&self, p: &str, text: &str) -> PathBuf {
            let f = self.0.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, text).unwrap();
            f
        }

        fn read(&self, p: &str) -> String {
            std::fs::read_to_string(self.0.join(p)).unwrap_or_else(|_| "(none)".into())
        }

        /// Everything in it, files with a slash for folders.
        fn list(&self, p: &str) -> Vec<String> {
            fn walk(d: &Path, root: &Path, out: &mut Vec<String>) {
                for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                    let rel = e.path().strip_prefix(root).unwrap().display().to_string();
                    if e.file_type().unwrap().is_dir() {
                        out.push(format!("{rel}\\"));
                        walk(&e.path(), root, out);
                    } else {
                        out.push(rel);
                    }
                }
            }
            let mut out = Vec::new();
            let d = self.0.join(p);
            walk(&d, &d, &mut out);
            out.sort();
            out
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(long(&self.0));
        }
    }

    fn task(what: What, items: &[&Path], dest: Option<&Path>) -> Task {
        Task {
            what,
            items: items.iter().map(|p| p.to_path_buf()).collect(),
            dest: dest.map(Path::to_path_buf),
        }
    }

    #[test]
    fn copies_folders_and_files() {
        let t = Temp::new("copy");
        t.file("a\\one.txt", "1");
        t.file("a\\sub\\two.txt", "22");
        t.dir("a\\empty");
        let b = t.dir("b");
        let a = t.0.join("a");
        fileinfo::set_attributes(&a.join("sub"), fileinfo::HIDDEN, 0).unwrap();
        let mut j = script(&[]);
        let out = run(&task(What::Copy, &[&a], Some(&b)), &mut j);
        assert!(!out.stopped && out.skipped == 0);
        assert_eq!(out.created, [b.join("a")]);
        let want = [
            "a\\",
            "a\\empty\\",
            "a\\one.txt",
            "a\\sub\\",
            "a\\sub\\two.txt",
        ];
        assert_eq!(t.list("b"), want);
        assert_eq!(t.read("b\\a\\sub\\two.txt"), "22");
        let hidden = fileinfo::attributes(&b.join("a").join("sub")).unwrap();
        assert!(hidden & fileinfo::HIDDEN != 0);
        assert!(j.asked.is_empty());
        assert_eq!((j.last.items, j.last.bytes), (5, 3));
        // The ones they were made from are as they were.
        assert_eq!(t.list("a").len(), 4);
    }

    #[test]
    fn copies_in_the_same_folder_get_names() {
        let t = Temp::new("same");
        let f = t.file("x.tar.gz", "x");
        let d = t.dir("a.b");
        t.file("a.b\\in.txt", "in");
        for _ in 0..2 {
            let mut j = script(&[]);
            run(&task(What::Copy, &[&f, &d], Some(&t.0)), &mut j);
            assert!(j.asked.is_empty());
        }
        let top: Vec<String> = t
            .list("")
            .into_iter()
            .filter(|n| !n.contains("in.txt"))
            .collect();
        assert_eq!(
            top,
            [
                "a.b - Copy (2)\\",
                "a.b - Copy\\",
                "a.b\\",
                "x.tar - Copy (2).gz",
                "x.tar - Copy.gz",
                "x.tar.gz"
            ]
        );
        assert_eq!(t.read("a.b - Copy\\in.txt"), "in");
        // Moving something to where it is does nothing.
        let mut j = script(&[]);
        let out = run(&task(What::Move, &[&f], Some(&t.0)), &mut j);
        assert!(out.created.is_empty() && f.exists() && j.asked.is_empty());
    }

    #[test]
    fn taken_names_are_asked_about_first() {
        let t = Temp::new("clash");
        for n in ["1", "2", "3"] {
            t.file(&format!("a\\{n}.txt"), &format!("new {n}"));
            t.file(&format!("b\\a\\{n}.txt"), &format!("old {n}"));
        }
        t.file("a\\4.txt", "new 4");
        let (a, b) = (t.0.join("a"), t.0.join("b"));
        // Stopped at the question: nothing happened.
        let mut j = script(&[Answer::Stop]);
        let out = run(&task(What::Copy, &[&a], Some(&b)), &mut j);
        assert!(out.stopped && !b.join("a\\4.txt").exists());
        let Question::Clashes(c) = &j.asked[0] else {
            panic!("{:?}", j.asked)
        };
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].there.path, b.join("a\\1.txt"));
        // One of each.
        let answers = [Choice::Replace, Choice::Skip, Choice::Both];
        let mut j = script(&[Answer::Choices(answers.to_vec())]);
        let out = run(&task(What::Copy, &[&a], Some(&b)), &mut j);
        assert!(!out.stopped && out.created.is_empty());
        assert_eq!(t.read("b\\a\\1.txt"), "new 1");
        assert_eq!(t.read("b\\a\\2.txt"), "old 2");
        assert_eq!(t.read("b\\a\\3.txt"), "old 3");
        assert_eq!(t.read("b\\a\\3 (2).txt"), "new 3");
        assert_eq!(t.read("b\\a\\4.txt"), "new 4");
        assert_eq!(t.list("b").len(), 6);
        assert_eq!(j.asked.len(), 1);
    }

    #[test]
    fn replaces_files_that_are_only_to_be_read() {
        let t = Temp::new("readonly");
        let a = t.file("a.txt", "new");
        let old = t.file("b\\a.txt", "old");
        fileinfo::set_attributes(&old, fileinfo::READ_ONLY, 0).unwrap();
        for by_copy in [true, false] {
            let a = t.file("a.txt", "new");
            let mut j = script(&[all(Choice::Replace, 1)]);
            start(
                &task(What::Move, &[&a], Some(&t.0.join("b"))),
                &mut j,
                by_copy,
            );
            assert_eq!(j.asked.len(), 1, "{:?}", j.asked);
            assert_eq!(t.read("b\\a.txt"), "new");
            assert!(!a.exists());
        }
        assert!(!a.exists());
        assert_eq!(t.list("b"), ["a.txt"]);
    }

    #[test]
    fn moves_on_the_same_drive_and_merges() {
        let t = Temp::new("move");
        t.file("a\\x\\1.txt", "1");
        t.file("a\\x\\same.txt", "new");
        t.file("a\\y.txt", "y");
        t.file("b\\a\\x\\same.txt", "old");
        let (a, b) = (t.0.join("a"), t.0.join("b"));
        let mut j = script(&[all(Choice::Skip, 1)]);
        let out = run(&task(What::Move, &[&a], Some(&b)), &mut j);
        assert!(!out.stopped);
        // What was skipped stays where it was, and so do its folders.
        assert_eq!(t.list("a"), ["x\\", "x\\same.txt"]);
        assert_eq!(
            t.list("b"),
            ["a\\", "a\\x\\", "a\\x\\1.txt", "a\\x\\same.txt", "a\\y.txt"]
        );
        assert_eq!(t.read("b\\a\\x\\same.txt"), "old");
        // Once more with nothing in the way: the whole folder goes.
        let c = t.dir("c");
        let mut j = script(&[]);
        let out = run(&task(What::Move, &[&a], Some(&c)), &mut j);
        assert_eq!(out.created, [c.join("a")]);
        assert!(!a.exists());
        assert_eq!(t.read("c\\a\\x\\same.txt"), "new");
    }

    #[test]
    fn moves_to_another_drive_delete_only_what_arrived() {
        let t = Temp::new("drive");
        t.file("a\\1.txt", "1");
        t.file("a\\sub\\2.txt", "new");
        t.file("b\\a\\sub\\2.txt", "old");
        let (a, b) = (t.0.join("a"), t.0.join("b"));
        let mut j = script(&[all(Choice::Skip, 1)]);
        let out = start(&task(What::Move, &[&a], Some(&b)), &mut j, true);
        assert!(!out.stopped);
        assert_eq!(t.list("a"), ["sub\\", "sub\\2.txt"]);
        assert_eq!(t.read("b\\a\\1.txt"), "1");
        assert_eq!(t.read("b\\a\\sub\\2.txt"), "old");
        let mut j = script(&[all(Choice::Replace, 1)]);
        start(&task(What::Move, &[&a], Some(&b)), &mut j, true);
        assert!(!a.exists());
        assert_eq!(t.read("b\\a\\sub\\2.txt"), "new");
    }

    #[test]
    fn stopping_leaves_no_half_files() {
        let t = Temp::new("stop");
        let big = t.0.join("big.bin");
        std::fs::write(&big, vec![1u8; 40_000_000]).unwrap();
        let old = t.file("b\\big.bin", "old");
        let b = t.0.join("b");
        for by_copy in [false, true] {
            let what = if by_copy { What::Move } else { What::Copy };
            let mut j = script(&[all(Choice::Replace, 1)]);
            j.stop_at = Some(1);
            let mut e = task(what, &[&big], Some(&b));
            e.dest = Some(b.clone());
            let out = start(&e, &mut j, by_copy);
            if out.stopped {
                assert_eq!(std::fs::read(&old).unwrap(), b"old");
            }
            assert!(big.exists() || std::fs::read(&old).unwrap().len() == 40_000_000);
            assert_eq!(t.list("b"), ["big.bin"]);
            if !big.exists() {
                break;
            }
        }
    }

    #[test]
    fn a_folder_does_not_go_into_itself() {
        let t = Temp::new("self");
        t.file("a\\1.txt", "1");
        let sub = t.dir("a\\sub");
        let a = t.0.join("a");
        for what in [What::Copy, What::Move] {
            let mut j = script(&[Answer::Yes, Answer::Skip]);
            let out = run(&task(what, &[&a], Some(&sub)), &mut j);
            assert!(!out.stopped && out.skipped == 1);
            assert_eq!(t.list("a"), ["1.txt", "sub\\"]);
        }
        // Nor does it onto itself.
        let mut j = script(&[]);
        run(&task(What::Move, &[&a], Some(&t.0)), &mut j);
        assert_eq!(t.list("a"), ["1.txt", "sub\\"]);
    }

    fn junction(link: &Path, to: &Path) -> bool {
        let r = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(to)
            .stdout(std::process::Stdio::null())
            .status();
        r.is_ok_and(|s| s.success())
    }

    /// The same folder by two ways: a file copied or moved onto itself is still there.
    #[test]
    fn onto_itself_by_another_way() {
        let t = Temp::new("alias");
        let f = t.file("real\\x.txt", "precious");
        let real = t.0.join("real");
        let link = t.0.join("link");
        assert!(junction(&link, &real));
        for (what, by_copy) in [(What::Move, true), (What::Move, false)] {
            let mut j = script(&[all(Choice::Replace, 1), all(Choice::Replace, 1)]);
            start(&task(what, &[&f], Some(&link)), &mut j, by_copy);
            assert_eq!(t.read("real\\x.txt"), "precious");
        }
        // Copying it there is copying it beside itself.
        let mut j = script(&[]);
        run(&task(What::Copy, &[&f], Some(&link)), &mut j);
        assert_eq!(t.list("real"), ["x - Copy.txt", "x.txt"]);
        // And a folder of one name: both are one.
        t.file("real\\d\\in.txt", "in");
        let d = real.join("d");
        for by_copy in [true, false] {
            let mut j = script(&[all(Choice::Replace, 1)]);
            start(&task(What::Move, &[&d], Some(&link)), &mut j, by_copy);
            assert_eq!(t.read("real\\d\\in.txt"), "in");
        }
        // Deleting the link leaves what it goes to.
        let mut j = script(&[Answer::Yes]);
        run(&task(What::Delete, &[&link], None), &mut j);
        assert!(!link.exists() && f.exists());
    }

    #[test]
    fn links_are_not_followed() {
        let t = Temp::new("links");
        t.file("outside\\keep.txt", "keep");
        t.file("a\\1.txt", "1");
        assert!(junction(&t.0.join("a\\link"), &t.0.join("outside")));
        let b = t.dir("b");
        let a = t.0.join("a");
        let mut j = script(&[]);
        let out = run(&task(What::Copy, &[&a], Some(&b)), &mut j);
        assert_eq!((out.links, t.list("b").len()), (1, 2), "{:?}", j.asked);
        // By copy, a move leaves the link (and so its folder) where it is.
        let c = t.dir("c");
        let mut j = script(&[]);
        start(&task(What::Move, &[&a], Some(&c)), &mut j, true);
        assert!(a.join("link").exists());
        let mut j = script(&[Answer::Yes]);
        let out = run(&task(What::Delete, &[&a], None), &mut j);
        assert!(!out.stopped && !a.exists());
        assert_eq!(t.read("outside\\keep.txt"), "keep");
    }

    #[test]
    fn deleting_asks_first() {
        let t = Temp::new("delete");
        let ro = t.file("a\\sub\\ro.txt", "x");
        fileinfo::set_attributes(&ro, fileinfo::READ_ONLY, 0).unwrap();
        t.file("a\\2.txt", "x");
        let a = t.0.join("a");
        let mut j = script(&[Answer::Stop]);
        let out = run(&task(What::Delete, &[&a], None), &mut j);
        assert!(out.stopped && ro.exists());
        assert!(matches!(j.asked[0], Question::Nuke(Why::Asked, _)));
        let mut j = script(&[Answer::Yes]);
        let out = run(&task(What::Delete, &[&a], None), &mut j);
        assert!(!out.stopped && !a.exists());
    }

    /// A file that is open elsewhere: the question says so, and the rest is done.
    #[test]
    fn what_fails_is_asked_about() {
        use std::os::windows::fs::OpenOptionsExt;
        let t = Temp::new("busy");
        let busy = t.file("a\\busy.txt", "busy");
        t.file("a\\fine.txt", "fine");
        t.file("a\\later.txt", "later");
        let (a, b) = (t.0.join("a"), t.dir("b"));
        let open = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&busy)
            .unwrap();
        let mut j = script(&[Answer::Yes, Answer::Skip]);
        let out = run(&task(What::Copy, &[&a], Some(&b)), &mut j);
        assert_eq!((out.skipped, out.stopped), (1, false));
        let Question::Trouble(tr) = &j.asked[0] else {
            panic!()
        };
        assert!(tr.in_use && tr.path == busy && tr.verb == "copy", "{tr:?}");
        assert_eq!(j.asked.len(), 2); // it was tried again
        assert_eq!(t.list("b"), ["a\\", "a\\fine.txt", "a\\later.txt"]);
        // Deleting: the folder stays with the file in it, without a second question.
        let mut j = script(&[Answer::Yes, Answer::Skip]);
        let out = run(&task(What::Delete, &[&a], None), &mut j);
        assert!(!out.stopped);
        assert_eq!(j.asked.len(), 2);
        assert_eq!(t.list("a"), ["busy.txt"]);
        drop(open);
        // Moving it by copy while it can be read but not deleted: both stay.
        let open = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&busy)
            .unwrap();
        let c = t.dir("c");
        let mut j = script(&[Answer::SkipAll]);
        start(&task(What::Move, &[&busy], Some(&c)), &mut j, true);
        assert_eq!(t.read("c\\busy.txt"), "busy");
        assert!(busy.exists());
        drop(open);
    }

    #[test]
    fn long_paths_and_odd_names() {
        let t = Temp::new("long");
        let mut deep = long(&t.0).join("a");
        for _ in 0..12 {
            deep = deep.join("a folder with quite a long name");
        }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("file.txt"), "deep").unwrap();
        // A name that only exists in this form of path.
        std::fs::write(long(&t.0).join("a").join("dot."), "dot").unwrap();
        assert!(deep.to_string_lossy().len() > 300);
        let (a, b) = (t.0.join("a"), t.dir("b"));
        let mut j = script(&[]);
        let out = run(&task(What::Copy, &[&a], Some(&b)), &mut j);
        assert!(!out.stopped && out.skipped == 0, "{:?}", j.asked);
        let mut want = long(&b).join("a");
        for _ in 0..12 {
            want = want.join("a folder with quite a long name");
        }
        assert_eq!(std::fs::read(want.join("file.txt")).unwrap(), b"deep");
        let dot = long(&b).join("a").join("dot.");
        assert_eq!(std::fs::read(dot).unwrap(), b"dot");
        let mut j = script(&[Answer::Yes]);
        let out = run(&task(What::Delete, &[&a], None), &mut j);
        assert!(!out.stopped && !a.exists(), "{:?}", j.asked);
    }

    #[test]
    fn a_folder_and_a_file_of_one_name() {
        let t = Temp::new("kinds");
        t.file("x\\in.txt", "in");
        t.file("b\\x", "a file");
        let (x, b) = (t.0.join("x"), t.0.join("b"));
        for by_copy in [true, false] {
            let mut j = script(&[all(Choice::Both, 1)]);
            start(&task(What::Copy, &[&x], Some(&b)), &mut j, by_copy);
            let Question::Clashes(c) = &j.asked[0] else {
                panic!()
            };
            assert!(!c[0].can_replace());
        }
        assert_eq!(t.read("b\\x"), "a file");
        assert_eq!(t.read("b\\x (2)\\in.txt"), "in");
        // Even a wrong answer doesn't lose the file.
        let mut j = script(&[all(Choice::Replace, 1), all(Choice::Skip, 1)]);
        run(&task(What::Copy, &[&x], Some(&b)), &mut j);
        assert_eq!(t.read("b\\x"), "a file");
        // The other way around.
        let f = t.file("y", "a file");
        t.file("b\\y\\in.txt", "in");
        let mut j = script(&[all(Choice::Replace, 1), all(Choice::Both, 1)]);
        run(&task(What::Move, &[&f], Some(&b)), &mut j);
        assert_eq!(t.read("b\\y\\in.txt"), "in");
        assert_eq!(t.read("b\\y (2)"), "a file");
    }

    /// Nor does a folder that is moved as a whole take the place of a file.
    #[test]
    fn a_whole_folder_never_replaces_a_file() {
        let t = Temp::new("wholefolder");
        t.file("x\\in.txt", "in");
        t.file("b\\x", "a file");
        let (x, b) = (t.0.join("x"), t.0.join("b"));
        let mut j = script(&[all(Choice::Replace, 1), all(Choice::Replace, 1)]);
        j.answers.push_back(all(Choice::Both, 1));
        run(&task(What::Move, &[&x], Some(&b)), &mut j);
        assert_eq!(t.read("b\\x"), "a file");
        assert_eq!(t.read("b\\x (2)\\in.txt"), "in");
        // And no link to one.
        t.file("y\\in.txt", "in");
        let link = t.0.join("link");
        assert!(junction(&link, &t.0.join("y")));
        t.file("b\\link", "a file");
        let mut j = script(&[all(Choice::Replace, 1), all(Choice::Skip, 1)]);
        run(&task(What::Move, &[&link], Some(&b)), &mut j);
        assert_eq!(t.read("b\\link"), "a file");
        assert!(link.join("in.txt").exists());
    }

    /// A file of a name Windows would take for another's.
    #[test]
    fn a_dot_at_the_end_is_part_of_the_name() {
        let t = Temp::new("dot");
        let good = t.file("x", "good");
        t.file("dir\\in.txt", "good");
        for odd in ["x.", "x "] {
            std::fs::write(long(&t.0).join(odd), "odd").unwrap();
        }
        std::fs::create_dir(long(&t.0).join("dir.")).unwrap();
        for what in [What::Delete, What::Recycle] {
            std::fs::write(long(&t.0).join("x."), "odd").unwrap();
            let odd = [t.0.join("x."), t.0.join("x "), t.0.join("dir.")];
            let odd: Vec<&Path> = odd.iter().map(PathBuf::as_path).collect();
            let mut j = script(&[Answer::Yes]);
            let out = run(&task(what, &odd, None), &mut j);
            assert!(!out.stopped && j.asked.len() == 1, "{:?}", j.asked);
            assert_eq!(std::fs::read(&good).unwrap(), b"good");
            assert_eq!(t.read("dir\\in.txt"), "good");
            assert_eq!(t.list(""), ["dir\\", "dir\\in.txt", "x"]);
        }
    }

    /// Folders can be some 16,000 deep; here a 20th of that, with a 20th of the room.
    #[test]
    fn very_deep_folders() {
        let t = Temp::new("deep");
        let mut deep = long(&t.dir("a"));
        for _ in 0..800 {
            deep.push("d");
            std::fs::create_dir(&deep).unwrap();
        }
        std::fs::write(deep.join("f"), "deep").unwrap();
        let (a, b) = (t.0.join("a"), t.dir("b"));
        let work = move || {
            let mut j = script(&[]);
            let out = run(&task(What::Copy, &[&a], Some(&b)), &mut j);
            assert!(!out.stopped && out.skipped == 0);
            let mut j = script(&[Answer::Yes]);
            let out = run(&task(What::Delete, &[&a, &b], None), &mut j);
            assert!(!out.stopped && !a.exists() && !b.exists());
        };
        let t = std::thread::Builder::new().stack_size(crate::transfer::STACK / 20);
        t.spawn(work).unwrap().join().unwrap();
    }

    #[test]
    fn names_in_another_case() {
        let t = Temp::new("case");
        let f = t.file("a\\File.TXT", "new");
        t.file("b\\file.txt", "old");
        let mut j = script(&[all(Choice::Replace, 1)]);
        run(&task(What::Copy, &[&f], Some(&t.0.join("b"))), &mut j);
        assert_eq!(j.asked.len(), 1);
        assert_eq!(t.read("b\\file.txt"), "new");
        assert_eq!(t.list("b").len(), 1);
    }

    /// All that belongs to files, one by one and several at a time: other streams, dates,
    /// and names that are no text.
    #[test]
    fn what_belongs_to_a_file_comes_with_it() {
        use std::os::windows::ffi::OsStringExt;
        let odd: OsString = OsString::from_wide(&[0x61, 0xD800, 0x62]);
        for (n, by_copy) in [(1, false), (1, true), (4, false), (4, true)] {
            let t = Temp::new("belongs");
            let (a, b) = (t.dir("a"), t.dir("b"));
            let old = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
            for i in 0..n {
                let f = a.join(format!("{i}.txt"));
                std::fs::write(&f, vec![i as u8; 100_000 * (1 + 3 * (i % 2))]).unwrap();
                std::fs::write(a.join(format!("{i}.txt:Zone.Identifier")), "ZoneId=3").unwrap();
                let open = std::fs::OpenOptions::new().write(true).open(&f).unwrap();
                open.set_modified(old).unwrap();
            }
            std::fs::hard_link(a.join("0.txt"), t.0.join("link.txt")).unwrap();
            std::fs::write(a.join(&odd), "odd").unwrap();
            let what = if by_copy { What::Move } else { What::Copy };
            // Itself, and as part of a folder.
            let top = t.0.join(&odd);
            std::fs::write(&top, "top").unwrap();
            let mut j = script(&[]);
            let out = start(&task(what, &[&a, &top], Some(&b)), &mut j, by_copy);
            assert!(!out.stopped && out.skipped == 0, "{:?}", j.asked);
            for i in 0..n {
                let f = b.join("a").join(format!("{i}.txt"));
                let zone = b.join("a").join(format!("{i}.txt:Zone.Identifier"));
                assert_eq!(std::fs::read(zone).unwrap(), b"ZoneId=3");
                assert_eq!(std::fs::metadata(&f).unwrap().modified().unwrap(), old);
            }
            assert_eq!(std::fs::read(b.join("a").join(&odd)).unwrap(), b"odd");
            assert_eq!(std::fs::read(b.join(&odd)).unwrap(), b"top");
            assert_eq!((a.exists(), top.exists()), (!by_copy, !by_copy));
            // Its other name is still there.
            assert_eq!(
                std::fs::metadata(t.0.join("link.txt")).unwrap().len(),
                100_000
            );
            let mut j = script(&[Answer::Yes]);
            run(&task(What::Delete, &[&b.join(&odd)], None), &mut j);
            assert!(!b.join(&odd).exists());
        }
    }

    /// Many files of all sizes, and what they are like at the other end.
    fn many(t: &Temp) -> (PathBuf, Vec<(String, Vec<u8>)>) {
        let a = t.dir("many");
        let mut list = Vec::new();
        for i in 0..120usize {
            let name = format!("{}\\{i}.bin", i % 7);
            let size = [0, 1, 4096, 70_000, 300_000, 1_500_000][i % 6];
            let bytes: Vec<u8> = (0..size).map(|k| (k * 31 + i) as u8).collect();
            let p = a.join(&name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, &bytes).unwrap();
            list.push((name, bytes));
        }
        fileinfo::set_attributes(&a.join("0\\0.bin"), fileinfo::READ_ONLY, 0).unwrap();
        fileinfo::set_attributes(&a.join("1\\1.bin"), fileinfo::HIDDEN, 0).unwrap();
        (a, list)
    }

    #[test]
    fn many_files_arrive_whole() {
        let t = Temp::new("many");
        let (a, list) = many(&t);
        for by_copy in [false, true] {
            let b = t.dir(if by_copy { "moved" } else { "copied" });
            let what = if by_copy { What::Move } else { What::Copy };
            let mut j = script(&[]);
            let out = start(&task(what, &[&a], Some(&b)), &mut j, by_copy);
            assert!(!out.stopped && out.skipped == 0 && j.asked.is_empty());
            assert_eq!(out.created, [b.join("many")]);
            assert_eq!(
                (j.last.items_done, j.last.bytes_done),
                (j.last.items, {
                    list.iter().map(|(_, b)| b.len() as u64).sum::<u64>()
                })
            );
            for (name, bytes) in &list {
                assert_eq!(&std::fs::read(b.join("many").join(name)).unwrap(), bytes);
                assert_eq!(a.join(name).exists(), !by_copy);
            }
            let m = std::fs::metadata(b.join("many\\0\\0.bin")).unwrap();
            assert!(m.permissions().readonly());
            assert!(!t.list(".").iter().any(|n| n.ends_with(PART)));
        }
        assert!(!a.exists());
    }

    #[test]
    fn many_files_stop_when_asked() {
        let t = Temp::new("manystop");
        let (a, list) = many(&t);
        let all: u64 = list.iter().map(|(_, b)| b.len() as u64).sum();
        for (k, at) in [1, all / 3, all - 1].into_iter().enumerate() {
            let b = t.dir(&format!("b{k}"));
            let mut j = script(&[]);
            j.stop_at = Some(at);
            let out = run(&task(What::Copy, &[&a], Some(&b)), &mut j);
            assert!(j.asked.is_empty());
            // What is there is whole, and nothing else is.
            let mut found = 0;
            for (name, bytes) in &list {
                if let Ok(there) = std::fs::read(b.join("many").join(name)) {
                    assert_eq!(&there, bytes);
                    found += 1;
                }
            }
            assert!(out.stopped || found == list.len());
            let files = t.list(&format!("b{k}"));
            assert_eq!(files.iter().filter(|n| !n.ends_with('\\')).count(), found);
        }
        assert_eq!(
            t.list("many").iter().filter(|n| !n.ends_with('\\')).count(),
            120
        );
    }

    #[test]
    fn many_files_with_names_that_are_taken() {
        let t = Temp::new("manytaken");
        let (a, list) = many(&t);
        let there = t.file("b\\many\\3\\3.bin", "mine");
        let b = t.0.join("b");
        let mut j = script(&[all(Choice::Skip, 1)]);
        let out = run(&task(What::Copy, &[&a], Some(&b)), &mut j);
        assert!(!out.stopped && j.asked.len() == 1);
        assert_eq!(std::fs::read(&there).unwrap(), b"mine");
        assert_eq!(
            t.list("b").iter().filter(|n| !n.ends_with('\\')).count(),
            list.len()
        );
        // Two of one name from two folders: the second is asked about.
        let (x, y) = (t.file("x\\same.txt", "one"), t.file("y\\same.txt", "two"));
        let c = t.dir("c");
        let mut j = script(&[all(Choice::Both, 1)]);
        let out = run(&task(What::Copy, &[&x, &y], Some(&c)), &mut j);
        assert!(!out.stopped && j.asked.len() == 1, "{:?}", j.asked);
        let mut got = [t.read("c\\same.txt"), t.read("c\\same (2).txt")];
        got.sort();
        assert_eq!(got, ["one", "two"]);
    }

    /// How fast it is beside plain copies, with `CROWSHELL_MEASURE_COPY` set: 5,000 files of
    /// 4 KB and one of 1 GB, in the temp folder.
    #[test]
    fn measure() {
        if std::env::var_os("CROWSHELL_MEASURE_COPY").is_none() {
            return;
        }
        let t = Temp::new("measure");
        let (small, big) = (t.dir("small"), t.dir("big"));
        for i in 0..5000 {
            std::fs::write(small.join(format!("{i}.bin")), [7u8; 4096]).unwrap();
        }
        let chunk: Vec<u8> = (0..1 << 24).map(|i: u32| (i * 7) as u8).collect();
        std::fs::write(big.join("big.bin"), chunk.repeat(64)).unwrap();
        for from in [&small, &big] {
            for round in 0..5 {
                let ours = t.dir(&format!("ours{round}"));
                let now = Instant::now();
                run(&task(What::Copy, &[from], Some(&ours)), &mut script(&[]));
                let ours_took = now.elapsed();
                let plain = t.dir(&format!("plain{round}"));
                let now = Instant::now();
                for e in std::fs::read_dir(from).unwrap().flatten() {
                    std::fs::copy(e.path(), plain.join(e.file_name())).unwrap();
                }
                println!("{from:?}: {ours_took:?}, plain copies {:?}", now.elapsed());
                std::fs::remove_dir_all(&ours).unwrap();
                std::fs::remove_dir_all(&plain).unwrap();
            }
        }
    }

    #[test]
    fn what_comes_back_stands_beside() {
        let t = Temp::new("beside");
        let to = t.file("a.txt", "mine");
        let did = put_beside(&to, false, || {
            assert!(!to.exists() && t.read("a (2).txt") == "mine");
            std::fs::write(&to, "old").unwrap();
        });
        assert!(did.is_some());
        assert_eq!(
            (t.read("a.txt"), t.read("a (2).txt")),
            ("mine".into(), "old".into())
        );
        // It did not come back after all.
        put_beside(&to, false, || ()).unwrap();
        assert_eq!(t.list(""), ["a (2).txt", "a.txt"]);
        assert_eq!(t.read("a.txt"), "mine");
    }

    #[test]
    fn a_folder_made_of_a_drive_is_seen() {
        let a = fileinfo::HIDDEN | fileinfo::SYSTEM | fileinfo::ARCHIVE;
        let seen = fileinfo::HIDDEN | fileinfo::SYSTEM;
        assert_eq!(kept_attributes(Path::new(r"\\?\E:\x"), a), seen);
        assert_eq!(kept_attributes(Path::new(r"\\?\E:\"), a), 0);
        assert_eq!(name_of(Path::new(r"\\?\E:\")), "E");
        assert_eq!(name_of(Path::new(r"\\?\UNC\PC\Music")), "Music");
    }

    /// An archive another program writes to while we write it again: theirs stays.
    #[test]
    fn an_archive_that_changes_meanwhile() {
        struct Meddler(PathBuf, bool);
        impl Judge for Meddler {
            fn ask(&mut self, q: Question) -> Answer {
                assert!(matches!(q, Question::Trouble(t) if t.reason.contains("changed")));
                Answer::Skip
            }
            fn heard(&mut self, p: &Progress) -> bool {
                if p.phase == Phase::Working && !std::mem::replace(&mut self.1, true) {
                    std::fs::write(&self.0, "theirs").unwrap();
                }
                true
            }
        }
        let t = Temp::new("meddled");
        let (a, zip) = (t.file("a.txt", "a"), t.0.join("x.zip"));
        run(&task(What::Pack, &[&a], Some(&zip)), &mut script(&[]));
        let b = t.file("b.txt", "b");
        let mut j = Meddler(zip.clone(), false);
        run(&task(What::Add, &[&b], Some(&zip)), &mut j);
        assert!(j.1);
        assert_eq!(std::fs::read(&zip).unwrap(), b"theirs");
        assert!(!t.list("").iter().any(|n| n.ends_with(PART)));
    }

    #[test]
    fn what_was_thrown_away_is_known() {
        let mut t = Thrown::default();
        let p = |s: &str| PathBuf::from(s);
        let gone = [(p(r"C:\A\one.TXT"), r"C:\$Recycle.Bin\$R1.txt".to_string())];
        let todo = vec![p(r"C:\a\one.txt"), p(r"C:\a\two"), p(r"C:\a\left")];
        t.note(todo, &gone, &|p| p.ends_with("left"));
        let one = Some(gone[0].1.clone());
        assert_eq!(t.items, [(p(r"C:\a\one.txt"), one), (p(r"C:\a\two"), None)]);
    }

    /// What can't go to the Recycle Bin (here for its name) is not looked for there.
    #[test]
    fn what_is_deleted_for_good_is_not_undone() {
        let t = Temp::new("forgood");
        std::fs::write(long(&t.0).join("x."), "odd").unwrap();
        let mut j = script(&[Answer::Yes]);
        let out = run(&task(What::Recycle, &[&t.0.join("x.")], None), &mut j);
        assert_eq!((out.thrown.items.len(), out.thrown.for_good), (0, 1));
        // Not deleted after all.
        std::fs::write(long(&t.0).join("x."), "odd").unwrap();
        let mut j = script(&[Answer::Stop]);
        let out = run(&task(What::Recycle, &[&t.0.join("x.")], None), &mut j);
        assert_eq!((out.thrown.items.len(), out.thrown.for_good), (0, 0));
    }

    #[test]
    fn free_names() {
        let t = Temp::new("names");
        t.file("a.txt", "");
        t.file("a (2).txt", "");
        let n = |name: &str, dir, own| {
            let p = free_name(&t.0, &OsString::from(name), dir, own);
            p.file_name().unwrap().to_string_lossy().into_owned()
        };
        assert_eq!(n("a.txt", false, false), "a (3).txt");
        assert_eq!(n("a.txt", false, true), "a - Copy.txt");
        assert_eq!(n("v1.2", true, false), "v1.2 (2)");
        assert_eq!(n(".gitignore", false, false), ".gitignore (2)");
    }

    /// Answers anything, and notes what may be gone by that.
    struct Wild {
        g: crate::fuzz::Rng,
        may_go: std::collections::HashSet<Vec<u8>>,
        /// Stops once in so many times.
        stops: usize,
        said: Vec<String>,
    }

    impl Judge for Wild {
        fn ask(&mut self, q: Question) -> Answer {
            if self.stops < 100 && self.g.one_in(8) {
                return Answer::Stop;
            }
            let Question::Clashes(all) = q else {
                self.said.push(format!("{q:?}"));
                return [Answer::Skip, Answer::SkipAll][self.g.below(2)].clone();
            };
            let choose = |c: &Clash| match self.g.below(3) {
                0 if c.can_replace() => Choice::Replace,
                1 => Choice::Skip,
                _ => Choice::Both,
            };
            let choices: Vec<Choice> = all.iter().map(choose).collect();
            for (c, choice) in all.iter().zip(&choices) {
                self.said.push(format!("{choice:?} {:?}", c.there.path));
                if *choice == Choice::Replace {
                    // What is there, and whatever else is to go there.
                    let there = c.there.path.to_string_lossy().to_lowercase();
                    self.may_go.extend(std::fs::read(&c.there.path));
                    let same = |o: &&Clash| o.there.path.to_string_lossy().to_lowercase() == there;
                    for o in all.iter().filter(same) {
                        self.may_go.extend(std::fs::read(&o.new.path));
                    }
                }
            }
            Answer::Choices(choices)
        }

        fn heard(&mut self, _: &Progress) -> bool {
            !self.g.one_in(self.stops)
        }
    }

    /// Anything copied and moved anywhere: no file is lost, or half, or changed, unless it was
    /// to be replaced.
    #[test]
    fn nothing_is_ever_lost() {
        use crate::fuzz::{Rng, rounds};
        use std::collections::{BTreeMap, HashSet};
        fn tree(d: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>, dirs: &mut Vec<PathBuf>) {
            dirs.push(d.to_path_buf());
            for e in std::fs::read_dir(d).unwrap().flatten() {
                match e.file_type().unwrap().is_dir() {
                    true => tree(&e.path(), files, dirs),
                    false => drop(files.insert(e.path(), std::fs::read(e.path()).unwrap())),
                }
            }
        }
        let names = [
            "a",
            "b.txt",
            "B.TXT",
            "c",
            "c - Copy",
            "ä ö.txt",
            "x.tar.gz",
            "b (2).txt",
        ];
        for seed in 0..rounds(6) {
            let t = Temp::new("wild");
            let mut g = Rng::new(seed);
            let mut made = vec![t.0.clone()];
            for id in 0..5 + g.below(25) {
                let p = g.pick(&made).join(g.pick(&names));
                if p.exists() {
                } else if g.one_in(3) {
                    std::fs::create_dir(&p).unwrap();
                    made.push(p);
                } else {
                    let size = *g.pick(&[0, 0, 3, 70_000, 1_100_000]);
                    let mut text = format!("{seed} {id} ").into_bytes();
                    text.resize(text.len() + size, b'x');
                    std::fs::write(&p, text).unwrap();
                    if g.one_in(6) {
                        fileinfo::set_attributes(&p, fileinfo::READ_ONLY, 0).unwrap();
                    }
                }
            }
            let mut log = Vec::new();
            for _ in 0..4 {
                let (mut before, mut dirs) = (BTreeMap::new(), Vec::new());
                tree(&t.0, &mut before, &mut dirs);
                let mut all: Vec<PathBuf> = before.keys().cloned().collect();
                all.extend(dirs[1..].iter().cloned());
                let items: Vec<PathBuf> =
                    (0..1 + g.below(4)).map(|_| g.pick(&all).clone()).collect();
                let dest = g.pick(&dirs).clone();
                let what = *g.pick(&[What::Copy, What::Move]);
                let by_copy = g.one_in(2);
                let mut j = Wild {
                    g: Rng::new(seed * 7 + log.len() as u64),
                    may_go: HashSet::new(),
                    stops: *g.pick(&[1_000_000_000, 1_000_000_000, 30]),
                    said: Vec::new(),
                };
                let task = Task {
                    what,
                    items: items.clone(),
                    dest: Some(dest.clone()),
                };
                let out = start(&task, &mut j, by_copy);
                log.push(format!(
                    "{what:?} {by_copy} {items:?} -> {dest:?} {:?} {out:?}",
                    j.said
                ));
                let (mut after, mut dirs) = (BTreeMap::new(), Vec::new());
                tree(&t.0, &mut after, &mut dirs);
                let was: HashSet<&Vec<u8>> = before.values().collect();
                let is: HashSet<&Vec<u8>> = after.values().collect();
                for (p, c) in &before {
                    let there = is.contains(c) || j.may_go.contains(c);
                    assert!(there, "{seed}: {p:?} is gone\n{log:#?}");
                    // What was copied is where it was.
                    let stays = what == What::Copy && !j.may_go.contains(c);
                    assert!(!stays || after.get(p) == Some(c), "{seed}: {p:?}\n{log:#?}");
                }
                for (p, c) in &after {
                    assert!(was.contains(c), "{seed}: {p:?} is new\n{log:#?}");
                    assert!(!p.ends_with(PART), "{seed}: {p:?}");
                }
                // All of it arrived.
                if !out.stopped && out.skipped == 0 && j.said.is_empty() {
                    for i in &items {
                        for (p, c) in before.iter().filter(|(p, _)| p.starts_with(i)) {
                            let n = |m: &BTreeMap<PathBuf, Vec<u8>>| {
                                let below = m.iter().filter(|(p, _)| p.starts_with(&dest));
                                below.filter(|(_, x)| *x == c).count()
                            };
                            assert!(n(&after) > 0, "{seed}: {p:?} isn't there\n{log:#?}");
                        }
                    }
                }
            }
        }
    }
}
