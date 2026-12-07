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
    gpu: Option<crow_win32::perf::GpuByProcess>,
    prev_sys: Option<(u64, u64)>,
    prev_at: Option<Instant>,
    pub rows: Vec<Row>,
    /// Total CPU use, percent.
    pub cpu: f32,
    pub history: VecDeque<f32>,
    pub memory: Option<procs::Memory>,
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
            gpu: crow_win32::perf::GpuByProcess::open().ok(),
            prev_sys: None,
            prev_at: None,
            rows: Vec::new(),
            cpu: 0.0,
            history: VecDeque::with_capacity(HISTORY),
            memory: None,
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
        let gpu = self.gpu.as_ref().map(|g| g.sample());

        let with_windows: HashSet<u32> = crow_win32::toplevel::enumerate()
            .into_iter()
            .filter(|h| {
                crow_win32::toplevel::eligibility(*h) == crow_win32::toplevel::Eligibility::Listed
            })
            .filter_map(|h| h.process_id())
            .collect();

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
            let mut row = Row {
                pid: e.pid,
                parent: e.parent,
                path,
                app_name,
                has_window: with_windows.contains(&e.pid),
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
        self.last_cost_ms = started.elapsed().as_secs_f32() * 1000.0;
    }

    /// The user owning `pid`, read on demand (it is not needed every second).
    pub fn user_of(&self, pid: u32) -> Option<String> {
        self.tracked.get(&pid).and_then(|t| t.proc.user())
    }
}

/// "1d 3h 12m", "3h 12m" or "12m".
pub fn uptime(ms: u64) -> String {
    let m = ms / 60_000;
    let (d, h, m) = (m / 1440, (m / 60) % 24, m % 60);
    match (d, h) {
        (0, 0) => format!("{m}m"),
        (0, _) => format!("{h}h {m}m"),
        _ => format!("{d}d {h}h {m}m"),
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

/// "0 MB/s", "1.2 MB/s", "340 KB/s".
pub fn io_rate(bps: f64) -> String {
    if bps < 1024.0 {
        "0 MB/s".into()
    } else if bps < 1_048_576.0 {
        format!("{:.0} KB/s", bps / 1024.0)
    } else {
        format!("{:.1} MB/s", bps / 1_048_576.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(uptime(5 * 60_000), "5m");
        assert_eq!(uptime((3 * 60 + 12) * 60_000), "3h 12m");
        assert_eq!(uptime((26 * 60 + 1) * 60_000), "1d 2h 1m");
        assert_eq!(bytes(812 * 1_048_576), "812 MB");
        assert_eq!(bytes(1536 * 1_048_576), "1.5 GB");
        assert_eq!(io_rate(10.0), "0 MB/s");
        assert_eq!(io_rate(2048.0), "2 KB/s");
        assert_eq!(io_rate(3.0 * 1_048_576.0), "3.0 MB/s");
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
