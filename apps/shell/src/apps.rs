//! Running apps for the dock: windows grouped by executable, one tile per app.

use std::collections::HashMap;

use crow_tasklist::WindowList;
use crow_win32::{Hwnd, process};

/// Apps hosted by a shared process; each of their windows gets its own tile.
const SHARED_HOSTS: &[&str] = &["applicationframehost.exe"];

pub struct App {
    pub key: String,
    pub path: Option<String>,
    /// Display name: the executable's FileDescription, its file name, or the window title for
    /// shared hosts. UTF-16 without terminator.
    pub name: Vec<u16>,
    /// Windows in list order.
    pub windows: Vec<Hwnd>,
}

#[derive(Default)]
pub struct Apps {
    pub items: Vec<App>,
    /// Keys in first-seen order, so tiles do not jump around.
    order: Vec<String>,
    paths: HashMap<Hwnd, Option<String>>,
    names: HashMap<String, Vec<u16>>,
    recency: HashMap<Hwnd, u64>,
    tick: u64,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

impl Apps {
    /// Regroups after the window list changed.
    pub fn rebuild(&mut self, list: &WindowList) {
        let live: std::collections::HashSet<Hwnd> = list.entries.iter().map(|e| e.hwnd).collect();
        self.paths.retain(|h, _| live.contains(h));
        self.recency.retain(|h, _| live.contains(h));

        let mut groups: HashMap<String, App> = HashMap::new();
        for e in &list.entries {
            let path = self
                .paths
                .entry(e.hwnd)
                .or_insert_with(|| {
                    e.hwnd
                        .process_id()
                        .and_then(|pid| process::image_path(pid).ok())
                })
                .clone();
            let shared = path.as_deref().is_some_and(|p| {
                SHARED_HOSTS.contains(&file_name(p).to_ascii_lowercase().as_str())
            });
            let key = match (&path, shared) {
                (_, true) => format!("hwnd:{:?}", e.hwnd),
                (Some(p), false) => p.to_ascii_lowercase(),
                (None, false) => format!("pid:{:?}", e.hwnd.process_id()),
            };
            let name =
                if shared {
                    e.title.clone()
                } else {
                    self.names
                        .entry(key.clone())
                        .or_insert_with(|| match &path {
                            Some(p) => utf16(&process::file_description(p).unwrap_or_else(|| {
                                file_name(p).trim_end_matches(".exe").to_string()
                            })),
                            None => e.process.clone(),
                        })
                        .clone()
                };
            groups
                .entry(key.clone())
                .or_insert_with(|| App {
                    key,
                    path: path.clone(),
                    name,
                    windows: Vec::new(),
                })
                .windows
                .push(e.hwnd);
        }

        self.order.retain(|k| groups.contains_key(k));
        for e in &list.entries {
            if let Some(k) = groups.keys().find(|k| groups[*k].windows.contains(&e.hwnd))
                && !self.order.contains(k)
            {
                self.order.push(k.clone());
            }
        }
        self.items = self.order.iter().filter_map(|k| groups.remove(k)).collect();
    }

    /// Records that `h` became the foreground window.
    pub fn touch(&mut self, h: Hwnd) {
        self.tick += 1;
        self.recency.insert(h, self.tick);
    }

    /// The app's windows, most recently active first.
    pub fn by_recency(&self, app: &App) -> Vec<Hwnd> {
        let mut w = app.windows.clone();
        w.sort_by_key(|h| core::cmp::Reverse(self.recency.get(h).copied().unwrap_or(0)));
        w
    }
}
