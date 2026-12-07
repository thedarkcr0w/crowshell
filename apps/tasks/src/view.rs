//! What the list shows: section headers and items, built from the latest sample.
//!
//! - **Apps** view: processes grouped by executable (one item per app, figures summed), in two
//!   sections: apps with windows, then background processes.
//! - **Details** view: one item per process, flat or as the process tree (children indented
//!   under their parent, siblings in sort order).

use std::collections::{HashMap, HashSet};

use crate::sampler::Row;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Apps,
    Details,
    /// Graphs instead of a list (see main.rs); the list is empty.
    Performance,
    /// Windows services (see sysviews.rs); the process list is empty.
    Services,
    /// Programs started at sign-in (see sysviews.rs); the process list is empty.
    Startup,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Name,
    Pid,
    Cpu,
    Memory,
    Disk,
    Gpu,
    Threads,
    Handles,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Stable identity for selection: the executable (Apps) or `pid:N` (Details).
    pub key: String,
    pub name: String,
    pub pids: Vec<u32>,
    /// Summed figures; `None` when no member could be read.
    pub cpu: Option<f32>,
    pub private: Option<u64>,
    pub io_rate: Option<f64>,
    pub gpu: Option<f32>,
    pub threads: u32,
    pub handles: Option<u32>,
    pub icon_path: Option<String>,
    /// Indentation level in the process tree (0 elsewhere).
    pub depth: u8,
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

fn cmp_items(a: &Item, b: &Item, sort: Sort, descending: bool) -> core::cmp::Ordering {
    let f = |x: Option<f32>| x.unwrap_or(-1.0);
    let o = match sort {
        Sort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        Sort::Pid => a
            .pids
            .len()
            .cmp(&b.pids.len())
            .then(a.pids.first().cmp(&b.pids.first())),
        Sort::Cpu => f(a.cpu)
            .partial_cmp(&f(b.cpu))
            .unwrap_or(core::cmp::Ordering::Equal),
        Sort::Memory => a.private.unwrap_or(0).cmp(&b.private.unwrap_or(0)),
        Sort::Disk => a
            .io_rate
            .unwrap_or(-1.0)
            .partial_cmp(&b.io_rate.unwrap_or(-1.0))
            .unwrap_or(core::cmp::Ordering::Equal),
        Sort::Gpu => f(a.gpu)
            .partial_cmp(&f(b.gpu))
            .unwrap_or(core::cmp::Ordering::Equal),
        Sort::Threads => a.threads.cmp(&b.threads),
        Sort::Handles => a.handles.unwrap_or(0).cmp(&b.handles.unwrap_or(0)),
    };
    let o = if descending { o.reverse() } else { o };
    o.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
}

fn item_of(r: &Row) -> Item {
    Item {
        key: format!("pid:{}", r.pid),
        name: String::from_utf16_lossy(&r.name),
        pids: vec![r.pid],
        cpu: r.cpu,
        private: r.private,
        io_rate: r.io_rate,
        gpu: r.gpu,
        threads: r.threads,
        handles: r.handles,
        icon_path: r.path.clone(),
        depth: 0,
    }
}

/// Builds the list for `rows` filtered by `query` (name, file name or PID).
pub fn build(
    rows: &[Row],
    mode: Mode,
    tree: bool,
    query: &str,
    sort: Sort,
    descending: bool,
) -> Vec<Line> {
    let q = query.trim().to_lowercase();
    let matches = |r: &Row| {
        q.is_empty()
            || r.name_lower.contains(&q)
            || r.app_name.to_lowercase().contains(&q)
            || r.pid.to_string() == q
    };
    match mode {
        Mode::Performance | Mode::Services | Mode::Startup => Vec::new(),
        Mode::Details if tree && q.is_empty() => {
            // Children under parents. A parent PID that is gone (or reused by a younger
            // process) makes the child a root.
            let by_pid: HashMap<u32, &Row> = rows.iter().map(|r| (r.pid, r)).collect();
            let mut children: HashMap<u32, Vec<&Row>> = HashMap::new();
            let mut roots = Vec::new();
            for r in rows {
                match by_pid.get(&r.parent) {
                    Some(p) if p.pid != r.pid && (p.created == 0 || p.created <= r.created) => {
                        children.entry(p.pid).or_default().push(r)
                    }
                    _ => roots.push(r),
                }
            }
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            fn walk(
                r: &Row,
                depth: u8,
                children: &HashMap<u32, Vec<&Row>>,
                sort: Sort,
                descending: bool,
                seen: &mut HashSet<u32>,
                out: &mut Vec<Line>,
            ) {
                if !seen.insert(r.pid) {
                    return; // defensive: never loop
                }
                let mut it = item_of(r);
                it.depth = depth;
                out.push(Line::Item(it));
                if let Some(kids) = children.get(&r.pid) {
                    let mut kids: Vec<Item> = kids.iter().map(|k| item_of(k)).collect();
                    kids.sort_by(|a, b| cmp_items(a, b, sort, descending));
                    for k in kids {
                        let pid = k.pids[0];
                        if let Some(row) = children[&r.pid].iter().find(|x| x.pid == pid) {
                            walk(
                                row,
                                depth.saturating_add(1),
                                children,
                                sort,
                                descending,
                                seen,
                                out,
                            );
                        }
                    }
                }
            }
            let mut root_items: Vec<(Item, &Row)> =
                roots.iter().map(|r| (item_of(r), *r)).collect();
            root_items.sort_by(|a, b| cmp_items(&a.0, &b.0, sort, descending));
            for (_, r) in root_items {
                walk(r, 0, &children, sort, descending, &mut seen, &mut out);
            }
            out
        }
        Mode::Details => {
            let mut items: Vec<Item> = rows.iter().filter(|r| matches(r)).map(item_of).collect();
            items.sort_by(|a, b| cmp_items(a, b, sort, descending));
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
                    io_rate: sum(members.iter().map(|r| r.io_rate)),
                    gpu: sum(members.iter().map(|r| r.gpu)).map(|g| g.min(100.0)),
                    threads: members.iter().map(|r| r.threads).sum(),
                    handles: sum(members.iter().map(|r| r.handles)),
                    icon_path: members[0].path.clone(),
                    depth: 0,
                };
                if has_window {
                    apps.push(item);
                } else {
                    background.push(item);
                }
            }
            apps.sort_by(|a, b| cmp_items(a, b, sort, descending));
            background.sort_by(|a, b| cmp_items(a, b, sort, descending));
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

/// `pid` and all its descendants (for "End process tree").
pub fn descendants(rows: &[Row], pid: u32) -> Vec<u32> {
    let mut out = vec![pid];
    let mut i = 0;
    while i < out.len() {
        let p = out[i];
        for r in rows {
            if r.parent == p && r.pid != p && !out.contains(&r.pid) {
                out.push(r.pid);
            }
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        pid: u32,
        parent: u32,
        path: &str,
        app: &str,
        window: bool,
        cpu: Option<f32>,
        mem: Option<u64>,
    ) -> Row {
        let exe = path.rsplit('\\').next().unwrap().to_string();
        Row {
            pid,
            parent,
            path: Some(path.into()),
            app_name: app.into(),
            has_window: window,
            name: exe.encode_utf16().collect(),
            name_lower: exe.to_lowercase(),
            threads: 4,
            cpu,
            private: mem,
            working_set: mem,
            peak_working_set: mem,
            handles: Some(10),
            io_rate: Some(0.0),
            io_total: None,
            gpu: Some(0.0),
            created: pid as u64,
            priority: None,
        }
    }

    #[test]
    fn apps_view_groups_and_sums_by_executable() {
        let rows = vec![
            row(
                1,
                0,
                r"C:\b\brave.exe",
                "Brave Browser",
                true,
                Some(1.0),
                Some(100),
            ),
            row(
                2,
                1,
                r"C:\b\brave.exe",
                "Brave Browser",
                false,
                Some(2.0),
                Some(50),
            ),
            row(3, 0, r"C:\w\svchost.exe", "Host Process", false, None, None),
        ];
        let lines = build(&rows, Mode::Apps, false, "", Sort::Cpu, true);
        assert_eq!(lines[0], Line::Header("Apps (1)".into()));
        let Line::Item(brave) = &lines[1] else {
            panic!()
        };
        assert_eq!(brave.pids, vec![1, 2]);
        assert_eq!(brave.cpu, Some(3.0));
        assert_eq!(brave.private, Some(150));
        assert_eq!(brave.threads, 8);
        let Line::Item(svc) = &lines[3] else { panic!() };
        assert_eq!(svc.cpu, None, "unreadable stays unknown, not zero");
    }

    #[test]
    fn details_view_filters_and_sorts() {
        let rows = vec![
            row(
                1,
                0,
                r"C:\b\brave.exe",
                "Brave Browser",
                true,
                Some(1.0),
                Some(100),
            ),
            row(
                7,
                0,
                r"C:\d\discord.exe",
                "Discord",
                true,
                Some(5.0),
                Some(10),
            ),
        ];
        assert_eq!(
            build(&rows, Mode::Details, false, "disc", Sort::Cpu, true).len(),
            1
        );
        let lines = build(&rows, Mode::Details, false, "", Sort::Cpu, true);
        assert!(matches!(&lines[0], Line::Item(i) if i.name == "discord.exe"));
    }

    #[test]
    fn tree_nests_children_and_ends_trees() {
        let rows = vec![
            row(10, 0, r"C:\a\shell.exe", "Shell", true, Some(0.0), Some(1)),
            row(
                11,
                10,
                r"C:\a\child.exe",
                "Child",
                false,
                Some(0.0),
                Some(1),
            ),
            row(
                12,
                11,
                r"C:\a\grand.exe",
                "Grand",
                false,
                Some(0.0),
                Some(1),
            ),
            row(
                20,
                99,
                r"C:\a\orphan.exe",
                "Orphan",
                false,
                Some(0.0),
                Some(1),
            ),
        ];
        let lines = build(&rows, Mode::Details, true, "", Sort::Pid, false);
        let depth: Vec<(u32, u8)> = lines
            .iter()
            .filter_map(|l| match l {
                Line::Item(i) => Some((i.pids[0], i.depth)),
                Line::Header(_) => None,
            })
            .collect();
        assert_eq!(depth, vec![(10, 0), (11, 1), (12, 2), (20, 0)]);
        assert_eq!(descendants(&rows, 10), vec![10, 11, 12]);
    }
}
