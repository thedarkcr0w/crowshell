//! What the process lists show: section headers and items, built from the latest sample.
//!
//! - **Processes**: processes grouped by program (one item per app, figures summed) in Task
//!   Manager's three groups: apps with windows, background processes, Windows processes. An
//!   app with several processes expands to show each of them.
//! - **Users**: one item per user, figures summed; it expands to that user's processes.
//! - **Details**: one item per process, flat or as the process tree (children indented under
//!   their parent, siblings in sort order).
//! - **App history**: one item per program with its CPU time and disk totals since each of its
//!   processes started.

use std::collections::{HashMap, HashSet};

use crate::sampler::Row;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Page {
    Processes,
    Performance,
    Sensors,
    AppHistory,
    Startup,
    Users,
    Details,
    Services,
    Settings,
}

impl Page {
    /// The pages in the navigation, in order (Settings sits at the bottom, apart).
    pub const NAV: [Page; 8] = [
        Page::Processes,
        Page::Performance,
        Page::Sensors,
        Page::AppHistory,
        Page::Startup,
        Page::Users,
        Page::Details,
        Page::Services,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Page::Processes => "Processes",
            Page::Performance => "Performance",
            Page::Sensors => "Sensors",
            Page::AppHistory => "App history",
            Page::Startup => "Startup apps",
            Page::Users => "Users",
            Page::Details => "Details",
            Page::Services => "Services",
            Page::Settings => "Settings",
        }
    }

    /// Segoe Fluent Icons glyph.
    pub fn glyph(self) -> char {
        match self {
            Page::Processes => '\u{E71D}',
            Page::Performance => '\u{E9D9}',
            Page::Sensors => '\u{E9CA}',
            Page::AppHistory => '\u{E81C}',
            Page::Startup => '\u{E7E8}',
            Page::Users => '\u{E716}',
            Page::Details => '\u{E8FD}',
            Page::Services => '\u{E9F5}',
            Page::Settings => '\u{E713}',
        }
    }

    /// The `tasks.start_page` setting value.
    pub fn key(self) -> &'static str {
        match self {
            Page::Processes => "processes",
            Page::Performance => "performance",
            Page::Sensors => "sensors",
            Page::AppHistory => "app_history",
            Page::Startup => "startup",
            Page::Users => "users",
            Page::Details => "details",
            Page::Services => "services",
            Page::Settings => "settings",
        }
    }

    pub fn from_key(k: &str) -> Option<Page> {
        Page::NAV
            .into_iter()
            .chain([Page::Settings])
            .find(|p| p.key() == k)
    }

    /// Pages that show a process list built here.
    pub fn is_list(self) -> bool {
        matches!(
            self,
            Page::Processes | Page::Users | Page::Details | Page::AppHistory
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Name,
    /// PID (Details) or number of processes (grouped pages).
    Pid,
    Status,
    Cpu,
    Memory,
    Disk,
    Gpu,
    Threads,
    Handles,
    Publisher,
    User,
    Description,
    CpuTime,
    DiskRead,
    DiskWritten,
    Started,
    /// A column only Details has (`columns`).
    Extra(crate::columns::Extra),
}

impl Sort {
    /// Whether a first click sorts largest first.
    pub fn desc_first(self) -> bool {
        if let Sort::Extra(e) = self {
            return e.numeric();
        }
        matches!(
            self,
            Sort::Cpu
                | Sort::Memory
                | Sort::Disk
                | Sort::Gpu
                | Sort::Threads
                | Sort::Handles
                | Sort::CpuTime
                | Sort::DiskRead
                | Sort::DiskWritten
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Stable identity for selection: `app:<path>`, `user:<name>` or `pid:N`.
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
    /// Indentation level (children of an expanded app or user, the process tree).
    pub depth: u8,
    /// Has members to show under it, and whether they are shown.
    pub expandable: bool,
    pub expanded: bool,
    /// "Not responding", "Efficiency mode" or empty.
    pub status: String,
    pub hung: bool,
    pub publisher: Option<String>,
    pub user: Option<String>,
    /// The program's own description (Details).
    pub description: String,
    /// Efficiency mode: `Some(true)` when every readable member has it on.
    pub efficiency: Option<bool>,
    pub cpu_time: Option<u64>,
    pub io_total: Option<(u64, u64)>,
    /// Earliest creation time among members (file time), 0 when unknown.
    pub started: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Header(String),
    Item(Box<Item>),
}

fn line(i: Item) -> Line {
    Line::Item(Box::new(i))
}

fn sum<T: Copy + core::iter::Sum<T>>(vals: impl Iterator<Item = Option<T>>) -> Option<T> {
    let known: Vec<T> = vals.flatten().collect();
    (!known.is_empty()).then(|| known.into_iter().sum())
}

fn status_of(hung: bool, eff_on: usize, eff_known: usize) -> String {
    if hung {
        "Not responding".into()
    } else if eff_on > 0 && eff_on == eff_known {
        "Efficiency mode".into()
    } else if eff_on > 0 {
        format!("Efficiency mode ({eff_on} of {eff_known})")
    } else {
        String::new()
    }
}

/// Compares without regard to case.
fn cmp_lower(a: &str, b: &str) -> core::cmp::Ordering {
    let lower = |s| str::chars(s).flat_map(char::to_lowercase);
    lower(a).cmp(lower(b))
}

fn cmp_items(a: &Item, b: &Item, sort: Sort, descending: bool) -> core::cmp::Ordering {
    use core::cmp::Ordering::Equal;
    let f = |x: Option<f32>| x.unwrap_or(-1.0);
    let text = |x: &Option<String>, y: &Option<String>| {
        cmp_lower(x.as_deref().unwrap_or(""), y.as_deref().unwrap_or(""))
    };
    let o = match sort {
        Sort::Name => cmp_lower(&a.name, &b.name),
        Sort::Pid => a
            .pids
            .len()
            .cmp(&b.pids.len())
            .then(a.pids.first().cmp(&b.pids.first())),
        Sort::Status => a.status.cmp(&b.status),
        Sort::Cpu => f(a.cpu).partial_cmp(&f(b.cpu)).unwrap_or(Equal),
        Sort::Memory => a.private.unwrap_or(0).cmp(&b.private.unwrap_or(0)),
        Sort::Disk => a
            .io_rate
            .unwrap_or(-1.0)
            .partial_cmp(&b.io_rate.unwrap_or(-1.0))
            .unwrap_or(Equal),
        Sort::Gpu => f(a.gpu).partial_cmp(&f(b.gpu)).unwrap_or(Equal),
        Sort::Threads => a.threads.cmp(&b.threads),
        Sort::Handles => a.handles.unwrap_or(0).cmp(&b.handles.unwrap_or(0)),
        Sort::Publisher => text(&a.publisher, &b.publisher),
        Sort::User => text(&a.user, &b.user),
        Sort::Description => cmp_lower(&a.description, &b.description),
        Sort::CpuTime => a.cpu_time.unwrap_or(0).cmp(&b.cpu_time.unwrap_or(0)),
        Sort::DiskRead => a
            .io_total
            .map_or(0, |t| t.0)
            .cmp(&b.io_total.map_or(0, |t| t.0)),
        Sort::DiskWritten => a
            .io_total
            .map_or(0, |t| t.1)
            .cmp(&b.io_total.map_or(0, |t| t.1)),
        Sort::Started => a.started.cmp(&b.started),
        Sort::Extra(_) => Equal, // `Model::sort_by_extra`
    };
    let o = if descending { o.reverse() } else { o };
    o.then_with(|| cmp_lower(&a.name, &b.name))
        .then_with(|| a.pids.first().cmp(&b.pids.first()))
}

fn item_of(r: &Row) -> Item {
    Item {
        key: format!("pid:{}", r.pid),
        name: r.info.name.clone(),
        pids: vec![r.pid],
        cpu: r.cpu,
        private: r.private,
        io_rate: r.io_rate,
        gpu: r.gpu,
        threads: r.threads,
        handles: r.handles,
        icon_path: r.info.path.clone(),
        depth: 0,
        expandable: false,
        expanded: false,
        status: status_of(
            r.hung,
            (r.efficiency == Some(true)) as usize,
            r.efficiency.is_some() as usize,
        ),
        hung: r.hung,
        publisher: r.info.publisher.clone(),
        user: r.user.clone(),
        description: r.info.app_name.clone(),
        efficiency: r.efficiency,
        cpu_time: r.cpu_time,
        io_total: r.io_total,
        started: r.created,
    }
}

/// One item standing for `members`, named `name`.
fn group_item(key: String, name: String, members: &[&Row]) -> Item {
    let eff_known = members.iter().filter(|r| r.efficiency.is_some()).count();
    let eff_on = members
        .iter()
        .filter(|r| r.efficiency == Some(true))
        .count();
    let hung = members.iter().any(|r| r.hung);
    let started = members
        .iter()
        .map(|r| r.created)
        .filter(|c| *c > 0)
        .min()
        .unwrap_or(0);
    let io_total = {
        let known: Vec<(u64, u64)> = members.iter().filter_map(|r| r.io_total).collect();
        (!known.is_empty()).then(|| known.iter().fold((0, 0), |(a, b), (r, w)| (a + r, b + w)))
    };
    Item {
        key,
        name,
        pids: members.iter().map(|r| r.pid).collect(),
        cpu: sum(members.iter().map(|r| r.cpu)),
        private: sum(members.iter().map(|r| r.private)),
        io_rate: sum(members.iter().map(|r| r.io_rate)),
        gpu: sum(members.iter().map(|r| r.gpu)).map(|g| g.min(100.0)),
        threads: members.iter().map(|r| r.threads).sum(),
        handles: sum(members.iter().map(|r| r.handles)),
        icon_path: members.iter().find_map(|r| r.info.path.clone()),
        depth: 0,
        expandable: members.len() > 1,
        expanded: false,
        status: status_of(hung, eff_on, eff_known),
        hung,
        publisher: members.iter().find_map(|r| r.info.publisher.clone()),
        user: members.iter().find_map(|r| r.user.clone()),
        description: members[0].info.app_name.clone(),
        efficiency: (eff_known > 0).then_some(eff_on == eff_known),
        cpu_time: sum(members.iter().map(|r| r.cpu_time)),
        io_total,
        started,
    }
}

/// What a list is built from, besides the rows.
pub struct Query<'a> {
    pub page: Page,
    pub tree: bool,
    pub text: &'a str,
    pub sort: Sort,
    pub descending: bool,
    /// Keys of expanded apps and users.
    pub expanded: &'a HashSet<String>,
}

/// Groups `rows` by program into items, sorted, each with its members' indexes in `rows`.
fn programs(rows: &[&Row], q: &Query) -> Vec<(Item, Vec<usize>)> {
    let mut order: Vec<&str> = Vec::new();
    let mut groups: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        let k = r.info.program.as_str();
        groups
            .entry(k)
            .or_insert_with(|| {
                order.push(k);
                Vec::new()
            })
            .push(i);
    }
    let mut out: Vec<(Item, Vec<usize>)> = order
        .into_iter()
        .map(|k| {
            let idx = groups.remove(k).unwrap_or_default();
            let members: Vec<&Row> = idx.iter().map(|&i| rows[i]).collect();
            let mut it = group_item(k.into(), members[0].info.app_name.clone(), &members);
            it.expanded = it.expandable && q.expanded.contains(&it.key);
            (it, idx)
        })
        .collect();
    out.sort_by(|a, b| cmp_items(&a.0, &b.0, q.sort, q.descending));
    out
}

/// Appends a group's item and, when expanded, its members one level in.
fn push_with_children(out: &mut Vec<Line>, mut item: Item, members: Vec<&Row>, q: &Query) {
    let expanded = item.expanded;
    item.depth = 0;
    out.push(line(item));
    if expanded {
        let mut kids: Vec<Item> = members.iter().map(|r| item_of(r)).collect();
        kids.sort_by(|a, b| cmp_items(a, b, q.sort, q.descending));
        for mut k in kids {
            k.depth = 1;
            // Under an app or user, processes go by their program's name, as in Task Manager.
            if !k.description.is_empty() {
                k.name = k.description.clone();
            }
            out.push(line(k));
        }
    }
}

/// Builds the list for `rows` filtered by the query text (name, description, publisher or
/// PID).
pub fn build(rows: &[Row], q: &Query) -> Vec<Line> {
    let text = q.text.trim().to_lowercase();
    let matches =
        |r: &Row| text.is_empty() || r.info.search.contains(&text) || r.pid.to_string() == text;
    match q.page {
        Page::Details if q.tree && text.is_empty() => tree(rows, q),
        Page::Details => {
            let mut items: Vec<Item> = rows.iter().filter(|r| matches(r)).map(item_of).collect();
            items.sort_by(|a, b| cmp_items(a, b, q.sort, q.descending));
            items.into_iter().map(line).collect()
        }
        Page::Processes => {
            let shown: Vec<&Row> = rows.iter().filter(|r| matches(r)).collect();
            type Section<'r> = Vec<(Item, Vec<&'r Row>)>;
            let mut sections: [(Section, &str); 3] = [
                (Vec::new(), "Apps"),
                (Vec::new(), "Background processes"),
                (Vec::new(), "Windows processes"),
            ];
            for (item, idx) in programs(&shown, q) {
                let members: Vec<&Row> = idx.iter().map(|&i| shown[i]).collect();
                let s = if members.iter().any(|r| r.has_window) {
                    0
                } else if members.iter().all(|r| r.info.windows_part) {
                    2
                } else {
                    1
                };
                sections[s].0.push((item, members));
            }
            let mut out = Vec::new();
            for (items, title) in sections {
                if items.is_empty() {
                    continue;
                }
                out.push(Line::Header(format!("{title} ({})", items.len())));
                for (item, members) in items {
                    push_with_children(&mut out, item, members, q);
                }
            }
            out
        }
        Page::AppHistory => {
            let shown: Vec<&Row> = rows.iter().filter(|r| matches(r)).collect();
            programs(&shown, q)
                .into_iter()
                .map(|(mut it, _)| {
                    it.expandable = false;
                    it.expanded = false;
                    line(it)
                })
                .collect()
        }
        Page::Users => {
            let mut by_user: Vec<(String, Vec<&Row>)> = Vec::new();
            for r in rows.iter().filter(|r| matches(r)) {
                let u = r.user.clone().unwrap_or_else(|| "Not readable".into());
                match by_user.iter_mut().find(|(n, _)| *n == u) {
                    Some((_, v)) => v.push(r),
                    None => by_user.push((u, vec![r])),
                }
            }
            let mut items: Vec<(Item, Vec<&Row>)> = by_user
                .into_iter()
                .map(|(name, members)| {
                    let short = name.rsplit('\\').next().unwrap_or(&name).to_string();
                    let mut it = group_item(format!("user:{name}"), short, &members);
                    it.icon_path = None;
                    it.user = Some(name);
                    it.expandable = true;
                    it.expanded = q.expanded.contains(&it.key);
                    (it, members)
                })
                .collect();
            items.sort_by(|a, b| cmp_items(&a.0, &b.0, q.sort, q.descending));
            let mut out = Vec::new();
            for (item, members) in items {
                push_with_children(&mut out, item, members, q);
            }
            out
        }
        Page::Performance | Page::Sensors | Page::Startup | Page::Services | Page::Settings => {
            Vec::new()
        }
    }
}

/// The process tree: children under parents. A parent PID that is gone (or reused by a
/// younger process) makes the child a root.
fn tree(rows: &[Row], q: &Query) -> Vec<Line> {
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
        q: &Query,
        seen: &mut HashSet<u32>,
        out: &mut Vec<Line>,
    ) {
        if !seen.insert(r.pid) {
            return; // defensive: never loop
        }
        let mut it = item_of(r);
        it.depth = depth;
        out.push(line(it));
        if let Some(kids) = children.get(&r.pid) {
            let mut kids: Vec<(Item, &Row)> = kids.iter().map(|k| (item_of(k), *k)).collect();
            kids.sort_by(|a, b| cmp_items(&a.0, &b.0, q.sort, q.descending));
            for (_, row) in kids {
                walk(row, depth.saturating_add(1), children, q, seen, out);
            }
        }
    }
    let mut root_items: Vec<(Item, &Row)> = roots.iter().map(|r| (item_of(r), *r)).collect();
    root_items.sort_by(|a, b| cmp_items(&a.0, &b.0, q.sort, q.descending));
    for (_, r) in root_items {
        walk(r, 0, &children, q, &mut seen, &mut out);
    }
    out
}

impl Item {
    /// It can be ended: not everything somebody runs at once, Windows' own accounts' least.
    pub fn ends(&self) -> bool {
        !self.key.starts_with("user:")
    }
}

/// `pid` and all its descendants (for "End process tree"). Windows uses the number of a
/// process that ended again: what is older than the process that has the number of its parent
/// now is somebody else's, as in [`tree`].
pub fn descendants(rows: &[Row], pid: u32) -> Vec<u32> {
    let born = |pid: u32| rows.iter().find(|r| r.pid == pid).map_or(0, |r| r.created);
    let mut out = vec![pid];
    let mut i = 0;
    while i < out.len() {
        let (p, since) = (out[i], born(out[i]));
        for r in rows {
            if r.parent == p && r.pid != p && r.created >= since && !out.contains(&r.pid) {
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
            info: std::rc::Rc::new(crate::sampler::Info::new(
                &exe,
                Some(path.into()),
                Some((app.into(), None)),
            )),
            has_window: window,
            hung: false,
            efficiency: None,
            user: None,
            cpu_time: None,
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

    fn query<'a>(page: Page, text: &'a str, sort: Sort, e: &'a HashSet<String>) -> Query<'a> {
        Query {
            page,
            tree: false,
            text,
            sort,
            descending: sort.desc_first(),
            expanded: e,
        }
    }

    fn items(lines: &[Line]) -> Vec<&Item> {
        lines
            .iter()
            .filter_map(|l| match l {
                Line::Item(i) => Some(&**i),
                Line::Header(_) => None,
            })
            .collect()
    }

    #[test]
    fn processes_page_groups_into_three_sections_and_sums() {
        let rows = vec![
            row(1, 0, r"C:\b\brave.exe", "Brave", true, Some(1.0), Some(100)),
            row(2, 1, r"C:\b\brave.exe", "Brave", false, Some(2.0), Some(50)),
            row(3, 0, r"C:\w\svc.exe", "Helper", false, None, None),
            row(
                4,
                0,
                r"C:\Windows\System32\svchost.exe",
                "Host",
                false,
                None,
                None,
            ),
        ];
        let none = HashSet::new();
        let lines = build(&rows, &query(Page::Processes, "", Sort::Cpu, &none));
        assert_eq!(lines[0], Line::Header("Apps (1)".into()));
        let Line::Item(brave) = &lines[1] else {
            panic!()
        };
        assert_eq!(brave.pids, vec![1, 2]);
        assert_eq!(brave.cpu, Some(3.0));
        assert_eq!(brave.private, Some(150));
        assert_eq!(brave.threads, 8);
        assert!(brave.expandable && !brave.expanded);
        assert_eq!(lines[2], Line::Header("Background processes (1)".into()));
        let Line::Item(svc) = &lines[3] else { panic!() };
        assert_eq!(svc.cpu, None, "unreadable stays unknown, not zero");
        assert_eq!(lines[4], Line::Header("Windows processes (1)".into()));
    }

    #[test]
    fn expanded_apps_show_their_processes() {
        let rows = vec![
            row(1, 0, r"C:\b\brave.exe", "Brave", true, Some(1.0), Some(100)),
            row(2, 1, r"C:\b\brave.exe", "Brave", false, Some(2.0), Some(50)),
        ];
        let open: HashSet<String> = [r"app:c:\b\brave.exe".to_string()].into();
        let lines = build(&rows, &query(Page::Processes, "", Sort::Cpu, &open));
        let it = items(&lines);
        assert_eq!(it.len(), 3);
        assert!(it[0].expanded);
        assert_eq!((it[1].pids[0], it[1].depth), (2, 1), "busiest child first");
        assert_eq!((it[2].pids[0], it[2].depth), (1, 1));
    }

    #[test]
    fn status_reports_hung_and_efficiency() {
        let mut a = row(1, 0, r"C:\a\a.exe", "A", true, Some(0.0), Some(1));
        a.hung = true;
        let mut b = row(2, 0, r"C:\b\b.exe", "B", false, Some(0.0), Some(1));
        b.efficiency = Some(true);
        let mut c = row(3, 0, r"C:\b\b.exe", "B", false, Some(0.0), Some(1));
        c.efficiency = Some(false);
        let none = HashSet::new();
        let lines = build(&[a, b, c], &query(Page::Processes, "", Sort::Name, &none));
        let it = items(&lines);
        assert_eq!(it[0].status, "Not responding");
        assert_eq!(it[1].status, "Efficiency mode (1 of 2)");
        assert_eq!(it[1].efficiency, Some(false));
    }

    #[test]
    fn users_page_groups_by_owner() {
        let mut a = row(1, 0, r"C:\a\a.exe", "A", true, Some(1.0), Some(10));
        a.user = Some(r"PC\ana".into());
        let mut b = row(2, 0, r"C:\b\b.exe", "B", false, Some(2.0), Some(20));
        b.user = Some(r"PC\ana".into());
        let c = row(3, 0, r"C:\c\c.exe", "C", false, Some(4.0), Some(5));
        let none = HashSet::new();
        let lines = build(&[a, b, c], &query(Page::Users, "", Sort::Memory, &none));
        let it = items(&lines);
        assert_eq!(it[0].name, "ana");
        assert!(it.iter().all(|i| !i.ends()), "nobody's everything is ended");
        assert_eq!(it[0].private, Some(30));
        assert_eq!(it[1].name, "Not readable");
    }

    #[test]
    fn details_view_filters_and_sorts() {
        let rows = vec![
            row(1, 0, r"C:\b\brave.exe", "Brave", true, Some(1.0), Some(100)),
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
        let none = HashSet::new();
        assert_eq!(
            build(&rows, &query(Page::Details, "disc", Sort::Cpu, &none)).len(),
            1
        );
        let lines = build(&rows, &query(Page::Details, "", Sort::Cpu, &none));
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
        let none = HashSet::new();
        let mut q = query(Page::Details, "", Sort::Pid, &none);
        q.tree = true;
        let lines = build(&rows, &q);
        let depth: Vec<(u32, u8)> = items(&lines).iter().map(|i| (i.pids[0], i.depth)).collect();
        assert_eq!(depth, vec![(10, 0), (11, 1), (12, 2), (20, 0)]);
        assert_eq!(descendants(&rows, 10), vec![10, 11, 12]);
    }

    #[test]
    fn older_processes_are_nobodys_children() {
        let one = |pid, parent, created| Row {
            created,
            ..row(pid, parent, r"C:\a\x.exe", "X", false, Some(0.0), Some(1))
        };
        // 30's parent ended long ago; 20 has its number now.
        let rows = [
            one(30, 20, 100),
            one(31, 30, 110),
            one(20, 4, 500),
            one(21, 20, 510),
        ];
        assert_eq!(descendants(&rows, 20), [20, 21]);
        assert_eq!(descendants(&rows, 30), [30, 31]);
    }

    #[test]
    fn page_keys_round_trip() {
        for p in Page::NAV.into_iter().chain([Page::Settings]) {
            assert_eq!(Page::from_key(p.key()), Some(p));
        }
        for k in crow_config::TASKS_PAGES {
            assert!(Page::from_key(k).is_some(), "{k}");
        }
    }
}
