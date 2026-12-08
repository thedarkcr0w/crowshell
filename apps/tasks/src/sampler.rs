//! Samples processes and system load once per tick (only while the window is visible).
//!
//! Each process is opened once (`procs::Proc`) and the handle is kept while the process lives,
//! so a refresh is one Toolhelp snapshot plus cheap queries on open handles: no reopening of
//! every process every second. A reused PID is detected by its creation time.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use crow_win32::procs::{self, Proc};

pub const HISTORY: usize = 60;

pub struct Row {
    pub pid: u32,
    pub parent: u32,
    /// Full executable path; `None` when access is denied.
    pub path: Option<String>,
    /// The app's display name (FileDescription), or the file name.
    pub app_name: String,
    /// Owns a window that the dock would list (an "app" rather than a background process).
    pub has_window: bool,
    /// One of its windows has stopped answering messages ("Not responding").
    pub hung: bool,
    /// Part of Windows: its program is under the Windows folder, or it cannot be read at all
    /// (protected system processes). Task Manager's "Windows processes" group.
    pub windows_part: bool,
    /// The program's publisher (CompanyName); `None` when unknown or not readable.
    pub publisher: Option<String>,
    /// Efficiency mode (EcoQoS); `None` when it cannot be read.
    pub efficiency: Option<bool>,
    /// Owner ("DOMAIN\user"), read only while a page needs it; `None` when not read or denied.
    pub user: Option<String>,
    /// CPU time used since the process started, 100 ns units; `None` when denied.
    pub cpu_time: Option<u64>,
    pub name: Vec<u16>,
    pub name_lower: String,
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

pub struct Sampler {
    ncpu: u32,
    tracked: HashMap<u32, Tracked>,
    /// PIDs that refused a limited open, so they are not retried every second.
    denied_pids: HashSet<u32>,
    paths: HashMap<u32, Option<String>>,
    names: HashMap<String, String>,
    companies: HashMap<String, Option<String>>,
    /// Owners by PID with the creation time they were read for.
    users: HashMap<u32, (u64, Option<String>)>,
    /// Read process owners in `sample` (the Users and Details pages show them).
    pub want_users: bool,
    windows_dir: String,
    gpu: Option<crow_win32::perf::GpuByProcess>,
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

impl Sampler {
    pub fn new() -> Self {
        Self {
            ncpu: procs::processor_count(),
            tracked: HashMap::new(),
            denied_pids: HashSet::new(),
            paths: HashMap::new(),
            names: HashMap::new(),
            companies: HashMap::new(),
            users: HashMap::new(),
            want_users: false,
            windows_dir: std::env::var("SystemRoot")
                .unwrap_or_else(|_| r"C:\Windows".into())
                .to_lowercase()
                + "\\",
            gpu: crow_win32::perf::GpuByProcess::open().ok(),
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

    pub fn sample(&mut self) {
        let started = Instant::now();
        let elapsed_s = self
            .prev_at
            .map(|t| started.duration_since(t).as_secs_f64())
            .unwrap_or(0.0);
        self.prev_at = Some(started);

        let entries = procs::snapshot().unwrap_or_default();
        let live: HashSet<u32> = entries.iter().map(|e| e.pid).collect();
        self.tracked.retain(|p, _| live.contains(p));
        self.denied_pids.retain(|p| live.contains(p));
        self.paths.retain(|p, _| live.contains(p));
        self.users.retain(|p, _| live.contains(p));
        let gpu = self.gpu.as_ref().map(|g| g.sample());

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

        let mut rows = Vec::with_capacity(entries.len());
        let (mut threads, mut handles, mut denied) = (0u64, 0u64, 0usize);
        for e in entries {
            if e.pid == 0 {
                continue; // System Idle Process: the idle part of the CPU card
            }
            threads += e.threads as u64;
            if !self.tracked.contains_key(&e.pid) && !self.denied_pids.contains(&e.pid) {
                match Proc::open(e.pid) {
                    Some(p) => {
                        let (cpu, io) = (
                            p.times().map_or(0, |(_, c)| c),
                            p.io().map_or(0, |(r, w, o)| r + w + o),
                        );
                        self.tracked.insert(e.pid, Tracked { proc: p, cpu, io });
                    }
                    None => {
                        self.denied_pids.insert(e.pid);
                    }
                }
            }
            let path = self
                .paths
                .entry(e.pid)
                .or_insert_with(|| crow_win32::process::image_path(e.pid).ok())
                .clone();
            let app_name = match &path {
                Some(p) => self
                    .names
                    .entry(p.to_lowercase())
                    .or_insert_with(|| {
                        crow_win32::process::file_description(p)
                            .unwrap_or_else(|| e.exe.trim_end_matches(".exe").to_string())
                    })
                    .clone(),
                None => e.exe.trim_end_matches(".exe").to_string(),
            };
            let publisher = path.as_ref().and_then(|p| {
                self.companies
                    .entry(p.to_lowercase())
                    .or_insert_with(|| crow_win32::process::file_company(p))
                    .clone()
            });
            let windows_part = path
                .as_ref()
                .is_none_or(|p| p.to_lowercase().starts_with(&self.windows_dir));
            let mut row = Row {
                pid: e.pid,
                parent: e.parent,
                path,
                app_name,
                has_window: with_windows.contains(&e.pid),
                hung: hung.contains(&e.pid),
                windows_part,
                publisher,
                efficiency: None,
                user: None,
                cpu_time: None,
                name_lower: e.exe.to_lowercase(),
                name: e.exe.encode_utf16().collect(),
                threads: e.threads,
                cpu: None,
                private: None,
                working_set: None,
                peak_working_set: None,
                handles: None,
                io_rate: None,
                io_total: None,
                gpu: gpu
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
                        let created = t.proc.created;
                        let u = self
                            .users
                            .entry(e.pid)
                            .or_insert_with(|| (created, t.proc.user()));
                        if u.0 != created {
                            *u = (created, t.proc.user());
                        }
                        row.user = u.1.clone();
                    }
                }
                None => denied += 1,
            }
            rows.push(row);
        }
        self.rows = rows;
        self.threads = threads;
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
