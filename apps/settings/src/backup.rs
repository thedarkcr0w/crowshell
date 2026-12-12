//! Backing up folders: what is new or changed since the last time is copied into a folder
//! named after the date, as plain files anyone can open without CrowShell:
//!
//! ```text
//! E:\CrowShell backup\MY-PC\2026-12-10 15.30\C\Users\me\Documents\letter.txt
//! E:\CrowShell backup\MY-PC\2026-12-11 12.00\C\Users\me\Documents\letter.txt   (changed)
//! E:\CrowShell backup\MY-PC\2026-12-11 12.00.txt                               (the deleted)
//! ```
//!
//! How a folder was on a date is, of each file, the newest copy up to that date. Of files that
//! change often only so many copies are kept. Nothing outside the backup's own folder is ever
//! changed or deleted; restoring never writes over a file that is there.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::ErrorKind;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::{Duration, SystemTime};

use crow_win32::{clock, copying, files, tasksched};

/// The argument this program is started with to back up, without a window.
pub const ARGUMENT: &str = "--backup";
/// The folder of backups, in the place that was chosen.
const FOLDER: &str = "CrowShell backup";
/// What a file is called until it is whole.
const PART: &str = ".crowshell-part";
/// How the last backup went, in the backup's folder.
const LAST: &str = "last backup.txt";
const TASK: &str = "\\CrowShell backup";

/// The file is only in the cloud: reading it would download it.
/// <https://learn.microsoft.com/en-us/windows/win32/fileio/file-attribute-constants>
const ONLINE_ONLY: u32 = 0x1000 | 0x4_0000 | 0x40_0000;

// --- What is backed up ----------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum When {
    #[default]
    Click,
    Daily,
    Weekly,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Plan {
    pub folders: Vec<PathBuf>,
    pub to: Option<PathBuf>,
    /// Copies kept of a file that changes; 0: all.
    pub keep: usize,
    pub when: When,
}

impl Default for Plan {
    fn default() -> Self {
        use files::Known;
        let usual = [Known::Documents, Known::Pictures, Known::Desktop];
        Self {
            folders: usual
                .into_iter()
                .filter_map(files::known_folder)
                .map(PathBuf::from)
                .collect(),
            to: None,
            keep: 5,
            when: When::Click,
        }
    }
}

fn plan_file() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join("backup.ini"))
}

impl Plan {
    pub fn load() -> Self {
        plan_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| Self::read(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let f = plan_file().ok_or(ErrorKind::NotFound)?;
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let part = f.with_extension("new");
        std::fs::write(&part, self.text())?;
        std::fs::rename(part, f)
    }

    fn text(&self) -> String {
        let mut s = String::new();
        for f in &self.folders {
            s.push_str(&format!("folder = {}\n", f.display()));
        }
        if let Some(to) = &self.to {
            s.push_str(&format!("to = {}\n", to.display()));
        }
        let when = match self.when {
            When::Click => "click",
            When::Daily => "daily",
            When::Weekly => "weekly",
        };
        s.push_str(&format!("keep = {}\nwhen = {when}\n", self.keep));
        s
    }

    fn read(text: &str) -> Self {
        let mut p = Self {
            folders: Vec::new(),
            ..Self::default()
        };
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            let v = v.trim();
            match k.trim() {
                "folder" => p.folders.push(v.into()),
                "to" => p.to = Some(v.into()),
                "keep" => p.keep = v.parse().unwrap_or(p.keep),
                "when" => {
                    p.when = match v {
                        "daily" => When::Daily,
                        "weekly" => When::Weekly,
                        _ => When::Click,
                    }
                }
                _ => {}
            }
        }
        p
    }

    /// The folder this PC's backups are in.
    pub fn root(&self) -> Option<PathBuf> {
        let name = crow_win32::sysinfo::device_name();
        Some(self.to.as_ref()?.join(FOLDER).join(name))
    }

    /// Why this can't be a backup's place.
    pub fn wrong(&self) -> Option<&'static str> {
        self.wrong_if(self.to.as_ref().is_some_and(|t| t.is_dir()))
    }

    /// The same, with whether the place for the copies is there as it was looked at (on a
    /// thread: it may be a share that is gone, of which Windows says nothing for 20 s).
    pub fn wrong_if(&self, there: bool) -> Option<&'static str> {
        if self.to.is_none() {
            return Some("Choose where the copies go first");
        }
        if self.folders.is_empty() {
            return Some("Choose a folder to back up first");
        }
        if !there {
            return Some("The place for the copies isn't there now. Is the drive plugged in?");
        }
        None
    }
}

// --- Windows' Task Scheduler ----------------------------------------------------------------

/// The task that backs up, as Windows describes tasks (pure; unit tested).
fn task_xml(program: &str, when: When) -> Option<String> {
    let days = match when {
        When::Click => return None,
        When::Daily => "<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>",
        When::Weekly => {
            "<ScheduleByWeek><WeeksInterval>1</WeeksInterval>\
             <DaysOfWeek><Sunday/></DaysOfWeek></ScheduleByWeek>"
        }
    };
    let program = program
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    Some(format!(
        "<?xml version=\"1.0\"?>\
         <Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\
         <RegistrationInfo><Description>Backs up the folders chosen in CrowShell's \
         Settings.</Description></RegistrationInfo>\
         <Triggers><CalendarTrigger><StartBoundary>2026-01-01T12:00:00</StartBoundary>\
         {days}</CalendarTrigger></Triggers>\
         <Principals><Principal id=\"Author\"><LogonType>InteractiveToken</LogonType>\
         <RunLevel>LeastPrivilege</RunLevel></Principal></Principals>\
         <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\
         <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\
         <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\
         <StartWhenAvailable>true</StartWhenAvailable>\
         <ExecutionTimeLimit>PT0S</ExecutionTimeLimit></Settings>\
         <Actions Context=\"Author\"><Exec><Command>{program}</Command>\
         <Arguments>{ARGUMENT}</Arguments></Exec></Actions></Task>"
    ))
}

/// Has Windows start the backups, or no longer. Worker threads only, with COM.
pub fn schedule(when: When) -> crow_win32::Result<()> {
    let program = crow_win32::elevated::this()?;
    match task_xml(&program, when) {
        Some(xml) => tasksched::register_xml(TASK, &xml),
        None => match tasksched::delete(TASK) {
            // There was none.
            Err(e) if copying::missing(&e) => Ok(()),
            r => r,
        },
    }
}

// --- Names -----------------------------------------------------------------------------------

/// A moment as a folder's name: they sort by time (pure; unit tested).
fn stamp(t: &clock::LocalTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}.{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute()
    )
}

/// Whether a folder's name is a date as [`stamp`] makes it, maybe with more after it.
fn is_stamp(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() >= 16
        && b[..16].iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b' ',
            13 => *c == b'.',
            _ => c.is_ascii_digit(),
        })
}

/// The date of a [`stamp`] for people.
pub fn when_text(stamp: &str) -> String {
    let n = |r: std::ops::Range<usize>| stamp.get(r).and_then(|s| s.parse::<u16>().ok());
    let parts = (n(0..4), n(5..7), n(8..10), n(11..13), n(14..16));
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi)) = parts else {
        return stamp.to_string();
    };
    let t = clock::at(y, mo, d, h, mi);
    let text = |u: Vec<u16>| String::from_utf16_lossy(&u);
    format!("{}, {}", text(t.date_short()), text(t.time_short()))
}

/// Where a file is in a backup: "C:\a\b" is "C\a\b", "\\server\share\a" is
/// "Network\server\share\a" (pure; unit tested).
pub fn inside(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                    out.push((d.to_ascii_uppercase() as char).to_string());
                }
                Prefix::UNC(s, d) | Prefix::VerbatimUNC(s, d) => {
                    out.push("Network");
                    out.push(s);
                    out.push(d);
                }
                _ => return None,
            },
            Component::RootDir => {}
            Component::Normal(n) => out.push(n),
            _ => return None,
        }
    }
    (out.components().count() > 1 || path.has_root()).then_some(out)
}

/// Where a file of a backup came from (pure; unit tested).
pub fn outside(rel: &Path) -> Option<PathBuf> {
    let mut parts = rel.components().map(|c| match c {
        Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
        _ => None,
    });
    let first = parts.next()??;
    let rest: Vec<String> = parts.collect::<Option<_>>()?;
    match first.as_str() {
        "Network" if rest.len() >= 2 => Some(PathBuf::from(format!(r"\\{}", rest.join("\\")))),
        d if d.len() == 1 && d.as_bytes()[0].is_ascii_alphabetic() => {
            Some(PathBuf::from(format!(r"{d}:\{}", rest.join("\\"))))
        }
        _ => None,
    }
}

/// How names are compared.
fn key(rel: &Path) -> String {
    rel.to_string_lossy().to_lowercase()
}

/// `a` is `b` or inside it.
fn within(a: &Path, b: &Path) -> bool {
    let (a, b) = (key(a), key(b));
    let b = b.trim_end_matches('\\');
    a == b || a.strip_prefix(b).is_some_and(|r| r.starts_with('\\'))
}

/// The same moment, as far as a file system keeps it (FAT: two seconds).
fn same_time(a: SystemTime, b: SystemTime) -> bool {
    let apart = a
        .duration_since(b)
        .or_else(|_| b.duration_since(a))
        .unwrap_or_default();
    apart <= Duration::from_secs(2)
}

// --- What is there --------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
struct Copy {
    /// Which of [`Store::dates`].
    date: usize,
    size: u64,
    modified: SystemTime,
}

#[derive(Clone, PartialEq, Debug)]
struct Kept {
    /// Its name as the newest copy has it.
    rel: PathBuf,
    /// Oldest first.
    copies: Vec<Copy>,
    /// The dates it was found deleted.
    gone: Vec<usize>,
}

impl Kept {
    /// The copy it was on a date: none when it wasn't there yet, or no longer.
    fn at(&self, date: usize) -> Option<Copy> {
        let c = self.copies.iter().rfind(|c| c.date <= date)?;
        let gone = self.gone.iter().any(|g| *g > c.date && *g <= date);
        (!gone).then_some(*c)
    }
}

/// What a backup's folder has.
#[derive(Default, Debug)]
pub struct Store {
    root: PathBuf,
    /// Names of the dated folders, oldest first.
    pub dates: Vec<String>,
    files: HashMap<String, Kept>,
}

/// A line of a folder in a backup.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Item {
    pub name: String,
    pub folder: bool,
    pub size: u64,
    /// Files in a folder.
    pub files: usize,
}

impl Store {
    /// Reads a backup's folder; an empty one when there is none.
    pub fn read(root: &Path) -> Self {
        let mut dates = HashSet::new();
        for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            match e.file_type() {
                Ok(t) if t.is_dir() && is_stamp(&name) => dates.insert(name),
                Ok(t) if t.is_file() && is_stamp(&name) => match name.strip_suffix(".txt") {
                    Some(n) => dates.insert(n.to_string()),
                    None => false,
                },
                _ => false,
            };
        }
        let mut dates: Vec<String> = dates.into_iter().collect();
        dates.sort();
        let mut s = Self {
            root: root.to_path_buf(),
            files: HashMap::new(),
            dates,
        };
        for date in 0..s.dates.len() {
            let folder = root.join(&s.dates[date]);
            let mut found = Vec::new();
            walk(&folder, &[], &mut |p, m| {
                if let Ok(rel) = p.strip_prefix(&folder)
                    && !key(rel).ends_with(PART)
                    && let Ok(modified) = m.modified()
                {
                    let size = m.len();
                    found.push((
                        rel.to_path_buf(),
                        Copy {
                            date,
                            size,
                            modified,
                        },
                    ));
                }
                true
            });
            for (rel, copy) in found {
                let k = s.kept(&rel);
                k.rel = rel;
                k.copies.push(copy);
            }
            let gone = std::fs::read_to_string(s.list_of(date)).unwrap_or_default();
            for line in gone.lines().filter_map(|l| l.strip_prefix('\t')) {
                s.kept(Path::new(line)).gone.push(date);
            }
        }
        s
    }

    fn kept(&mut self, rel: &Path) -> &mut Kept {
        self.files.entry(key(rel)).or_insert_with(|| Kept {
            rel: rel.to_path_buf(),
            copies: Vec::new(),
            gone: Vec::new(),
        })
    }

    /// The list of what was deleted by a date.
    fn list_of(&self, date: usize) -> PathBuf {
        self.root.join(format!("{}.txt", self.dates[date]))
    }

    fn path_of(&self, rel: &Path, c: Copy) -> PathBuf {
        self.root.join(&self.dates[c.date]).join(rel)
    }

    /// What was in a folder on a date; "" is the top. Folders first.
    pub fn items(&self, date: usize, folder: &Path) -> Vec<Item> {
        let mut out: BTreeMap<(bool, String), Item> = BTreeMap::new();
        let top = folder.as_os_str().is_empty();
        for k in self.files.values() {
            if !top && !within(&k.rel, folder) {
                continue;
            }
            let Some(copy) = k.at(date) else { continue };
            let skip = folder.components().count();
            let mut parts = k.rel.components().skip(skip);
            let Some(name) = parts.next() else { continue };
            let name = name.as_os_str().to_string_lossy().into_owned();
            let is_folder = parts.next().is_some();
            let item = out
                .entry((!is_folder, name.to_lowercase()))
                .or_insert(Item {
                    name,
                    folder: is_folder,
                    size: 0,
                    files: 0,
                });
            item.size += copy.size;
            item.files += 1;
        }
        let mut v: Vec<Item> = out.into_values().collect();
        v.sort_by(|a, b| {
            b.folder
                .cmp(&a.folder)
                .then_with(|| files::natural(&a.name, &b.name))
        });
        v
    }

    /// The copy a file or everything in a folder was on a date: where it is in the backup,
    /// and where it is now.
    fn at(&self, date: usize, what: &Path) -> Vec<(PathBuf, Copy)> {
        let mut v: Vec<_> = self
            .files
            .values()
            .filter(|k| what.as_os_str().is_empty() || within(&k.rel, what))
            .filter_map(|k| Some((k.rel.clone(), k.at(date)?)))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// How much all of it is.
    pub fn size(&self) -> u64 {
        let copies = self.files.values().flat_map(|k| &k.copies);
        copies.map(|c| c.size).sum()
    }
}

/// Calls `f` with every file under `dir`, until it answers false. Links are not followed.
/// Gives back the folders that could not be read.
fn walk(
    dir: &Path,
    except: &[&Path],
    f: &mut dyn FnMut(&Path, &std::fs::Metadata) -> bool,
) -> Vec<PathBuf> {
    let mut unread = Vec::new();
    let mut left = vec![dir.to_path_buf()];
    while let Some(d) = left.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            unread.push(d);
            continue;
        };
        for e in entries {
            let Ok(e) = e else {
                unread.push(d.clone());
                continue;
            };
            let p = e.path();
            let Ok(m) = e.metadata() else {
                unread.push(p);
                continue;
            };
            if m.is_symlink() || except.iter().any(|x| within(&p, x)) {
                continue;
            }
            if m.is_dir() {
                left.push(p);
            } else if !f(&p, &m) {
                return unread;
            }
        }
    }
    unread
}

/// How much the files in a folder are.
pub fn folder_size(dir: &Path) -> u64 {
    let mut size = 0;
    walk(dir, &[], &mut |_, m| {
        size += m.len();
        true
    });
    size
}

// --- Backing up ------------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Step {
    /// Files seen so far.
    Looking(usize),
    /// Files and bytes done, of how many, and the one being copied.
    Copying(usize, usize, u64, u64, String),
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Summary {
    pub copied: usize,
    pub bytes: u64,
    /// What could not be read, and why: the first few.
    pub failed: usize,
    pub failures: Vec<String>,
    /// Only in the cloud: not copied.
    pub online: usize,
    /// Deleted since the last time.
    pub gone: usize,
    pub stopped: bool,
}

impl Summary {
    fn fail(&mut self, path: &Path, why: &str) {
        self.failed += 1;
        if self.failures.len() < 5 {
            self.failures.push(format!("{}: {why}", path.display()));
        }
    }

    pub fn words(&self) -> String {
        let n = |n: usize| match n {
            1 => "1 file".to_string(),
            n => format!("{n} files"),
        };
        let mut s = match self.copied {
            0 => "Nothing new to copy".to_string(),
            c => format!("{} copied, {}", n(c), size_text(self.bytes)),
        };
        if self.failed > 0 {
            s.push_str(&format!(" \u{B7} {} couldn't be", n(self.failed)));
        }
        if self.online > 0 {
            s.push_str(&format!(" \u{B7} {} only online left out", n(self.online)));
        }
        if self.stopped {
            s.push_str(" \u{B7} stopped before the end");
        }
        s
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Trouble {
    /// More bytes are needed than are free.
    Space(u64, u64),
    Other(String),
}

impl Trouble {
    pub fn words(&self) -> String {
        match self {
            Trouble::Space(need, free) => format!(
                "Not enough room: it needs {}, and {} are free",
                size_text(*need),
                size_text(*free)
            ),
            Trouble::Other(w) => w.clone(),
        }
    }
}

pub fn size_text(b: u64) -> String {
    match b {
        b if b >= 1 << 40 => format!("{:.2} TB", b as f64 / (1u64 << 40) as f64),
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.0} MB", b as f64 / (1u64 << 20) as f64),
        b => format!("{} KB", b.div_ceil(1024)),
    }
}

/// A file to back up.
struct Wanted {
    from: PathBuf,
    rel: PathBuf,
    size: u64,
}

/// What a backup would do now.
#[derive(Default)]
struct Work {
    copy: Vec<Wanted>,
    gone: Vec<PathBuf>,
    /// All files, and their size.
    files: usize,
    bytes: u64,
    summary: Summary,
}

fn look(plan: &Plan, store: &Store, on: &mut dyn FnMut(Step) -> bool) -> Work {
    let mut w = Work::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut unread: Vec<PathBuf> = Vec::new();
    let mut sources = Vec::new();
    let newest = store.dates.len(); // after every date there is
    let backups = plan.to.as_ref().map(|t| t.join(FOLDER));
    let except: Vec<&Path> = backups.iter().map(PathBuf::as_path).collect();
    let mut go_on = true;
    for folder in &plan.folders {
        if !folder.is_dir() {
            w.summary.fail(folder, "it isn't there");
            continue;
        }
        sources.extend(inside(folder));
        let mut count = 0usize;
        let missed = walk(folder, &except, &mut |p, m| {
            count += 1;
            if count.is_multiple_of(256) && !on(Step::Looking(w.files)) {
                go_on = false;
                return false;
            }
            let Some(rel) = inside(p) else { return true };
            let k = key(&rel);
            if !seen.insert(k.clone()) {
                return true; // in two of the folders
            }
            if m.file_attributes() & ONLINE_ONLY != 0 {
                w.summary.online += 1;
                return true;
            }
            w.files += 1;
            w.bytes += m.len();
            let same = store
                .files
                .get(&k)
                .and_then(|kept| kept.at(newest))
                .is_some_and(|c| {
                    c.size == m.len() && m.modified().is_ok_and(|t| same_time(t, c.modified))
                });
            if !same {
                w.copy.push(Wanted {
                    from: p.to_path_buf(),
                    rel,
                    size: m.len(),
                });
            }
            true
        });
        for p in &missed {
            w.summary.fail(p, "it can't be read");
        }
        unread.extend(missed.iter().filter_map(|p| inside(p)));
        if !go_on {
            w.summary.stopped = true;
            return w;
        }
    }
    // What was there the last time, in a folder that was read, and no longer is.
    for (k, kept) in &store.files {
        if !seen.contains(k)
            && kept.at(newest).is_some()
            && sources.iter().any(|s| within(&kept.rel, s))
            && !unread.iter().any(|u| within(&kept.rel, u))
        {
            w.gone.push(kept.rel.clone());
        }
    }
    w.gone.sort();
    w
}

/// How many files and bytes the folders have, and how many of them a backup would copy now.
pub struct Measure {
    pub files: usize,
    pub bytes: u64,
    pub new: usize,
    pub new_bytes: u64,
}

pub fn measure(plan: &Plan, store: &Store) -> Measure {
    let w = look(plan, store, &mut |_| true);
    Measure {
        files: w.files,
        bytes: w.bytes,
        new: w.copy.len(),
        new_bytes: w.copy.iter().map(|c| c.size).sum(),
    }
}

/// Backs up now. `on` hears how it goes; answering false stops it.
pub fn run(plan: &Plan, root: &Path, on: &mut dyn FnMut(Step) -> bool) -> Result<Summary, Trouble> {
    run_at(plan, root, &stamp(&clock::now()), on)
}

fn run_at(
    plan: &Plan,
    root: &Path,
    stamp: &str,
    on: &mut dyn FnMut(Step) -> bool,
) -> Result<Summary, Trouble> {
    let other = |e: std::io::Error| Trouble::Other(format!("Can't write there: {e}"));
    std::fs::create_dir_all(root).map_err(other)?;
    let store = Store::read(root);
    let mut name = stamp.to_string();
    for n in 2.. {
        if !root.join(&name).exists() && !store.dates.contains(&name) {
            break;
        }
        name = format!("{stamp} ({n})");
    }
    let mut work = look(plan, &store, on);
    let need: u64 = work.copy.iter().map(|w| w.size).sum();
    if let Some((free, _)) = files::free_space(&root.to_string_lossy())
        && need > free
    {
        return Err(Trouble::Space(need, free));
    }
    let mut sum = std::mem::take(&mut work.summary);
    let here = root.join(&name);
    let all = work.copy.len();
    for (i, w) in work.copy.iter().enumerate() {
        if sum.stopped {
            break;
        }
        let shown = w.from.to_string_lossy().into_owned();
        let base = sum.bytes;
        if !on(Step::Copying(i, all, base, need, shown.clone())) {
            sum.stopped = true;
            break;
        }
        let to = here.join(&w.rel);
        let mut told = |done: u64| on(Step::Copying(i, all, base + done, need, shown.clone()));
        match copy_whole(&w.from, &to, &mut told) {
            Ok(true) => {
                sum.copied += 1;
                sum.bytes += w.size;
            }
            Ok(false) => sum.stopped = true,
            // The drive is full or gone: what is left would fail as well.
            Err(_) if !root.is_dir() => {
                return Err(Trouble::Other("The place for the copies is gone".into()));
            }
            // It was deleted just now.
            Err(_) if !w.from.exists() => {}
            Err(e) => sum.fail(&w.from, &copying::words(&e)),
        }
    }
    if !sum.stopped && !work.gone.is_empty() {
        sum.gone = work.gone.len();
        let mut text = String::from("These files were deleted since the backup before this one:\n");
        for g in &work.gone {
            text.push_str(&format!("\t{}\n", g.display()));
        }
        std::fs::write(root.join(format!("{name}.txt")), text).map_err(other)?;
    }
    if !sum.stopped {
        prune(root, plan.keep);
    }
    let _ = std::fs::write(root.join(LAST), format!("{name}\n{}\n", sum.words()));
    Ok(sum)
}

/// Copies a file under another name first: a copy that stands there is whole.
fn copy_whole(from: &Path, to: &Path, on: &mut dyn FnMut(u64) -> bool) -> crow_win32::Result<bool> {
    let err = crow_win32::fileinfo::error;
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    let mut part = to.as_os_str().to_os_string();
    part.push(PART);
    let part = PathBuf::from(part);
    let _ = std::fs::remove_file(&part); // of a backup that was cut off
    match copying::copy(from, &part, on) {
        Ok(true) => copying::rename(&part, to, false).map(|()| true),
        r => {
            let _ = std::fs::remove_file(&part);
            r
        }
    }
}

/// Deletes the oldest copies of files that have more than `keep`, and folders left empty.
/// Only ever inside `root`, only files this backup has copied there.
fn prune(root: &Path, keep: usize) {
    if keep == 0 {
        return;
    }
    let store = Store::read(root);
    for k in store.files.values() {
        let extra = k.copies.len().saturating_sub(keep);
        for c in &k.copies[..extra] {
            let path = store.path_of(&k.rel, *c);
            if delete(&path).is_ok() {
                // `remove_dir` only removes empty folders.
                let dated = root.join(&store.dates[c.date]);
                let mut dir = path.parent();
                while let Some(d) = dir.filter(|d| d.starts_with(&dated)) {
                    if std::fs::remove_dir(d).is_err() {
                        break;
                    }
                    dir = d.parent();
                }
            }
        }
    }
}

/// Deletes a file of the backup's, also a read-only one.
fn delete(path: &Path) -> std::io::Result<()> {
    if let Ok(m) = path.metadata()
        && m.permissions().readonly()
    {
        let _ = crow_win32::fileinfo::set_attributes(path, 0, 1); // FILE_ATTRIBUTE_READONLY
    }
    std::fs::remove_file(path)
}

/// When the last backup was, and how it went.
pub fn last(root: &Path) -> Option<(String, String)> {
    let t = std::fs::read_to_string(root.join(LAST)).ok()?;
    let mut lines = t.lines();
    Some((lines.next()?.to_string(), lines.next()?.to_string()))
}

// --- Restoring -------------------------------------------------------------------------------

/// Copies a file, or everything in a folder, as it was on a date, back to where it was, or
/// into a folder. A file that is there and differs stays, and gets the other one beside it.
pub fn restore(
    store: &Store,
    date: usize,
    what: &Path,
    into: Option<&Path>,
    on: &mut dyn FnMut(Step) -> bool,
) -> Summary {
    let list = store.at(date, what);
    let all = list.len();
    let total: u64 = list.iter().map(|(_, c)| c.size).sum();
    let mut sum = Summary::default();
    let mut done = 0u64;
    for (i, (rel, c)) in list.into_iter().enumerate() {
        if !on(Step::Copying(
            i,
            all,
            done,
            total,
            rel.to_string_lossy().into(),
        )) {
            sum.stopped = true;
            break;
        }
        let from = store.path_of(&rel, c);
        let to = match into {
            // With the folder's own name.
            Some(d) => rel
                .strip_prefix(what.parent().unwrap_or(Path::new("")))
                .ok()
                .map(|r| d.join(r)),
            None => outside(&rel),
        };
        done += c.size;
        let Some(mut to) = to else {
            sum.fail(&rel, "Windows can't have such a name");
            continue;
        };
        if let Ok(m) = std::fs::symlink_metadata(&to) {
            let same = m.is_file()
                && m.len() == c.size
                && m.modified().is_ok_and(|t| same_time(t, c.modified));
            if same {
                continue;
            }
            to = beside(&to, &store.dates[c.date]);
        }
        match copy_whole(&from, &to, &mut |_| true) {
            Ok(_) => {
                sum.copied += 1;
                sum.bytes += c.size;
            }
            Err(e) => sum.fail(&to, &copying::words(&e)),
        }
    }
    sum
}

/// A name that isn't taken: "letter (2026-12-10 15.30).txt".
fn beside(path: &Path, date: &str) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = match path.extension() {
        Some(e) => format!(".{}", e.to_string_lossy()),
        None => String::new(),
    };
    let mut n = 1;
    loop {
        let more = if n == 1 {
            String::new()
        } else {
            format!(" {n}")
        };
        let p = path.with_file_name(format!("{stem} ({date}{more}){ext}"));
        if std::fs::symlink_metadata(&p).is_err() {
            return p;
        }
        n += 1;
    }
}

/// Held while a backup runs.
pub fn alone() -> Option<crow_win32::process::Only> {
    crow_win32::process::Only::one("CrowShell.Backup", 0)
}

/// `--backup`: the exit code.
pub fn command() -> u32 {
    let Some(_alone) = alone() else {
        return 0; // one runs already
    };
    let plan = Plan::load();
    if plan.wrong().is_some() {
        return 2; // ERROR_FILE_NOT_FOUND: "can't find the file"
    }
    match plan.root().map(|r| run(&plan, &r, &mut |_| true)) {
        Some(Ok(_)) => 0,
        Some(Err(Trouble::Space(..))) => 112, // ERROR_DISK_FULL
        _ => 31,                              // ERROR_GEN_FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let id = std::process::id();
            let d = std::env::temp_dir().join(format!("crowshell-backup-{id}-{name}"));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(d.join("from").join("sub")).unwrap();
            std::fs::create_dir_all(d.join("to")).unwrap();
            Self(d)
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.0.join("from").join(name), text).unwrap();
        }

        fn plan(&self) -> Plan {
            Plan {
                folders: vec![self.0.join("from")],
                to: Some(self.0.join("to")),
                keep: 2,
                when: When::Click,
            }
        }

        fn root(&self) -> PathBuf {
            self.0.join("to").join(FOLDER).join("PC")
        }

        fn back_up(&self, stamp: &str) -> Summary {
            run_at(&self.plan(), &self.root(), stamp, &mut |_| true).unwrap()
        }

        fn rel(&self, name: &str) -> PathBuf {
            inside(&self.0.join("from").join(name)).unwrap()
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const ONE: &str = "2026-12-10 15.30";
    const TWO: &str = "2026-12-11 15.30";
    const THREE: &str = "2026-12-12 15.30";

    #[test]
    fn copies_what_is_new_or_changed() {
        let t = Temp::new("new");
        t.write("a.txt", "one");
        t.write("sub\\b.txt", "two");
        let s = t.back_up(ONE);
        assert_eq!((s.copied, s.failed, s.bytes), (2, 0, 6));
        // Plain files, where they were.
        let copy = t.root().join(ONE).join(t.rel("sub\\b.txt"));
        assert_eq!(std::fs::read_to_string(copy).unwrap(), "two");
        // Nothing new: nothing is copied, and no date is made for it.
        assert_eq!(t.back_up(TWO).copied, 0);
        assert!(!t.root().join(TWO).exists());
        t.write("a.txt", "one more");
        assert_eq!(t.back_up(THREE).copied, 1);
        let m = measure(&t.plan(), &Store::read(&t.root()));
        assert_eq!((m.files, m.new), (2, 0));
        assert_eq!(last(&t.root()).unwrap().0, THREE);
    }

    #[test]
    fn knows_each_date() {
        let t = Temp::new("dates");
        t.write("a.txt", "one");
        t.write("gone.txt", "x");
        t.back_up(ONE);
        t.write("a.txt", "second");
        t.write("new.txt", "new");
        std::fs::remove_file(t.0.join("from").join("gone.txt")).unwrap();
        assert_eq!(t.back_up(TWO).gone, 1);
        let s = Store::read(&t.root());
        assert_eq!(s.dates, [ONE, TWO]);
        let names = |d: usize| -> Vec<String> {
            let v = s.items(d, &t.rel(""));
            v.into_iter().map(|i| i.name).collect()
        };
        assert_eq!(names(0), ["a.txt", "gone.txt"]);
        assert_eq!(names(1), ["a.txt", "new.txt"]);
        // It came back.
        t.write("gone.txt", "x");
        t.back_up(THREE);
        assert_eq!(Store::read(&t.root()).items(2, &t.rel("")).len(), 3);
        // From the top: the drive.
        let top = s.items(0, Path::new(""));
        assert_eq!((top.len(), top[0].folder, top[0].files), (1, true, 2));
    }

    #[test]
    fn keeps_so_many_copies() {
        let t = Temp::new("keep");
        for (i, date) in [ONE, TWO, THREE].into_iter().enumerate() {
            t.write("a.txt", &"x".repeat(i + 1));
            t.back_up(date);
        }
        // Two are kept; the first folder went with its only file.
        assert!(!t.root().join(ONE).exists());
        assert!(t.root().join(TWO).exists() && t.root().join(THREE).exists());
        assert!(t.0.join("from").join("a.txt").exists());
        // What can't be read stays out of "deleted".
        let mut plan = t.plan();
        plan.folders = vec![t.0.join("not there")];
        let s = run_at(&plan, &t.root(), "2026-12-13 15.30", &mut |_| true).unwrap();
        assert_eq!((s.gone, s.failed), (0, 1));
    }

    #[test]
    fn restores_without_writing_over() {
        let t = Temp::new("restore");
        t.write("a.txt", "old");
        t.write("sub\\b.txt", "b");
        t.back_up(ONE);
        t.write("a.txt", "newer");
        std::fs::remove_dir_all(t.0.join("from").join("sub")).unwrap();
        let s = Store::read(&t.root());
        let sum = restore(&s, 0, &t.rel(""), None, &mut |_| true);
        assert_eq!((sum.copied, sum.failed), (2, 0));
        let read = |n: &str| std::fs::read_to_string(t.0.join("from").join(n)).unwrap();
        assert_eq!(read("a.txt"), "newer");
        assert_eq!(read(&format!("a ({ONE}).txt")), "old");
        assert_eq!(read("sub\\b.txt"), "b");
        // Again: what is the same is left alone.
        let sum = restore(&s, 0, &t.rel("sub"), None, &mut |_| true);
        assert_eq!(sum.copied, 0);
        // Into another folder, with the folder's name.
        let into = t.0.join("elsewhere");
        let sum = restore(&s, 0, &t.rel("sub"), Some(&into), &mut |_| true);
        assert_eq!(sum.copied, 1);
        assert!(into.join("sub").join("b.txt").exists());
    }

    #[test]
    fn stops_and_goes_on() {
        let t = Temp::new("stop");
        t.write("a.txt", "a");
        t.write("b.txt", "b");
        // At the second file.
        let s = run_at(&t.plan(), &t.root(), ONE, &mut |s| {
            !matches!(s, Step::Copying(1, ..))
        });
        let s = s.unwrap();
        assert!(s.stopped && s.copied < 2);
        assert_eq!(t.back_up(TWO).copied + s.copied, 2);
        // No half copies.
        let mut parts = 0;
        walk(&t.root(), &[], &mut |p, _| {
            parts += key(p).ends_with(PART) as usize;
            true
        });
        assert_eq!(parts, 0);
        // A backup inside what is backed up is not backed up.
        let mut plan = t.plan();
        plan.folders = vec![t.0.clone()];
        let m = measure(&plan, &Store::default());
        assert_eq!(m.files, 2);
    }

    #[test]
    fn names_and_places() {
        let p = Path::new(r"C:\Users\me\a.txt");
        assert_eq!(inside(p).unwrap(), Path::new(r"C\Users\me\a.txt"));
        assert_eq!(outside(Path::new(r"C\Users\me\a.txt")).unwrap(), p);
        let u = Path::new(r"\\nas\share\a\b.txt");
        assert_eq!(inside(u).unwrap(), Path::new(r"Network\nas\share\a\b.txt"));
        assert_eq!(outside(&inside(u).unwrap()).unwrap(), u);
        assert_eq!(outside(Path::new(r"..\x")), None);
        assert!(within(Path::new(r"c\A\b"), Path::new(r"C\a")));
        assert!(!within(Path::new(r"C\ab"), Path::new(r"C\a")));
        assert!(is_stamp(ONE) && is_stamp(&format!("{ONE} (2)")));
        assert!(!is_stamp("last backup") && !is_stamp("2026-12-10"));
        assert!(ONE < TWO && format!("{ONE} (2)").as_str() < "2026-12-10 15.31");
    }

    #[test]
    fn the_plan_is_kept() {
        let p = Plan {
            folders: vec![r"C:\a b".into(), r"D:\x = y".into()],
            to: Some(r"E:\".into()),
            keep: 0,
            when: When::Weekly,
        };
        assert_eq!(Plan::read(&p.text()), p);
        assert!(Plan::read("").folders.is_empty() && Plan::read("").wrong().is_some());
        let xml = task_xml(r"C:\a & b\s.exe", When::Weekly).unwrap();
        assert!(xml.contains(r"C:\a &amp; b\s.exe") && xml.contains("<Sunday/>"));
        assert!(xml.contains("<Arguments>--backup</Arguments>"));
        assert_eq!(task_xml("x", When::Click), None);
    }
}
