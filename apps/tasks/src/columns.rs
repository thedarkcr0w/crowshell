//! The Details page's columns: which ones show is chosen with a right-click on the header and
//! remembered (`tasks.details_columns`). Columns the sampler does not already read
//! ([`Extra`]) are read here, and only while one of them shows.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crow_render::Color;
use crow_theme::{AMBER, FAINT, MUTED, TEXT};
use crow_ui::menu::Entry;
use crow_win32::hw::{pdh, proc, wmi};

use crate::list::{Col, col, mem};
use crate::sampler::Row;
use crate::view::{Item, Line, Page, Sort};
use crate::{Model, sensors};

/// A column beyond what every sample reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Extra {
    Priority,
    WorkingSet,
    PeakWorkingSet,
    GpuMemory,
    IoOps,
    PageFaults,
    Gdi,
    UserObjects,
    Elevated,
    Arch,
    CommandLine,
    Path,
    Parent,
    Package,
    Affinity,
    Session,
}

impl Extra {
    /// Sorted largest first on the first click.
    pub fn numeric(self) -> bool {
        use Extra::*;
        matches!(
            self,
            WorkingSet | PeakWorkingSet | GpuMemory | IoOps | PageFaults | Gdi | UserObjects
        )
    }
}

/// Every column of Details besides the name: its name in settings.ini, the menu it is in,
/// and how it shows.
fn all() -> Vec<(&'static str, usize, Col)> {
    use Extra::*;
    let c = |id, menu, sort, title, width, heat, right| {
        (id, menu, col(sort, title, width, 0, heat, right))
    };
    let x = Sort::Extra;
    vec![
        c("pid", 0, Sort::Pid, "PID", 72.0, false, true),
        c("status", 0, Sort::Status, "Status", 130.0, false, false),
        c("user", 0, Sort::User, "User name", 140.0, false, false),
        c("cpu", 1, Sort::Cpu, "CPU", 66.0, true, true),
        c(
            "memory",
            1,
            Sort::Memory,
            "Memory (private)",
            128.0,
            true,
            true,
        ),
        c("threads", 1, Sort::Threads, "Threads", 72.0, false, true),
        c("handles", 1, Sort::Handles, "Handles", 80.0, false, true),
        c("gpu", 2, Sort::Gpu, "GPU", 62.0, true, true),
        c("cpu_time", 1, Sort::CpuTime, "CPU time", 88.0, false, true),
        c("priority", 1, x(Priority), "Priority", 104.0, false, false),
        c("affinity", 1, x(Affinity), "Affinity", 92.0, false, false),
        c(
            "working_set",
            1,
            x(WorkingSet),
            "Working set",
            104.0,
            false,
            true,
        ),
        c(
            "peak_set",
            1,
            x(PeakWorkingSet),
            "Peak working set",
            124.0,
            false,
            true,
        ),
        c(
            "faults",
            1,
            x(PageFaults),
            "Page faults/s",
            104.0,
            false,
            true,
        ),
        c(
            "gpu_memory",
            2,
            x(GpuMemory),
            "GPU memory",
            104.0,
            false,
            true,
        ),
        c("disk", 2, Sort::Disk, "Disk", 92.0, true, true),
        c("io", 2, x(IoOps), "I/O per second", 112.0, false, true),
        c("read", 2, Sort::DiskRead, "Disk read", 92.0, false, true),
        c(
            "written",
            2,
            Sort::DiskWritten,
            "Disk written",
            100.0,
            false,
            true,
        ),
        c("gdi", 2, x(Gdi), "GDI objects", 92.0, false, true),
        c(
            "user_objects",
            2,
            x(UserObjects),
            "USER objects",
            100.0,
            false,
            true,
        ),
        c("elevated", 0, x(Elevated), "Elevated", 80.0, false, false),
        c("arch", 0, x(Arch), "Architecture", 96.0, false, false),
        c("session", 0, x(Session), "Session", 70.0, false, true),
        c("started", 0, Sort::Started, "Started", 150.0, false, true),
        c("parent", 0, x(Parent), "Started by", 170.0, false, false),
        c("package", 0, x(Package), "Package", 240.0, false, false),
        c(
            "publisher",
            0,
            Sort::Publisher,
            "Publisher",
            180.0,
            false,
            false,
        ),
        c(
            "description",
            0,
            Sort::Description,
            "Description",
            220.0,
            false,
            false,
        ),
        c("path", 0, x(Path), "Path", 320.0, false, false),
        c(
            "command_line",
            0,
            x(CommandLine),
            "Command line",
            420.0,
            false,
            false,
        ),
    ]
}

/// What shows until the user chooses.
const USUAL: &str = "pid,status,user,cpu,memory,threads,handles,gpu,description";

const MENUS: [(&str, char); 3] = [
    ("Process", '\u{E7C4}'),
    ("Processor and memory", '\u{E950}'),
    ("Graphics, disk and windows", '\u{EDA2}'),
];

/// Menu ids of the columns start here; the last one puts the usual columns back.
pub const MENU_FIRST: usize = 1000;
const MENU_RESET: usize = 1999;

/// What is read of one process while a column needs it.
struct Read {
    created: u64,
    query: proc::Query,
    fixed: proc::Fixed,
    counts: proc::Counts,
    affinity: Option<usize>,
    io: Option<f64>,
    faults: Option<f64>,
}

/// WMI's answer: every process's command line.
type Lines = Vec<(u32, Option<String>)>;

#[derive(Default)]
pub struct State {
    per: HashMap<u32, Read>,
    at: Option<Instant>,
    gpu: Option<(pdh::Query, pdh::Counter)>,
    gpu_memory: HashMap<u32, f64>,
    /// Command lines with the creation time of the process they were read for; `None` when
    /// Windows keeps it from us.
    lines: HashMap<u32, (u64, Option<String>)>,
    asked: Option<(Instant, Receiver<Lines>)>,
    /// Columns scrolled off to the left.
    pub first: usize,
}

/// "0-7", "0, 2-3", "all".
fn affinity_text(mask: usize, processors: u32) -> String {
    let set = |i: u32| i < usize::BITS && mask >> i & 1 == 1;
    if processors <= usize::BITS && (0..processors).all(set) {
        return "all".into();
    }
    let mut parts = Vec::new();
    let mut i = 0;
    while i < usize::BITS {
        if set(i) {
            let from = i;
            while set(i + 1) {
                i += 1;
            }
            parts.push(if from == i {
                from.to_string()
            } else {
                format!("{from}-{i}")
            });
        }
        i += 1;
    }
    parts.join(", ")
}

/// A package's name without its version and publisher: "Microsoft.WindowsTerminal".
fn package_name(full: &str) -> &str {
    full.split('_').next().unwrap_or(full)
}

impl State {
    fn read(&mut self, rows: &[Row], cols: &[Extra]) {
        use Extra::*;
        let has = |e: &[Extra]| e.iter().any(|x| cols.contains(x));
        let secs = self
            .at
            .map_or(0.0, |t| t.elapsed().as_secs_f64())
            .max(0.001);
        let first = self.at.is_none();
        self.at = Some(Instant::now());
        if has(&[
            IoOps,
            PageFaults,
            Gdi,
            UserObjects,
            Elevated,
            Arch,
            Package,
            Affinity,
            Session,
        ]) {
            let live: HashMap<u32, u64> = rows.iter().map(|r| (r.pid, r.created)).collect();
            self.per.retain(|p, r| live.get(p) == Some(&r.created));
            for r in rows {
                if r.created == 0 {
                    continue; // not readable: its cells say so
                }
                let Some(p) = self.per.get_mut(&r.pid) else {
                    if let Some(query) = proc::Query::open(r.pid) {
                        self.per.insert(
                            r.pid,
                            Read {
                                created: r.created,
                                fixed: query.fixed(r.pid),
                                counts: query.counts(),
                                affinity: query.affinity(),
                                io: None,
                                faults: None,
                                query,
                            },
                        );
                    }
                    continue;
                };
                let now = p.query.counts();
                let old = std::mem::replace(&mut p.counts, now);
                if !first {
                    p.io = now
                        .io_ops
                        .zip(old.io_ops)
                        .map(|(a, b)| a.saturating_sub(b) as f64 / secs);
                    p.faults = now
                        .page_faults
                        .zip(old.page_faults)
                        .map(|(a, b)| a.wrapping_sub(b) as f64 / secs);
                }
                if has(&[Affinity]) {
                    p.affinity = p.query.affinity();
                }
            }
        } else {
            self.per.clear();
        }
        if has(&[GpuMemory]) {
            if self.gpu.is_none()
                && let Some(q) = pdh::Query::open()
                && let Some(c) = q.add(r"\GPU Process Memory(*)\Dedicated Usage")
            {
                self.gpu = Some((q, c));
            }
            self.gpu_memory.clear();
            if let Some((q, c)) = &self.gpu {
                q.collect();
                for (n, v) in q.array(*c) {
                    if let Some(pid) = n
                        .strip_prefix("pid_")
                        .and_then(|r| r.split('_').next())
                        .and_then(|p| p.parse().ok())
                    {
                        *self.gpu_memory.entry(pid).or_default() += v;
                    }
                }
            }
        } else {
            self.gpu = None;
        }
    }

    /// Asks WMI for command lines when a process has none yet, at most every five seconds,
    /// on a thread: it takes a tenth of a second and more.
    fn ask_lines(&mut self, rows: &[Row], notify: Option<crow_win32::Win>) {
        let known = |r: &Row| self.lines.get(&r.pid).is_some_and(|l| l.0 == r.created);
        if rows.iter().all(known)
            || self
                .asked
                .as_ref()
                .is_some_and(|(t, _)| t.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        let (tx, rx) = channel();
        let started = std::thread::Builder::new()
            .name("command-lines".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta().ok();
                let lines = wmi::Wmi::connect(r"root\cimv2")
                    .and_then(|w| {
                        w.query(
                            "SELECT ProcessId, CommandLine FROM Win32_Process",
                            &["ProcessId", "CommandLine"],
                        )
                    })
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|r| Some((r[0].number()? as u32, r[1].text().map(str::to_string))))
                    .collect();
                if tx.send(lines).is_ok()
                    && let Some(w) = notify
                {
                    w.post(sensors::READY, 2, 0);
                }
            });
        if started.is_ok() {
            self.asked = Some((Instant::now(), rx));
        }
    }

    /// Takes the command lines that came.
    fn take_lines(&mut self, rows: &[Row]) {
        let Some((_, rx)) = &self.asked else { return };
        let Ok(lines) = rx.try_recv() else { return };
        let created: HashMap<u32, u64> = rows.iter().map(|r| (r.pid, r.created)).collect();
        // A process that has ended since is in neither; one WMI left out is not readable.
        let mut got: HashMap<u32, Option<String>> = lines.into_iter().collect();
        self.lines = created
            .into_iter()
            .map(|(pid, c)| (pid, (c, got.remove(&pid).flatten())))
            .collect();
    }
}

/// What a column of Details is called in the settings, and the other way around.
pub fn id_of(s: Sort) -> Option<&'static str> {
    all().into_iter().find(|c| c.2.sort == s).map(|c| c.0)
}

pub fn from_id(id: &str) -> Option<Sort> {
    all().into_iter().find(|c| c.0 == id).map(|c| c.2.sort)
}

/// A cell that sorts: a number or words.
enum Key {
    Number(f64),
    Text(String),
}

impl Model {
    /// The columns that show on Details, in their own order.
    fn chosen_columns(&self) -> Vec<&str> {
        let s = self.settings.tasks_details_columns.as_str();
        let s = if s.trim().is_empty() { USUAL } else { s };
        s.split(',').map(str::trim).collect()
    }

    /// The user has chosen columns (else Details shows the usual ones).
    pub fn columns_chosen(&self) -> bool {
        !self.settings.tasks_details_columns.trim().is_empty()
    }

    /// The columns of Details now, scrolled.
    pub fn details_columns(&self) -> Vec<Col> {
        let on = self.chosen_columns();
        // Those the user has had for longest keep their place.
        let mut v: Vec<(usize, Col)> = all()
            .into_iter()
            .filter_map(|(id, _, c)| Some((on.iter().position(|o| *o == id)?, c)))
            .collect();
        v.sort_by_key(|(i, _)| *i);
        let skip = self.extras.first.min(v.len().saturating_sub(1));
        v.into_iter().skip(skip).map(|(_, c)| c).collect()
    }

    /// Scrolls the columns by whole ones; whether that changed anything.
    pub fn scroll_columns(&mut self, by: isize) -> bool {
        if self.page != Page::Details || !self.columns_chosen() {
            return false;
        }
        let most = self.chosen_columns().len().saturating_sub(1);
        let to = (self.extras.first as isize + by).clamp(0, most as isize) as usize;
        std::mem::replace(&mut self.extras.first, to) != to
    }

    /// What the footer says about columns: how many are out of sight, or how to choose them.
    pub fn columns_note(&self, size: (f32, f32)) -> String {
        let shown = self.columns(size).1.len();
        match self.chosen_columns().len().saturating_sub(shown) {
            n if n > 0 && self.columns_chosen() => {
                format!(
                    " · {n} more column{}: turn the wheel with Shift held",
                    if n == 1 { "" } else { "s" }
                )
            }
            _ => " · right-click a column's title to choose columns".into(),
        }
    }

    /// Reads what the extra columns show. Part of every sample.
    pub fn sample_extras(&mut self) {
        let on = self.chosen_columns();
        let extras: Vec<Extra> = if self.page == Page::Details {
            all()
                .into_iter()
                .filter(|(id, _, _)| on.contains(id))
                .filter_map(|(_, _, c)| match c.sort {
                    Sort::Extra(e) => Some(e),
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        };
        if extras.is_empty() {
            self.extras = State {
                first: self.extras.first,
                ..State::default()
            };
            return;
        }
        self.extras.read(&self.sampler.rows, &extras);
        if extras.contains(&Extra::CommandLine) {
            self.extras.take_lines(&self.sampler.rows);
            self.extras.ask_lines(&self.sampler.rows, self.win);
        }
    }

    /// Command lines came in between two samples.
    pub fn take_command_lines(&mut self) {
        self.extras.take_lines(&self.sampler.rows);
    }

    /// Sorts Details by an extra column (the flat list; a tree keeps its shape).
    pub fn sort_by_extra(&mut self) {
        let Sort::Extra(e) = self.sort else { return };
        if self.page != Page::Details || (self.tree && self.query.trim().is_empty()) {
            return;
        }
        let mut lines = std::mem::take(&mut self.lines);
        let key = |l: &Line| match l {
            Line::Item(i) => self.extra_key(i, e),
            Line::Header(_) => Key::Text(String::new()),
        };
        let mut keyed: Vec<(Key, Line)> = lines.drain(..).map(|l| (key(&l), l)).collect();
        keyed.sort_by(|a, b| {
            let o = match (&a.0, &b.0) {
                (Key::Number(x), Key::Number(y)) => x.total_cmp(y),
                (Key::Text(x), Key::Text(y)) => x.cmp(y),
                _ => std::cmp::Ordering::Equal,
            };
            if self.descending { o.reverse() } else { o }
        });
        self.lines = keyed.into_iter().map(|(_, l)| l).collect();
    }

    fn row_of(&self, item: &Item) -> Option<&Row> {
        let pid = *item.pids.first()?;
        self.sampler.rows.iter().find(|r| r.pid == pid)
    }

    fn extra_key(&self, item: &Item, e: Extra) -> Key {
        let n = |v: Option<f64>| Key::Number(v.unwrap_or(-1.0));
        let r = self.row_of(item);
        let p = item.pids.first().and_then(|p| self.extras.per.get(p));
        match e {
            Extra::WorkingSet => n(r.and_then(|r| r.working_set).map(|v| v as f64)),
            Extra::PeakWorkingSet => n(r.and_then(|r| r.peak_working_set).map(|v| v as f64)),
            Extra::GpuMemory => n(item
                .pids
                .first()
                .and_then(|p| self.extras.gpu_memory.get(p))
                .copied()),
            Extra::IoOps => n(p.and_then(|p| p.io)),
            Extra::PageFaults => n(p.and_then(|p| p.faults)),
            Extra::Gdi => n(p.and_then(|p| p.counts.gdi).map(f64::from)),
            Extra::UserObjects => n(p.and_then(|p| p.counts.user).map(f64::from)),
            Extra::Session => n(p.and_then(|p| p.fixed.session).map(f64::from)),
            Extra::Priority => n(r.and_then(|r| r.priority).map(|p| {
                crate::procs::Priority::SETTABLE
                    .iter()
                    .position(|s| *s == p)
                    .map_or(9.0, |i| i as f64)
            })),
            _ => Key::Text(self.extra_cell(item, e).0.to_lowercase()),
        }
    }

    /// The text and color of an extra column's cell.
    pub fn extra_cell(&self, item: &Item, e: Extra) -> (String, Color) {
        let denied = || ("denied".to_string(), FAINT);
        let wait = || ("…".to_string(), FAINT);
        let plain = |t: String| (t, TEXT);
        let pid = item.pids.first().copied().unwrap_or(0);
        let row = self.row_of(item);
        let p = self.extras.per.get(&pid);
        let rate = |v: Option<f64>| match (p, v) {
            (None, _) => denied(),
            (_, None) => wait(),
            (_, Some(v)) => plain(crate::chrome::fmt_int(v.round() as u64)),
        };
        match e {
            Extra::Priority => match row.and_then(|r| r.priority) {
                Some(p) => plain(p.label().into()),
                None => denied(),
            },
            Extra::WorkingSet => row
                .and_then(|r| r.working_set)
                .map_or_else(denied, |v| plain(mem(v))),
            Extra::PeakWorkingSet => row
                .and_then(|r| r.peak_working_set)
                .map_or_else(denied, |v| plain(mem(v))),
            Extra::GpuMemory => match self.extras.gpu_memory.get(&pid) {
                Some(v) if *v >= 1.0 => plain(mem(*v as u64)),
                _ => (String::new(), FAINT),
            },
            Extra::IoOps => rate(p.and_then(|p| p.io)),
            Extra::PageFaults => rate(p.and_then(|p| p.faults)),
            Extra::Gdi => rate(p.and_then(|p| p.counts.gdi).map(f64::from)),
            Extra::UserObjects => rate(p.and_then(|p| p.counts.user).map(f64::from)),
            Extra::Session => rate(p.and_then(|p| p.fixed.session).map(f64::from)),
            Extra::Elevated => match p.and_then(|p| p.fixed.elevated) {
                Some(true) => ("Yes".into(), AMBER),
                Some(false) => ("No".into(), MUTED),
                None => denied(),
            },
            Extra::Arch => match p.and_then(|p| p.fixed.arch) {
                Some(a) => plain(a.into()),
                None => denied(),
            },
            Extra::Affinity => match p.and_then(|p| p.affinity) {
                Some(a) => plain(affinity_text(a, crow_win32::procs::processor_count())),
                None => denied(),
            },
            Extra::Package => match p {
                Some(p) => (
                    p.fixed
                        .package
                        .as_deref()
                        .map(package_name)
                        .unwrap_or_default()
                        .to_string(),
                    MUTED,
                ),
                None => denied(),
            },
            Extra::Path => match row.and_then(|r| r.info.path.clone()) {
                Some(t) => (t, MUTED),
                None => denied(),
            },
            Extra::Parent => match row {
                Some(r) => {
                    // A process older than its child: else the number was used again.
                    let parent =
                        self.sampler.rows.iter().find(|x| {
                            x.pid == r.parent && (x.created == 0 || x.created <= r.created)
                        });
                    match parent {
                        Some(x) => (format!("{} ({})", x.info.name, x.pid), MUTED),
                        None => (format!("ended ({})", r.parent), FAINT),
                    }
                }
                None => denied(),
            },
            Extra::CommandLine => match self.extras.lines.get(&pid) {
                Some((c, Some(t))) if row.is_some_and(|r| r.created == *c) => (t.clone(), MUTED),
                Some((c, None)) if row.is_some_and(|r| r.created == *c) => denied(),
                _ => wait(),
            },
        }
    }

    /// The header's menu: every column, those that show checked.
    pub fn column_menu(&self) -> Vec<Entry> {
        let on = self.chosen_columns();
        let mut out = vec![Entry::Header("Columns".into())];
        for (m, (title, glyph)) in MENUS.iter().enumerate() {
            let entries = all()
                .iter()
                .enumerate()
                .filter(|(_, (_, menu, _))| *menu == m)
                .map(|(i, (id, _, c))| Entry::Rich {
                    id: MENU_FIRST + i,
                    glyph: ' ',
                    picture: None,
                    label: c.title.into(),
                    checked: on.contains(id),
                    enabled: true,
                })
                .collect();
            out.push(Entry::Sub {
                glyph: *glyph,
                picture: None,
                label: (*title).into(),
                entries,
            });
        }
        out.push(Entry::Separator);
        out.push(Entry::Item {
            id: MENU_RESET,
            glyph: '\u{E72C}',
            label: "Usual columns".into(),
            danger: false,
        });
        out
    }

    /// A pick from the header's menu: shows or hides a column, and remembers it.
    pub fn pick_column(&mut self, id: usize) {
        let mut on: Vec<String> = self
            .chosen_columns()
            .into_iter()
            .map(str::to_string)
            .collect();
        if id == MENU_RESET {
            on.clear();
        } else {
            let list = all();
            let Some((name, _, c)) = list.get(id - MENU_FIRST) else {
                return;
            };
            match on.iter().position(|o| o == name) {
                Some(i) if on.len() > 1 => {
                    on.remove(i);
                    if self.sort == c.sort {
                        (self.sort, self.descending) = (Sort::Name, false);
                    }
                }
                Some(_) => return,
                None => on.push(name.to_string()),
            }
        }
        self.extras.first = 0;
        // Read again first: another CrowShell program may have saved since.
        let mut s = crow_config::Settings::load();
        s.tasks_details_columns = on.join(",");
        self.status = s.save().err().map(|e| format!("Can't save settings: {e}"));
        self.settings = s;
        if self.sort == Sort::Name {
            self.keep_order();
        }
        self.sample();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_usual_columns_exist_and_names_are_unique() {
        let ids: Vec<&str> = all().iter().map(|c| c.0).collect();
        for u in USUAL.split(',') {
            assert!(ids.contains(&u), "{u}");
        }
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
        assert!(all().iter().all(|c| c.1 < MENUS.len()));
        assert!(MENU_FIRST + ids.len() < MENU_RESET);
    }

    #[test]
    fn reads_every_extra_of_every_process() {
        use Extra::*;
        let mut s = crate::sampler::Sampler::new();
        s.sample();
        let every = [GpuMemory, IoOps, PageFaults, Gdi, Affinity];
        let mut x = State::default();
        x.read(&s.rows, &every);
        std::thread::sleep(Duration::from_millis(20));
        let t = Instant::now();
        x.read(&s.rows, &every);
        eprintln!(
            "extra columns of {} processes: {:.1} ms",
            s.rows.len(),
            t.elapsed().as_secs_f64() * 1000.0
        );
        let me = x.per.get(&std::process::id()).unwrap();
        assert!(me.io.is_some() && me.faults.is_some());
    }

    #[test]
    fn affinities_read_as_ranges() {
        assert_eq!(affinity_text(0xFFFF, 16), "all");
        assert_eq!(affinity_text(0x00FF, 16), "0-7");
        assert_eq!(affinity_text(0b1101, 16), "0, 2-3");
        assert_eq!(package_name("A.B_1.2.3_x64__abc"), "A.B");
    }
}
