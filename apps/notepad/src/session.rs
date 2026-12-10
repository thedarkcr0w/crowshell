//! What Notepad remembers: the tabs, where one was in them, what is not saved, the files that
//! were open lately. In `%LOCALAPPDATA%\CrowShell\notepad` (`CROWSHELL_NOTEPAD_DIR` puts it
//! elsewhere, for checks): `session`, and `tab-N.txt` with the unsaved text of tab N.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crow_win32::saving;

use crate::file::{Encoding, Eol};
use crate::text::Text;

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Tab {
    pub id: u64,
    pub path: Option<PathBuf>,
    pub encoding: Option<Encoding>,
    pub eol: Option<Eol>,
    pub caret: usize,
    pub anchor: usize,
    pub top: usize,
    /// `tab-N.txt` has its text.
    pub stored: bool,
    /// When its file was written last, as far as was known.
    pub stamp: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub wrap: bool,
    pub numbers: bool,
    pub size: f32,
    /// The font, if not the usual one.
    pub font: Option<String>,
    /// The language words are looked up in (empty: the user's own), if they are at all.
    pub spell: Option<String>,
    pub active: usize,
    pub recent: Vec<PathBuf>,
    pub tabs: Vec<Tab>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            wrap: true,
            numbers: false,
            size: crate::view::DEFAULT_SIZE,
            font: None,
            spell: None,
            active: 0,
            recent: Vec::new(),
            tabs: Vec::new(),
        }
    }
}

/// Where it is all kept. With administrator rights it is kept apart: that is another Notepad.
pub fn folder() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("CROWSHELL_NOTEPAD_DIR") {
        return Some(d.into());
    }
    let name = if crow_win32::elevation::elevated() {
        "notepad-admin"
    } else {
        "notepad"
    };
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(Path::new(&local).join("CrowShell").join(name))
}

impl Session {
    pub fn parse(s: &str) -> Self {
        let mut out = Self::default();
        for line in s.lines() {
            let Some((k, v)) = line.split_once('=') else {
                if line.trim() == "[tab]" {
                    out.tabs.push(Tab::default());
                }
                continue;
            };
            let on = v == "1";
            match (k, out.tabs.last_mut()) {
                ("wrap", None) => out.wrap = on,
                ("numbers", None) => out.numbers = on,
                ("size", None) => {
                    out.size = v
                        .parse()
                        .ok()
                        .filter(|s| crate::view::SIZES.contains(s))
                        .unwrap_or(out.size)
                }
                ("font", None) => out.font = Some(v.into()),
                ("spell", None) => out.spell = Some(v.into()),
                ("active", None) => out.active = v.parse().unwrap_or(0),
                ("recent", None) => out.recent.push(PathBuf::from(v)),
                ("id", Some(t)) => t.id = v.parse().unwrap_or(0),
                ("path", Some(t)) => t.path = Some(PathBuf::from(v)),
                ("encoding", Some(t)) => t.encoding = Encoding::by_name(v),
                ("eol", Some(t)) => t.eol = Eol::by_name(v),
                ("caret", Some(t)) => t.caret = v.parse().unwrap_or(0),
                ("anchor", Some(t)) => t.anchor = v.parse().unwrap_or(0),
                ("top", Some(t)) => t.top = v.parse().unwrap_or(0),
                ("stored", Some(t)) => t.stored = on,
                ("stamp", Some(t)) => {
                    let n = v.parse().ok();
                    t.stamp = n.and_then(|n| UNIX_EPOCH.checked_add(Duration::from_nanos(n)));
                }
                _ => {}
            }
        }
        out.tabs.retain(|t| t.id != 0);
        out
    }

    pub fn to_text(&self) -> String {
        let mut s = format!(
            "wrap={}\nnumbers={}\nsize={}\nactive={}\n",
            u8::from(self.wrap),
            u8::from(self.numbers),
            self.size,
            self.active
        );
        if let Some(f) = &self.font {
            s.push_str(&format!("font={f}\n"));
        }
        if let Some(l) = &self.spell {
            s.push_str(&format!("spell={l}\n"));
        }
        for p in &self.recent {
            s.push_str(&format!("recent={}\n", p.display()));
        }
        for t in &self.tabs {
            s.push_str(&format!("[tab]\nid={}\n", t.id));
            if let Some(p) = &t.path {
                s.push_str(&format!("path={}\n", p.display()));
            }
            if let Some(e) = t.encoding {
                s.push_str(&format!("encoding={}\n", e.name()));
            }
            if let Some(e) = t.eol {
                s.push_str(&format!("eol={}\n", e.name()));
            }
            s.push_str(&format!(
                "caret={}\nanchor={}\ntop={}\nstored={}\n",
                t.caret,
                t.anchor,
                t.top,
                u8::from(t.stored)
            ));
            let stamp = t.stamp.and_then(|s| s.duration_since(UNIX_EPOCH).ok());
            if let Some(d) = stamp {
                s.push_str(&format!("stamp={}\n", d.as_nanos()));
            }
        }
        s
    }

    /// What was kept. Texts the list of tabs does not tell of (it is damaged, or the PC went
    /// off before it was written) are tabs of their own.
    pub fn load(dir: &Path) -> Self {
        let b = std::fs::read(dir.join("session")).unwrap_or_default();
        let mut out = Self::parse(&String::from_utf8_lossy(&b));
        let mut texts: Vec<u64> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name();
                let n = name.to_str()?.strip_prefix("tab-")?.strip_suffix(".txt")?;
                n.parse().ok().filter(|&n| n != 0 && n < u64::MAX)
            })
            .collect();
        texts.sort_unstable();
        for id in texts {
            match out.tabs.iter_mut().find(|t| t.id == id) {
                Some(t) => t.stored = true,
                None => out.tabs.push(Tab {
                    id,
                    stored: true,
                    ..Tab::default()
                }),
            }
        }
        out
    }
}

pub fn tab_file(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("tab-{id}.txt"))
}

/// Something to keep. `seq` goes up with each: nothing older takes the place of newer.
pub struct Job {
    pub seq: u64,
    pub session: Session,
    pub texts: Vec<(u64, Text)>,
}

/// The newest session that was written, and the newest text of each tab.
static LAST: Mutex<(u64, BTreeMap<u64, u64>)> = Mutex::new((0, BTreeMap::new()));

impl Job {
    /// Writes what is in it and removes the texts of tabs that are gone.
    pub fn run(self, dir: &Path) -> std::io::Result<()> {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(dir)?;
        for (id, t) in &self.texts {
            if last.1.get(id).is_some_and(|&s| s > self.seq) {
                continue;
            }
            saving::whole(&tab_file(dir, *id), |f| {
                t.pieces().try_for_each(|p| f.write_all(p.as_bytes()))
            })?;
            last.1.insert(*id, self.seq);
        }
        if self.seq < last.0 {
            return Ok(());
        }
        let s = self.session.to_text();
        saving::whole_with(&dir.join("session"), s.as_bytes())?;
        last.0 = self.seq;
        let keep: HashMap<PathBuf, ()> = self
            .session
            .tabs
            .iter()
            .filter(|t| t.stored)
            .map(|t| (tab_file(dir, t.id), ()))
            .collect();
        for e in std::fs::read_dir(dir)?.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("tab-") && name.ends_with(".txt") && !keep.contains_key(&p) {
                let _ = std::fs::remove_file(p);
            }
        }
        Ok(())
    }
}

/// Leaves files for the Notepad that is open already.
pub fn ask(dir: &Path, files: &[PathBuf]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let s: String = files.iter().map(|p| format!("{}\n", p.display())).collect();
    let file = dir.join(format!("open-{}.txt", std::process::id()));
    saving::whole_with(&file, s.as_bytes())
}

/// The files others left to be opened.
pub fn asked(dir: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("open-") && name.ends_with(".txt") {
            let s = std::fs::read_to_string(e.path()).unwrap_or_default();
            v.extend(s.lines().map(PathBuf::from));
            let _ = std::fs::remove_file(e.path());
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_back() {
        let s = Session {
            wrap: false,
            spell: Some("en-US".into()),
            numbers: true,
            size: 18.0,
            font: Some("Courier New".into()),
            active: 1,
            recent: vec![r"C:\a=b.txt".into()],
            tabs: vec![
                Tab {
                    id: 3,
                    path: Some(r"C:\x y.txt".into()),
                    encoding: Some(Encoding::Utf16Le),
                    eol: Some(Eol::Lf),
                    caret: 12,
                    anchor: 3,
                    top: 5,
                    stored: false,
                    stamp: UNIX_EPOCH.checked_add(Duration::new(1_790_000_000, 123_456_700)),
                },
                Tab {
                    id: 4,
                    stored: true,
                    ..Tab::default()
                },
            ],
        };
        assert_eq!(Session::parse(&s.to_text()), s);
        assert_eq!(Session::parse("nonsense\nsize=900\n"), Session::default());
    }

    #[test]
    fn keeps_texts() {
        let dir = std::env::temp_dir().join(format!("crow-notepad-test-{}", std::process::id()));
        let tab = |id| Tab {
            id,
            stored: true,
            ..Tab::default()
        };
        let job = |seq, tabs: Vec<Tab>, text: &str| Job {
            seq,
            texts: tabs.iter().map(|t| (t.id, Text::from(text))).collect(),
            session: Session {
                tabs,
                ..Session::default()
            },
        };
        job(5, vec![tab(1), tab(2)], "first").run(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(tab_file(&dir, 2)).unwrap(), "first");
        job(4, vec![tab(1)], "older").run(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(tab_file(&dir, 1)).unwrap(), "first");
        job(6, vec![tab(1)], "newer").run(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(tab_file(&dir, 1)).unwrap(), "newer");
        assert!(!tab_file(&dir, 2).exists());
        assert_eq!(Session::load(&dir).tabs, [tab(1)]);
        // Without the list of tabs, their texts are still there.
        for damaged in [&b"\0\0\0\0"[..], b"[tab]\nid=1\nstored=0\n\xFF\xFE"] {
            std::fs::write(dir.join("session"), damaged).unwrap();
            assert_eq!(Session::load(&dir).tabs, [tab(1)]);
        }
        std::fs::remove_file(dir.join("session")).unwrap();
        assert_eq!(Session::load(&dir).tabs, [tab(1)]);
        ask(&dir, &[r"C:\one.txt".into(), r"C:\two.txt".into()]).unwrap();
        assert_eq!(asked(&dir).len(), 2);
        assert!(asked(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
