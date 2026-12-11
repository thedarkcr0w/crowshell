//! Running apps for the dock: windows grouped by executable, one tile per app.

use std::collections::HashMap;

use crow_tasklist::WindowList;
use crow_win32::{Hwnd, process, toplevel, versions};

use crate::pins::Pin;

/// Apps hosted by a shared process; each of their windows gets its own tile.
const SHARED_HOSTS: &[&str] = &["applicationframehost.exe"];

/// Programs that run others, which are what people know: each process gets a tile, with its
/// window's icon and title.
const RUNNERS: &[&str] = &[
    "java.exe",
    "javaw.exe",
    "mmc.exe",
    "msiexec.exe",
    "mshta.exe",
    "pythonw.exe",
    "pyw.exe",
    "rundll32.exe",
    "wscript.exe",
];

/// Programs whose windows are shown by a helper of theirs: the helper, and the program, which
/// is in its folder or in one above.
const HELPERS: &[(&str, &str)] = &[
    ("steamwebhelper.exe", "steam.exe"),
    ("galaxyclient helper.exe", "galaxyclient.exe"),
    ("leagueclientux.exe", "leagueclient.exe"),
    ("riotclientux.exe", "riotclientservices.exe"),
    ("riot client.exe", "riotclientservices.exe"),
];

pub struct App {
    pub key: String,
    pub path: Option<String>,
    /// Display name: the executable's FileDescription, its file name, or the window title for
    /// shared hosts. UTF-16 without terminator.
    pub name: Vec<u16>,
    /// Windows in list order; empty for a pinned app that is not running.
    pub windows: Vec<Hwnd>,
    pub pinned: bool,
    /// One of several windows of the app, with a button of its own.
    pub alone: Option<Hwnd>,
}

impl App {
    /// Tells this button from all others.
    pub fn id(&self) -> String {
        match self.alone {
            Some(h) => format!("{}|{}", self.key, h.to_param()),
            None => self.key.clone(),
        }
    }
}

#[derive(Default)]
pub struct Apps {
    pub items: Vec<App>,
    pub pins: Vec<Pin>,
    /// Whether windows of an app share a button,
    pub combine: crow_config::Combine,
    /// and the apps (their keys) whose windows do although others' don't.
    pub together: Vec<String>,
    /// Windows on other desktops are shown as well.
    pub everywhere: bool,
    /// Windows that want no button.
    pub unwanted: std::collections::HashSet<Hwnd>,
    /// Keys in first-seen order, so tiles do not jump around.
    order: Vec<String>,
    paths: HashMap<Hwnd, Option<String>>,
    /// The web apps that windows of browsers are.
    web: HashMap<Hwnd, Option<String>>,
    /// The web apps that pinned shortcuts are.
    web_pins: HashMap<String, Option<String>>,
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

/// The program whose window a helper shows ([`HELPERS`]); or itself.
fn program_of(path: String) -> String {
    let name = file_name(&path).to_ascii_lowercase();
    let Some((_, main)) = HELPERS.iter().find(|h| h.0 == name) else {
        return path;
    };
    let dirs = std::path::Path::new(&path).ancestors().skip(1).take(4);
    let mut found = dirs.map(|d| d.join(main)).filter(|p| p.is_file());
    match found.next() {
        Some(p) => p.to_string_lossy().into_owned(),
        None => path,
    }
}

/// Which web app ("YouTube Music") a browser's window is, by the id such a window has, which
/// is the browser's with the app's own after it.
fn web_app(id: &str) -> Option<String> {
    let id = id.to_ascii_lowercase();
    id.contains("._crx_").then_some(id)
}

/// The pin that is the web app with this id, by what `is` says of a pinned shortcut.
fn web_pin<'a>(
    pins: &'a [Pin],
    id: &str,
    mut is: impl FnMut(&str) -> Option<String>,
) -> Option<&'a Pin> {
    let is_link = |p: &&Pin| p.path.to_ascii_lowercase().ends_with(".lnk");
    let mut links = pins.iter().filter(is_link);
    links.find(|p| is(&p.path).is_some_and(|i| i.eq_ignore_ascii_case(id)))
}

/// A program that was replaced while it runs has an odd name now (installers rename it
/// "app.exe.old..."): the one in its place.
fn current(path: String) -> String {
    let Some(i) = path.to_ascii_lowercase().find(".exe.") else {
        return path;
    };
    let now = &path[..i + 4];
    if std::path::Path::new(now).is_file() {
        now.to_string()
    } else {
        path
    }
}

impl Apps {
    /// The programs that have windows, on every desktop.
    pub fn programs(&self) -> impl Iterator<Item = &str> {
        self.paths.values().flatten().map(String::as_str)
    }

    /// Regroups after the window list changed.
    pub fn rebuild(&mut self, list: &WindowList) {
        let all = || {
            let there = list.elsewhere.iter().map(|e| (e, self.everywhere));
            let all = list.entries.iter().map(|e| (e, true)).chain(there);
            all.filter(|(e, _)| !self.unwanted.contains(&e.hwnd))
        };
        let live: std::collections::HashSet<Hwnd> = all().map(|(e, _)| e.hwnd).collect();
        // (Of what wasn't known yet is asked again: Windows shows something in place of a window
        // that doesn't answer, whose program is found out when both are there.)
        self.paths.retain(|h, p| live.contains(h) && p.is_some());
        let stood_for: std::collections::HashSet<Hwnd> =
            live.iter().filter_map(|h| toplevel::behind(*h)).collect();
        self.web.retain(|h, _| live.contains(h));
        self.recency.retain(|h, _| live.contains(h));

        let mut groups: HashMap<String, App> = HashMap::new();
        for (e, shown) in all().filter(|(e, _)| !stood_for.contains(&e.hwnd)) {
            let pid = toplevel::program_of(e.hwnd);
            let path = self
                .paths
                .entry(e.hwnd)
                .or_insert_with(|| {
                    pid.and_then(|pid| process::image_path(pid).ok())
                        .map(|p| program_of(current(p)))
                })
                .clone();
            let exe = path.as_deref().map(|p| file_name(p).to_ascii_lowercase());
            let is = |list: &[&str]| exe.as_deref().is_some_and(|e| list.contains(&e));
            let web = self.web.entry(e.hwnd).or_insert_with(|| {
                if !crow_win32::winkey::is_browser(e.hwnd) {
                    return None;
                }
                web_app(&crow_win32::appid::of_window(e.hwnd)?)
            });
            // What isn't told by its program has a key that says so.
            // A web app that is pinned is its shortcut's.
            let cache = &mut self.web_pins;
            let pin = web.as_ref().and_then(|id| {
                web_pin(&self.pins, id, |lnk| {
                    let read = || match crow_win32::files::is_on_fixed_drive(lnk) {
                        true => crow_win32::shortcut::app_id(std::path::Path::new(lnk)),
                        false => None,
                    };
                    cache.entry(lnk.to_string()).or_insert_with(read).clone()
                })
            });
            let path = pin.map(|p| p.path.clone()).or(path);
            let key = match (&path, &*web) {
                _ if pin.is_some() => pin.map(Pin::key).unwrap_or_default(),
                (_, Some(id)) => format!("hwnd:{id}"),
                _ if is(SHARED_HOSTS) => format!("hwnd:{:?}", e.hwnd),
                _ if is(RUNNERS) => format!("hwnd:pid{pid:?}"),
                (Some(p), _) => versions::key(p),
                (None, _) => format!("pid:{pid:?}"),
            };
            let shared = key.starts_with("hwnd:");
            let path = path.filter(|_| !shared);
            let name =
                if let Some(p) = pin {
                    utf16(&p.name)
                } else if shared {
                    let own = web
                        .as_ref()
                        .and_then(|_| crow_win32::appid::name_of_window(e.hwnd));
                    own.map_or_else(|| e.title.clone(), |n| utf16(&n))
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
            let windows = &mut groups
                .entry(key.clone())
                .or_insert_with(|| App {
                    key,
                    path: path.clone(),
                    name,
                    windows: Vec::new(),
                    pinned: false,
                    alone: None,
                })
                .windows;
            if shown {
                windows.push(e.hwnd);
            }
        }

        // Apps that only have windows on other desktops keep their place in the order.
        self.order.retain(|k| groups.contains_key(k));
        groups.retain(|_, a| !a.windows.is_empty());
        for e in &list.entries {
            if let Some(k) = groups.keys().find(|k| groups[*k].windows.contains(&e.hwnd))
                && !self.order.contains(k)
            {
                self.order.push(k.clone());
            }
        }
        // Pinned apps first, in pin order (running or not), then the other running apps.
        let mut items: Vec<App> = self
            .pins
            .iter()
            .map(|pin| {
                let mut app = groups.remove(&pin.key()).unwrap_or_else(|| App {
                    key: pin.key(),
                    path: Some(pin.path.clone()),
                    name: utf16(if pin.name.is_empty() {
                        file_name(&pin.path).trim_end_matches(".exe")
                    } else {
                        &pin.name
                    }),
                    windows: Vec::new(),
                    pinned: true,
                    alone: None,
                });
                app.pinned = true;
                app
            })
            .collect();
        items.extend(self.order.iter().filter_map(|k| groups.remove(k)));
        if self.combine != crow_config::Combine::Always {
            items = items.into_iter().flat_map(|a| self.apart(a)).collect();
        }
        self.items = items;
    }

    /// A button for each window of an app, unless they are kept together.
    fn apart(&self, app: App) -> Vec<App> {
        if app.windows.len() < 2 || self.together.contains(&app.key) {
            return vec![app];
        }
        let one = |h: &Hwnd| App {
            key: app.key.clone(),
            path: app.path.clone(),
            name: app.name.clone(),
            windows: vec![*h],
            pinned: app.pinned,
            alone: Some(*h),
        };
        app.windows.iter().map(one).collect()
    }

    /// Lets the windows of the app with the most buttons share one; false when no app has
    /// several.
    pub fn put_together(&mut self) -> bool {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for a in self.items.iter().filter(|a| a.alone.is_some()) {
            *counts.entry(&a.key).or_default() += 1;
        }
        let most = counts.into_iter().max_by_key(|(k, n)| (*n, *k));
        let Some(key) = most.map(|(k, _)| k.to_string()) else {
            return false;
        };
        self.together.push(key);
        true
    }

    /// Pins or unpins `app` (shared-host windows cannot be pinned). Returns whether the pin
    /// list changed.
    pub fn toggle_pin(&mut self, app: &App) -> bool {
        if app.key.starts_with("hwnd:") || app.key.starts_with("pid:") {
            return false;
        }
        if let Some(i) = self.pins.iter().position(|p| p.key() == app.key) {
            self.pins.remove(i);
            return true;
        }
        let Some(path) = app.path.clone() else {
            return false;
        };
        self.pins.push(Pin {
            path,
            name: String::from_utf16_lossy(&app.name),
        });
        true
    }

    /// Moves the tile at `from` to `to`, within its group: a pinned app among the pins, a
    /// running one among the running ones (the order the dock keeps). `None` when nothing
    /// moved; otherwise whether the pin order changed (and should be saved).
    pub fn move_item(&mut self, from: usize, to: usize) -> Option<bool> {
        let pinned = self.items.get(from)?.pinned;
        if from == to || self.items.get(to)?.pinned != pinned {
            return None;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        let keys: Vec<String> = self
            .items
            .iter()
            .filter(|a| a.pinned == pinned)
            .map(|a| a.key.clone())
            .collect();
        let rank = |k: &str| keys.iter().position(|x| x == k).unwrap_or(usize::MAX);
        if pinned {
            self.pins.sort_by_key(|p| rank(&p.key()));
        } else {
            self.order.sort_by_key(|k| rank(k));
        }
        Some(pinned)
    }

    /// Records that `h` became the foreground window.
    pub fn touch(&mut self, h: Hwnd) {
        self.tick += 1;
        self.recency.insert(h, self.tick);
    }

    /// The app's windows, most recently active first.
    pub fn by_recency(&self, app: &App) -> Vec<Hwnd> {
        let mut w = app.windows.clone();
        w.sort_by_key(|h| core::cmp::Reverse(self.last_used(*h)));
        w
    }

    /// When `h` was last in front (later is larger; 0: not since the dock started).
    pub fn last_used(&self, h: Hwnd) -> u64 {
        self.recency.get(&h).copied().unwrap_or(0)
    }
}

/// Sorts windows for the switcher: the one in front, then the last used ones; those not used
/// yet stay in z-order at the end. Z-order alone puts every always-on-top window first,
/// whatever the user switched from.
pub fn most_recent_first<W: Copy + PartialEq>(
    windows: &mut [W],
    front: Option<W>,
    used: impl Fn(W) -> u64,
) {
    windows.sort_by_key(|w| (Some(*w) != front, core::cmp::Reverse(used(*w))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_web_app_is_its_pinned_shortcut() {
        let pin = |p: &str| Pin {
            path: p.into(),
            name: "x".into(),
        };
        let pins = [
            pin(r"C:\brave.exe"),
            pin(r"C:\a.lnk"),
            pin(r"C:\YouTube.LNK"),
        ];
        let ids = |p: &str| match p {
            r"C:\YouTube.LNK" => Some("Brave._crx_Abc".into()),
            r"C:\a.lnk" => None,
            _ => panic!("no shortcut: {p}"),
        };
        let found = web_pin(&pins, "brave._crx_abc", ids);
        assert_eq!(found, Some(&pins[2]));
        assert_eq!(web_pin(&pins, "brave._crx_def", ids), None);
    }

    fn app(key: &str, pinned: bool) -> App {
        App {
            key: key.into(),
            path: Some(key.into()),
            name: utf16(key),
            windows: Vec::new(),
            pinned,
            alone: None,
        }
    }

    #[test]
    fn switching_starts_from_the_window_in_front() {
        // Z-order: an always-on-top player (1), the editor in front (2), the browser used
        // before it (3), and a window nobody touched (4).
        let used = |w: i32| match w {
            1 => 5,
            2 => 9,
            3 => 8,
            _ => 0,
        };
        let mut w = [1, 2, 3, 4];
        most_recent_first(&mut w, Some(2), used);
        assert_eq!(w, [2, 3, 1, 4]);
        // The one in front is first even when it was never heard of.
        let mut w = [1, 2, 3, 4];
        most_recent_first(&mut w, Some(4), used);
        assert_eq!(w, [4, 2, 3, 1]);
    }

    #[test]
    fn web_apps_are_no_windows_of_the_browser() {
        assert_eq!(web_app("Chrome"), None);
        assert_eq!(web_app("Brave.UserData.Profile1"), None);
        assert!(web_app("Chrome._crx_agimnkijcaahngcdmfeangaknmldooml").is_some());
        assert!(web_app("MSEdge.UserData.Profile1._crx_abc").is_some());
    }

    #[test]
    fn a_helpers_window_is_its_programs() {
        let dir = std::env::temp_dir().join(format!("crowshell-helper-{}", std::process::id()));
        let cef = dir.join(r"bin\cef\cef.win7x64");
        std::fs::create_dir_all(&cef).unwrap();
        let helper = cef
            .join("steamwebhelper.exe")
            .to_string_lossy()
            .into_owned();
        assert_eq!(program_of(helper.clone()), helper);
        std::fs::write(dir.join("steam.exe"), b"").unwrap();
        assert_eq!(program_of(helper), dir.join("steam.exe").to_string_lossy());
        let other = cef.join("other.exe").to_string_lossy().into_owned();
        assert_eq!(program_of(other.clone()), other);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn windows_get_buttons_of_their_own_until_they_share() {
        let h = |v| Hwnd::from_param(v).unwrap();
        let mut a = Apps {
            combine: crow_config::Combine::Never,
            ..Default::default()
        };
        let mut many = app("a", false);
        many.windows = vec![h(1), h(2)];
        let apart = a.apart(many);
        assert_eq!(apart.len(), 2);
        assert_ne!(apart[0].id(), apart[1].id());
        assert_eq!(apart[0].key, apart[1].key);
        a.items = apart;
        assert!(a.put_together());
        let mut many = app("a", false);
        many.windows = vec![h(1), h(2)];
        assert_eq!(a.apart(many).len(), 1);
        a.items.clear();
        assert!(!a.put_together());
    }

    #[test]
    fn moving_stays_in_its_group_and_reorders_the_pins() {
        let mut a = Apps::default();
        for k in ["a", "b", "c"] {
            a.pins.push(Pin {
                path: k.into(),
                name: k.into(),
            });
        }
        a.items = vec![
            app("a", true),
            app("b", true),
            app("c", true),
            app("x", false),
            app("y", false),
        ];
        a.order = vec!["x".into(), "y".into()];
        assert_eq!(a.move_item(0, 2), Some(true));
        let keys: Vec<String> = a.pins.iter().map(|p| p.key()).collect();
        assert_eq!(keys, ["b", "c", "a"]);
        assert_eq!(
            a.move_item(2, 3),
            None,
            "a pin does not move among running apps"
        );
        assert_eq!(a.move_item(4, 3), Some(false));
        assert_eq!(a.order, ["y", "x"]);
    }
}
