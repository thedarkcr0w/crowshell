//! What the list shows: section headers and items, built from the latest sample.
//!
//! - **Apps** view: processes grouped by executable (one item per app, CPU and memory summed),
//!   in two sections: apps with windows, then background processes.
//! - **Details** view: one item per process.

use std::collections::HashMap;

use crate::sampler::Row;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Apps,
    Details,
    /// Graphs instead of a list (see main.rs); the list is empty.
    Performance,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Name,
    Pid,
    Cpu,
    Memory,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Stable identity for selection: the executable (Apps) or `pid:N` (Details).
    pub key: String,
    pub name: String,
    pub pids: Vec<u32>,
    /// Summed CPU percent; `None` when no member could be read.
    pub cpu: Option<f32>,
    pub private: Option<u64>,
    pub icon_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Header(String),
    Item(Item),
}

fn sum<T: Copy + core::iter::Sum<T>>(vals: impl Iterator<Item = Option<T>>) -> Option<T> {
    let known: Vec<T> = vals.flatten().collect();
    (!known.is_empty()).then(|| known.into_iter().sum())
}

fn sort_items(items: &mut [Item], sort: Sort, descending: bool) {
    items.sort_by(|a, b| {
        let o = match sort {
            Sort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            Sort::Pid => a
                .pids
                .len()
                .cmp(&b.pids.len())
                .then(a.pids.first().cmp(&b.pids.first())),
            Sort::Cpu => a
                .cpu
                .unwrap_or(-1.0)
                .partial_cmp(&b.cpu.unwrap_or(-1.0))
                .unwrap_or(core::cmp::Ordering::Equal),
            Sort::Memory => a.private.unwrap_or(0).cmp(&b.private.unwrap_or(0)),
        };
        let o = if descending { o.reverse() } else { o };
        o.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// Builds the list for `rows` filtered by `query` (name, file name or PID).
pub fn build(rows: &[Row], mode: Mode, query: &str, sort: Sort, descending: bool) -> Vec<Line> {
    let q = query.trim().to_lowercase();
    let matches = |r: &Row| {
        q.is_empty()
            || r.name_lower.contains(&q)
            || r.app_name.to_lowercase().contains(&q)
            || r.pid.to_string() == q
    };
    match mode {
        Mode::Performance => Vec::new(),
        Mode::Details => {
            let mut items: Vec<Item> = rows
                .iter()
                .filter(|r| matches(r))
                .map(|r| Item {
                    key: format!("pid:{}", r.pid),
                    name: String::from_utf16_lossy(&r.name),
                    pids: vec![r.pid],
                    cpu: r.cpu,
                    private: r.private,
                    icon_path: r.path.clone(),
                })
                .collect();
            sort_items(&mut items, sort, descending);
            items.into_iter().map(Line::Item).collect()
        }
        Mode::Apps => {
            let mut groups: HashMap<String, (bool, Vec<&Row>)> = HashMap::new();
            for r in rows.iter().filter(|r| matches(r)) {
                let key = r
                    .path
                    .as_deref()
                    .map(str::to_lowercase)
                    .unwrap_or_else(|| format!("exe:{}", r.name_lower));
                let g = groups.entry(key).or_default();
                g.0 |= r.has_window;
                g.1.push(r);
            }
            let (mut apps, mut background) = (Vec::new(), Vec::new());
            for (key, (has_window, members)) in groups {
                let item = Item {
                    key,
                    name: members[0].app_name.clone(),
                    pids: members.iter().map(|r| r.pid).collect(),
                    cpu: sum(members.iter().map(|r| r.cpu)),
                    private: sum(members.iter().map(|r| r.private)),
                    icon_path: members[0].path.clone(),
                };
                if has_window {
                    apps.push(item);
                } else {
                    background.push(item);
                }
            }
            sort_items(&mut apps, sort, descending);
            sort_items(&mut background, sort, descending);
            let mut out = Vec::new();
            if !apps.is_empty() {
                out.push(Line::Header(format!("Apps ({})", apps.len())));
                out.extend(apps.into_iter().map(Line::Item));
            }
            if !background.is_empty() {
                out.push(Line::Header(format!(
                    "Background processes ({})",
                    background.len()
                )));
                out.extend(background.into_iter().map(Line::Item));
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        pid: u32,
        path: &str,
        app: &str,
        window: bool,
        cpu: Option<f32>,
        mem: Option<u64>,
    ) -> Row {
        let exe = path.rsplit('\\').next().unwrap().to_string();
        Row {
            pid,
            path: Some(path.into()),
            app_name: app.into(),
            has_window: window,
            name: exe.encode_utf16().collect(),
            name_lower: exe.to_lowercase(),
            cpu,
            private: mem,
        }
    }

    #[test]
    fn apps_view_groups_and_sums_by_executable() {
        let rows = vec![
            row(
                1,
                r"C:\b\brave.exe",
                "Brave Browser",
                true,
                Some(1.0),
                Some(100),
            ),
            row(
                2,
                r"C:\b\brave.exe",
                "Brave Browser",
                false,
                Some(2.0),
                Some(50),
            ),
            row(3, r"C:\w\svchost.exe", "Host Process", false, None, None),
        ];
        let lines = build(&rows, Mode::Apps, "", Sort::Cpu, true);
        assert_eq!(lines[0], Line::Header("Apps (1)".into()));
        let Line::Item(brave) = &lines[1] else {
            panic!()
        };
        assert_eq!(brave.pids, vec![1, 2]);
        assert_eq!(brave.cpu, Some(3.0));
        assert_eq!(brave.private, Some(150));
        assert_eq!(lines[2], Line::Header("Background processes (1)".into()));
        let Line::Item(svc) = &lines[3] else { panic!() };
        assert_eq!(svc.cpu, None, "unreadable stays unknown, not zero");
    }

    #[test]
    fn details_view_lists_processes_and_filters() {
        let rows = vec![
            row(
                1,
                r"C:\b\brave.exe",
                "Brave Browser",
                true,
                Some(1.0),
                Some(100),
            ),
            row(7, r"C:\d\discord.exe", "Discord", true, Some(5.0), Some(10)),
        ];
        let lines = build(&rows, Mode::Details, "disc", Sort::Cpu, true);
        assert_eq!(lines.len(), 1);
        let lines = build(&rows, Mode::Details, "7", Sort::Cpu, true);
        assert!(matches!(&lines[0], Line::Item(i) if i.pids == vec![7]));
        let lines = build(&rows, Mode::Details, "", Sort::Cpu, true);
        assert!(matches!(&lines[0], Line::Item(i) if i.name == "discord.exe"));
    }
}
