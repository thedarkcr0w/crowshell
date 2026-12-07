//! Samples processes and system load once per tick (only while the window is visible).

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use crow_win32::procs;

pub const HISTORY: usize = 60;

pub struct Row {
    pub pid: u32,
    /// Full executable path; `None` when access is denied.
    pub path: Option<String>,
    /// The app's display name (FileDescription), or the file name.
    pub app_name: String,
    /// Owns a window that the dock would list (an "app" rather than a background process).
    pub has_window: bool,
    pub name: Vec<u16>,
    pub name_lower: String,
    /// Percent of all processors; `None` when access is denied.
    pub cpu: Option<f32>,
    /// Private bytes; `None` when access is denied.
    pub private: Option<u64>,
}

pub struct Sampler {
    ncpu: u32,
    paths: HashMap<u32, Option<String>>,
    names: HashMap<String, String>,
    prev_cpu: HashMap<u32, u64>,
    prev_sys: Option<(u64, u64)>,
    prev_at: Option<Instant>,
    pub rows: Vec<Row>,
    /// Total CPU use, percent.
    pub cpu: f32,
    pub history: VecDeque<f32>,
    pub memory: Option<procs::Memory>,
    pub threads: u64,
    pub denied: usize,
}

impl Sampler {
    pub fn new() -> Self {
        Self {
            ncpu: procs::processor_count(),
            paths: HashMap::new(),
            names: HashMap::new(),
            prev_cpu: HashMap::new(),
            prev_sys: None,
            prev_at: None,
            rows: Vec::new(),
            cpu: 0.0,
            history: VecDeque::with_capacity(HISTORY),
            memory: None,
            threads: 0,
            denied: 0,
        }
    }

    pub fn sample(&mut self) {
        let now = Instant::now();
        let elapsed_100ns = self
            .prev_at
            .map(|t| now.duration_since(t).as_secs_f64() * 1e7)
            .unwrap_or(0.0);
        self.prev_at = Some(now);

        let entries = procs::snapshot().unwrap_or_default();
        let live: std::collections::HashSet<u32> = entries.iter().map(|e| e.pid).collect();
        self.paths.retain(|p, _| live.contains(p));
        // Processes that own a window the dock would list.
        let with_windows: std::collections::HashSet<u32> = crow_win32::toplevel::enumerate()
            .into_iter()
            .filter(|h| {
                crow_win32::toplevel::eligibility(*h) == crow_win32::toplevel::Eligibility::Listed
            })
            .filter_map(|h| h.process_id())
            .collect();
        let mut cpu_now = HashMap::with_capacity(entries.len());
        let mut rows = Vec::with_capacity(entries.len());
        let mut threads = 0u64;
        let mut denied = 0;
        for e in entries {
            if e.pid == 0 {
                continue; // System Idle Process: the idle time, shown in the CPU card instead
            }
            threads += e.threads as u64;
            let stats = procs::stats(e.pid);
            let cpu = stats.map(|s| {
                cpu_now.insert(e.pid, s.cpu_time);
                match (self.prev_cpu.get(&e.pid), elapsed_100ns > 0.0) {
                    (Some(prev), true) => {
                        let used = s.cpu_time.saturating_sub(*prev) as f64;
                        (used / (elapsed_100ns * self.ncpu as f64) * 100.0).clamp(0.0, 100.0) as f32
                    }
                    _ => 0.0,
                }
            });
            if stats.is_none() {
                denied += 1;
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
            rows.push(Row {
                pid: e.pid,
                path,
                app_name,
                has_window: with_windows.contains(&e.pid),
                name_lower: e.exe.to_lowercase(),
                name: e.exe.encode_utf16().collect(),
                cpu,
                private: stats.map(|s| s.private),
            });
        }
        self.prev_cpu = cpu_now;
        self.rows = rows;
        self.threads = threads;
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
    }

    #[test]
    fn two_samples_give_cpu_numbers() {
        let mut s = Sampler::new();
        s.sample();
        std::thread::sleep(std::time::Duration::from_millis(50));
        s.sample();
        assert!(!s.rows.is_empty());
        assert!(s.rows.iter().any(|r| r.cpu.is_some()));
        assert!((0.0..=100.0).contains(&s.cpu));
    }
}
