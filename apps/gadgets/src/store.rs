//! The gadgets on the desktop, kept in `%LOCALAPPDATA%\CrowShell\gadgets.ini`: a section for
//! each gadget, its kind in brackets. `CROWSHELL_GADGETS_FILE` names another file (checks).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::gadget::Kind;
use crate::place::Place;

/// A gadget's own settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Opts(BTreeMap<String, String>);

impl Opts {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        self.0.insert(key.into(), value.into());
    }

    pub fn remove(&mut self, key: &str) {
        self.0.remove(key);
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn number(&self, key: &str) -> Option<f32> {
        let n: f32 = self.get(key)?.parse().ok()?;
        n.is_finite().then_some(n)
    }

    pub fn is_on(&self, key: &str, default: bool) -> bool {
        match self.get(key) {
            Some("yes") => true,
            Some("no") => false,
            _ => default,
        }
    }

    pub fn set_on(&mut self, key: &str, on: bool) {
        self.set(key, if on { "yes" } else { "no" });
    }
}

/// The sizes a gadget can have, in percent.
pub const SIZES: [(u32, &str); 3] = [(100, "Small"), (140, "Medium"), (180, "Large")];
/// How solid it can be, in percent.
pub const OPACITIES: [u8; 5] = [100, 80, 60, 40, 20];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    /// `None` until it has been put somewhere.
    pub place: Option<Place>,
    /// Percent.
    pub size: u32,
    /// Percent.
    pub opacity: u8,
    /// Above all windows.
    pub top: bool,
    pub opts: Opts,
}

impl Item {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            place: None,
            size: 100,
            opacity: 100,
            top: false,
            opts: Opts::default(),
        }
    }

    fn read(&mut self, k: &str, v: &str) {
        match k {
            "place" => self.place = Place::parse(v),
            "size" => {
                if let Some(n) = v.parse().ok().filter(|n| (50..=400).contains(n)) {
                    self.size = n;
                }
            }
            "opacity" => {
                if let Some(n) = v.parse().ok().filter(|n| (10..=100).contains(n)) {
                    self.opacity = n;
                }
            }
            "top" => self.top = v == "yes",
            _ => self.opts.set(k, v),
        }
    }
}

#[derive(Default)]
pub struct Store {
    /// Each with an id that lasts as long as the process.
    pub items: Vec<(u32, Item)>,
    /// What goes for all of them ("[desktop]").
    pub desktop: Opts,
    /// Sections this version does not know, kept as they are.
    unknown: String,
    next: u32,
    /// There is a file that could not be read: it is not written over.
    unread: bool,
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    // Spaces at the ends would be lost with the line's.
    if out.starts_with(' ') {
        out.replace_range(..1, "\\s");
    }
    if out.ends_with(' ') {
        out.replace_range(out.len() - 1.., "\\s");
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('s') => out.push(' '),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

impl Store {
    /// What the file begins with.
    pub const HEAD: &str = "# CrowShell's gadgets.";

    pub fn path() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("CROWSHELL_GADGETS_FILE") {
            return Some(p.into());
        }
        Some(
            PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                .join("CrowShell")
                .join("gadgets.ini"),
        )
    }

    pub fn load() -> Self {
        Self::path()
            .map(|p| Self::load_from(&p))
            .unwrap_or_default()
    }

    fn load_from(p: &Path) -> Self {
        let mut tries = 0;
        loop {
            match std::fs::read(p) {
                Ok(b) => return Self::parse(&String::from_utf8_lossy(&b)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
                // Somebody has it open (a backup, a virus scanner): not for long.
                Err(_) if tries < 10 => tries += 1,
                Err(e) => {
                    eprintln!("{}: {e}", p.display());
                    return Self {
                        unread: true,
                        ..Self::default()
                    };
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        // Whether the section being read is one we know.
        let mut known = None;
        let mut desktop = false;
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let line = line.trim();
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                let kind = Kind::from_key(name);
                known = Some(kind.is_some());
                desktop = name == "desktop";
                if desktop {
                    known = Some(true);
                    continue;
                }
                if let Some(kind) = kind {
                    s.add(Item::new(kind));
                    continue;
                }
            }
            match known {
                Some(false) => {
                    s.unknown.push_str(line);
                    s.unknown.push('\n');
                }
                Some(true) if desktop => {
                    if let Some((k, v)) = line.split_once('=') {
                        s.desktop.set(k.trim(), unescape(v.trim()));
                    }
                }
                Some(true) => {
                    if let (Some((k, v)), Some((_, item))) =
                        (line.split_once('='), s.items.last_mut())
                    {
                        item.read(k.trim(), &unescape(v.trim()));
                    }
                }
                None => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        let mut out = format!("{}\n", Self::HEAD);
        if !self.desktop.0.is_empty() {
            out.push_str("\n[desktop]\n");
            for (k, v) in &self.desktop.0 {
                out.push_str(&format!("{k} = {}\n", escape(v)));
            }
        }
        for (_, i) in &self.items {
            out.push_str(&format!("\n[{}]\n", i.kind.key()));
            let mut line = |k: &str, v: &str| out.push_str(&format!("{k} = {}\n", escape(v)));
            if let Some(p) = &i.place {
                line("place", &p.to_text());
            }
            line("size", &i.size.to_string());
            line("opacity", &i.opacity.to_string());
            line("top", if i.top { "yes" } else { "no" });
            for (k, v) in &i.opts.0 {
                line(k, v);
            }
        }
        if !self.unknown.is_empty() {
            out.push('\n');
            out.push_str(&self.unknown);
        }
        out
    }

    pub fn save(&self) {
        if self.unread {
            return eprintln!("gadgets not saved: what there was could not be read");
        }
        let r = Self::path()
            .ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))
            .and_then(|p| {
                if let Some(dir) = p.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                crow_win32::saving::whole_with(&p, self.to_text().as_bytes())
            });
        if let Err(e) = r {
            eprintln!("gadgets not saved: {e}");
        }
    }

    /// Adds a gadget and returns its id.
    pub fn add(&mut self, item: Item) -> u32 {
        self.next += 1;
        self.items.push((self.next, item));
        self.next
    }

    pub fn get(&self, id: u32) -> Option<&Item> {
        self.items.iter().find(|(i, _)| *i == id).map(|(_, x)| x)
    }

    /// Replaces a gadget's entry and saves, if it changed.
    pub fn update(&mut self, id: u32, item: &Item) {
        if let Some((_, x)) = self.items.iter_mut().find(|(i, _)| *i == id)
            && x != item
        {
            *x = item.clone();
            self.save();
        }
    }

    pub fn remove(&mut self, id: u32) {
        self.items.retain(|(i, _)| *i != id);
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_back_as_it_was_kept() {
        let mut s = Store::default();
        let mut note = Item::new(Kind::Note);
        note.opts.set("text", " two\\three\r\nlines = 4 \n[clock] ");
        note.opacity = 60;
        note.place = Place::parse("GSM5B09#5&2c&0&UID123|right|24|top|-8");
        assert!(note.place.is_some());
        s.add(note.clone());
        let mut clock = Item::new(Kind::Clock);
        clock.size = 140;
        clock.top = true;
        s.add(clock.clone());
        let back = Store::parse(&s.to_text());
        assert_eq!(back.items, vec![(1, note), (2, clock)]);
    }

    #[test]
    fn what_cannot_be_read_is_not_written_over() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = std::env::temp_dir().join(format!("crow-gadgets-{}.ini", std::process::id()));
        std::fs::write(&p, b"[clock]\nface = \xFF\xFE\n").unwrap();
        assert_eq!(Store::load_from(&p).items.len(), 1);
        let mine = std::fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&p)
            .unwrap();
        assert!(Store::load_from(&p).unread);
        drop(mine);
        let _ = std::fs::remove_file(&p);
        assert!(!Store::load_from(&p).unread);
        assert_eq!(
            Store::parse("[picture]\nw = NaN\n").items[0]
                .1
                .opts
                .number("w"),
            None
        );
    }

    #[test]
    fn keeps_what_it_does_not_know() {
        let s = Store::parse("[radio]\nstation = 3\n[clock]\nsize = 9000\nface = night\n");
        assert_eq!(s.items.len(), 1);
        assert_eq!(s.items[0].1.size, 100);
        assert_eq!(s.items[0].1.opts.get("face"), Some("night"));
        let again = Store::parse(&s.to_text());
        assert_eq!(again.unknown.trim(), "[radio]\nstation = 3");
    }

    #[test]
    fn what_goes_for_all_is_no_gadget() {
        let s = Store::parse("[desktop]\nlock = yes\n[clock]\nface = night\n");
        assert_eq!(s.items.len(), 1);
        let again = Store::parse(&s.to_text());
        assert!(again.desktop.is_on("lock", false));
        assert_eq!(again.items.len(), 1);
    }
}
