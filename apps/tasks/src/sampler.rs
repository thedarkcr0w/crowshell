//! Samples processes and system load once per tick (only while the window is visible).
//!
//! Each process is opened once (`procs::Proc`) and the handle is kept while the process lives,
//! so a refresh is cheap queries on open handles: no reopening of every process every second.
//! (While its handle is open a PID is not reused.) The Toolhelp snapshot, the dearest part by
//! far, is only taken when a process started or ended, or where thread counts are shown.

use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::Instant;

use crow_win32::procs::{self, Entry, Proc};

use crate::away::{self, Away};

pub const HISTORY: usize = 60;

/// What does not change while a process runs.
pub struct Info {
    /// Full executable path; `None` when access is denied.
    pub path: Option<String>,
    /// The app's display name (FileDescription), or the file name.
    pub app_name: String,
    /// Part of Windows: its program is under the Windows folder, or it cannot be read at all
    /// (protected system processes). Task Manager's "Windows processes" group.
    pub windows_part: bool,
    /// The program's publisher (CompanyName); `None` when unknown or not readable.
    pub publisher: Option<String>,
    pub name: String,
    /// The program processes are grouped by: `app:` and the path, else the file name.
    pub program: String,
    /// What the search looks in: name, display name and publisher, in lowercase.
    pub search: String,
}

impl Info {
    pub fn new(exe: &str, path: Option<String>, about: Option<(String, Option<String>)>) -> Self {
        let lower = path.as_deref().map(str::to_lowercase);
        let (app_name, publisher) =
            about.unwrap_or_else(|| (exe.trim_end_matches(".exe").to_string(), None));
        Self {
            windows_part: lower.as_ref().is_none_or(|p| {
                let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
                p.starts_with(&(root.to_lowercase() + "\\"))
            }),
            program: match &lower {
                Some(p) => format!("app:{p}"),
                None => format!("app:exe:{}", exe.to_lowercase()),
            },
            search: [exe, &app_name, publisher.as_deref().unwrap_or("")]
                .join("\n")
                .to_lowercase(),
            path,
            app_name,
            publisher,
            name: exe.to_string(),
        }
    }
}

pub struct Row {
    pub pid: u32,
    pub parent: u32,
    pub info: Rc<Info>,
    /// Owns a window that the dock would list (an "app" rather than a background process).
    pub has_window: bool,
    /// One of its windows has stopped answering messages ("Not responding").
    pub hung: bool,
    /// Efficiency mode (EcoQoS); `None` when it cannot be read.
    pub efficiency: Option<bool>,
    /// Owner ("DOMAIN\user"), read only while a page needs it; `None` when not read or denied.
    pub user: Option<String>,
    /// CPU time used since the process started, 100 ns units; `None` when denied.
    pub cpu_time: Option<u64>,
    pub threads: u32,
    /// Percent of all processors; `None` when access is denied.
    pub cpu: Option<f32>,
    /// Private bytes; `None` when access is denied.
    pub private: Option<u64>,
    pub working_set: Option<u64>,
    pub peak_working_set: Option<u64>,
    pub handles: Option<u32>,
    /// Disk and other I/O, bytes per second; `None` when access is denied.
    pub io_rate: Option<f64>,
    /// Totals since start: (read, written).
    pub io_total: Option<(u64, u64)>,
    /// GPU use, percent (busiest engine type); `None` without GPU counters.
    pub gpu: Option<f32>,
    /// Creation time (file time), 0 when unknown.
    pub created: u64,
    pub priority: Option<procs::Priority>,
}

struct Tracked {
    proc: Proc,
    cpu: u64,
    io: u64,
}

/// A program's display name and publisher.
type About = (String, Option<String>);

pub struct Sampler {
    ncpu: u32,
    /// The processes, and their PIDs as `procs::ids` gave them then.
    entries: Vec<Entry>,
    ids: Vec<u32>,
    tracked: HashMap<u32, Tracked>,
    /// PIDs that refused a limited open, so they are not retried every second.
    denied_pids: HashSet<u32>,
    infos: HashMap<u32, Rc<Info>>,
    /// By lowercase path.
    programs: HashMap<String, About>,
    /// Those on drives that may take long to answer.
    away: Away<Vec<(String, About)>>,
    /// Owners by PID.
    users: HashMap<u32, Option<String>>,
    /// Read process owners in `sample` (the Users and Details pages show them).
    pub want_users: bool,
    /// Read the thread count of each process afresh (where it is shown).
    pub want_threads: bool,
    /// GPU use by PID; `None` without GPU counters.
    pub gpu: Option<HashMap<u32, f64>>,
    prev_sys: Option<(u64, u64)>,
    prev_at: Option<Instant>,
    pub rows: Vec<Row>,
    /// Total CPU use, percent.
    pub cpu: f32,
    pub history: VecDeque<f32>,
    pub memory: Option<procs::Memory>,
    /// Commit, cache and pools; `None` when it cannot be read.
    pub performance: Option<procs::Performance>,
    pub threads: u64,
    pub handles: u64,
    pub denied: usize,
    /// Wall time spent in the last `sample`, for the footer.
    pub last_cost_ms: f32,
}

/// What programs (key, path, file name) are called, a few at a time when there are many.
fn names(programs: Vec<(String, (&str, &str))>) -> Vec<(String, About)> {
    let one = |(key, (path, exe)): &(String, (&str, &str))| {
        let (name, company) = crow_win32::process::file_names(path);
        let plain = || exe.trim_end_matches(".exe").to_string();
        (key.clone(), (name.unwrap_or_else(plain), company))
    };
    if programs.len() < 8 {
        return programs.iter().map(one).collect();
    }
    std::thread::scope(|s| {
        let parts = programs.chunks(programs.len().div_ceil(4));
        let threads: Vec<_> = parts
            .map(|part| s.spawn(move || part.iter().map(one).collect::<Vec<_>>()))
            .collect();
        let done = threads.into_iter().filter_map(|t| t.join().ok());
        done.flatten().collect()
    })
}

impl Sampler {
    pub fn new() -> Self {
        Self {
            ncpu: procs::processor_count(),
            entries: Vec::new(),
            ids: Vec::new(),
            tracked: HashMap::new(),
            denied_pids: HashSet::new(),
            infos: HashMap::new(),
            programs: HashMap::new(),
            away: Away::new(),
            users: HashMap::new(),
            want_users: false,
            want_threads: false,
            gpu: Some(HashMap::new()),
            prev_sys: None,
            prev_at: None,
            rows: Vec::new(),
            cpu: 0.0,
            history: VecDeque::with_capacity(HISTORY),
            memory: None,
            performance: None,
            threads: 0,
            handles: 0,
            denied: 0,
            last_cost_ms: 0.0,
        }
    }

    /// Brings the list of processes up to date.
    fn list(&mut self) {
        let ids = procs::ids().unwrap_or_default();
        let same = !ids.is_empty() && ids == self.ids;
        if same && !self.want_threads {
            return;
        }
        self.ids = ids;
        self.entries = procs::snapshot().unwrap_or_default();
        if same {
            return;
        }
        let live: HashSet<u32> = self.entries.iter().map(|e| e.pid).collect();
        self.tracked.retain(|p, _| live.contains(p));
        self.denied_pids.retain(|p| live.contains(p));
        self.infos.retain(|p, _| live.contains(p));
        self.users.retain(|p, _| live.contains(p));
        let mut new = Vec::new();
        for e in &self.entries {
            // System Idle Process: the idle part of the CPU card.
            if e.pid == 0 || self.tracked.contains_key(&e.pid) || self.denied_pids.contains(&e.pid)
            {
                continue;
            }
            let Some(proc) = Proc::open(e.pid) else {
                self.denied_pids.insert(e.pid);
                continue;
            };
            let path = proc.image_path();
            new.push((e, proc, path));
        }
        // What their programs are called, read from the files: at first a hundred of them.
        let mut unknown: HashMap<String, (&str, &str)> = HashMap::new();
        for (e, _, path) in &new {
            if let Some(p) = path {
                let key = p.to_lowercase();
                if !self.programs.contains_key(&key) {
                    unknown.insert(key, (p, &e.exe));
                }
            }
        }
        // Those on other PCs' drives come later: they have their file names until then.
        unknown.retain(|key, (path, exe)| {
            if !away::slow(path) {
                return true;
            }
            let (key, path, exe) = (key.clone(), path.to_string(), exe.to_string());
            let plain = exe.trim_end_matches(".exe").to_string();
            self.programs.insert(key.clone(), (plain, None));
            self.away
                .ask(None, move || names(vec![(key, (&path, &exe))]));
            false
        });
        self.programs.extend(names(unknown.into_iter().collect()));
        for (e, proc, path) in new {
            let about = path
                .as_ref()
                .and_then(|p| self.programs.get(&p.to_lowercase()).cloned());
            self.infos
                .insert(e.pid, Rc::new(Info::new(&e.exe, path, about)));
            let cpu = proc.times().map_or(0, |(_, c)| c);
            let io = proc.io().map_or(0, |(r, w, o)| r + w + o);
            self.tracked.insert(e.pid, Tracked { proc, cpu, io });
        }
    }

    /// What a program is called, for its processes that run already.
    fn learn(&mut self, key: String, about: About) {
        for i in self.infos.values_mut() {
            if i.path.as_ref().is_some_and(|p| p.to_lowercase() == key) {
                *i = Rc::new(Info::new(&i.name, i.path.clone(), Some(about.clone())));
            }
        }
        self.programs.insert(key, about);
    }

    pub fn sample(&mut self) {
        for (key, about) in self.away.take().into_iter().flatten() {
            self.learn(key, about);
        }
        let started = Instant::now();
        let elapsed_s = self
            .prev_at
            .map(|t| started.duration_since(t).as_secs_f64())
            .unwrap_or(0.0);
        self.prev_at = Some(started);
        self.list();

        let (mut with_windows, mut hung) = (HashSet::new(), HashSet::new());
        for h in crow_win32::toplevel::enumerate() {
            if crow_win32::toplevel::eligibility(h) != crow_win32::toplevel::Eligibility::Listed {
                continue;
            }
            if let Some(pid) = h.process_id() {
                with_windows.insert(pid);
                if h.is_hung() {
                    hung.insert(pid);
                }
            }
        }

        let mut rows = std::mem::take(&mut self.rows);
        rows.clear();
        let (mut handles, mut denied) = (0u64, 0usize);
        for e in &self.entries {
            if e.pid == 0 {
                continue;
            }
            let info = self
                .infos
                .entry(e.pid)
                .or_insert_with(|| Rc::new(Info::new(&e.exe, None, None)))
                .clone();
            let mut row = Row {
                pid: e.pid,
                parent: e.parent,
                info,
                has_window: with_windows.contains(&e.pid),
                hung: hung.contains(&e.pid),
                efficiency: None,
                user: None,
                cpu_time: None,
                threads: e.threads,
                cpu: None,
                private: None,
                working_set: None,
                peak_working_set: None,
                handles: None,
                io_rate: None,
                io_total: None,
                gpu: self
                    .gpu
                    .as_ref()
                    .map(|g| g.get(&e.pid).copied().unwrap_or(0.0) as f32),
                created: 0,
                priority: None,
            };
            match self.tracked.get_mut(&e.pid) {
                Some(t) => {
                    let (_, cpu) = t.proc.times().unwrap_or((0, t.cpu));
                    let io = t.proc.io();
                    let io_sum = io.map_or(t.io, |(r, w, o)| r + w + o);
                    if elapsed_s > 0.0 {
                        let used = cpu.saturating_sub(t.cpu) as f64 / 1e7;
                        row.cpu = Some(
                            (used / (elapsed_s * self.ncpu as f64) * 100.0).clamp(0.0, 100.0)
                                as f32,
                        );
                        row.io_rate = Some(io_sum.saturating_sub(t.io) as f64 / elapsed_s);
                    } else {
                        row.cpu = Some(0.0);
                        row.io_rate = Some(0.0);
                    }
                    t.cpu = cpu;
                    t.io = io_sum;
                    if let Some((p, w, pk)) = t.proc.memory() {
                        row.private = Some(p);
                        row.working_set = Some(w);
                        row.peak_working_set = Some(pk);
                    }
                    row.handles = t.proc.handle_count();
                    handles += row.handles.unwrap_or(0) as u64;
                    row.io_total = io.map(|(r, w, _)| (r, w));
                    row.created = t.proc.created;
                    row.priority = t.proc.priority();
                    row.efficiency = t.proc.efficiency();
                    row.cpu_time = Some(cpu);
                    if self.want_users {
                        row.user = self
                            .users
                            .entry(e.pid)
                            .or_insert_with(|| t.proc.user())
                            .clone();
                    }
                }
                None => denied += 1,
            }
            rows.push(row);
        }
        self.rows = rows;
        self.handles = handles;
        self.denied = denied;

        if let Some((idle, busy)) = procs::system_times() {
            if let Some((pi, pb)) = self.prev_sys {
                let di = idle.saturating_sub(pi) as f64;
                let db = busy.saturating_sub(pb) as f64;
                if di + db > 0.0 {
                    self.cpu = (db / (di + db) * 100.0) as f32;
                }
            }
            self.prev_sys = Some((idle, busy));
        }
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(self.cpu);
        self.memory = procs::memory();
        self.performance = procs::performance();
        self.threads = match self.performance {
            Some(p) => p.threads as u64,
            None => self.entries.iter().map(|e| e.threads as u64).sum(),
        };
        self.last_cost_ms = started.elapsed().as_secs_f32() * 1000.0;
    }

    /// The user owning `pid`, read on demand (it is not needed every second).
    pub fn user_of(&self, pid: u32) -> Option<String> {
        self.tracked.get(&pid).and_then(|t| t.proc.user())
    }
}

/// "812 MB", "1.4 GB".
pub fn bytes(b: u64) -> String {
    let mb = b as f64 / 1_048_576.0;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(bytes(812 * 1_048_576), "812 MB");
        assert_eq!(bytes(1536 * 1_048_576), "1.5 GB");
    }

    #[test]
    fn names_that_come_late_are_taken() {
        let mut s = Sampler::new();
        let path = r"\\Server\Share\Game.exe";
        let new = |p: Option<String>| Rc::new(Info::new("Game.exe", p, None));
        s.infos.insert(8, new(Some(path.into())));
        s.infos.insert(12, new(None));
        s.learn(path.to_lowercase(), ("The Game".into(), Some("Us".into())));
        assert_eq!(s.infos[&8].app_name, "The Game");
        assert_eq!(s.infos[&8].publisher.as_deref(), Some("Us"));
        assert_eq!(s.infos[&12].app_name, "Game");
    }

    #[test]
    fn two_samples_give_cpu_numbers() {
        let mut s = Sampler::new();
        s.sample();
        std::thread::sleep(std::time::Duration::from_millis(50));
        s.sample();
        assert!(!s.rows.is_empty());
        assert!(
            s.rows
                .iter()
                .any(|r| r.cpu.is_some() && r.handles.is_some())
        );
        assert!((0.0..=100.0).contains(&s.cpu));
    }
}
