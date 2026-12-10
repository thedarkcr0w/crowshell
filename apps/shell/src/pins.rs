//! Apps pinned to the dock, stored as one `path<TAB>name` line per app in
//! `%LOCALAPPDATA%\CrowShell\pins.txt` (user settings stay per user, spec §2).
//!
//! Pins are executables. A pinned app starts by opening its executable, so shortcut arguments
//! (for example a browser profile) are not kept yet.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub path: String,
    pub name: String,
}

impl Pin {
    pub fn key(&self) -> String {
        crow_win32::versions::key(&self.path)
    }
}

fn file() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("CrowShell")
            .join("pins.txt"),
    )
}

pub fn parse(text: &str) -> Vec<Pin> {
    // Files saved by Notepad or PowerShell may start with a byte order mark.
    text.trim_start_matches('\u{FEFF}')
        .lines()
        .filter_map(|l| {
            let (path, name) = l.split_once('\t').unwrap_or((l, ""));
            let path = path.trim();
            (!path.is_empty()).then(|| Pin {
                path: path.to_string(),
                name: name.trim().to_string(),
            })
        })
        .collect()
}

pub fn format(pins: &[Pin]) -> String {
    pins.iter()
        .map(|p| format!("{}\t{}\n", p.path, p.name.replace(['\t', '\n'], " ")))
        .collect()
}

pub fn load() -> Vec<Pin> {
    file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| parse(&t))
        .unwrap_or_default()
}

/// Where those are now that an update moved to another folder: whether any was. Asks Windows
/// for the Store apps: on a thread, and it needs COM.
pub fn follow(pins: &mut [Pin]) -> bool {
    use crow_win32::{packages, versions};
    let mut any = false;
    for p in pins.iter_mut().filter(|p| versions::is_gone(&p.path)) {
        if let Some(now) = versions::now(&p.path).or_else(|| packages::program_now(&p.path)) {
            p.path = now;
            any = true;
        }
    }
    any
}

/// Pins one more, where the dock reads them from.
pub fn add(pin: Pin) {
    let mut pins = load();
    if !pins.iter().any(|p| p.key() == pin.key()) {
        pins.push(pin);
        save(&pins);
    }
}

pub fn save(pins: &[Pin]) {
    let Some(f) = file() else { return };
    if let Some(dir) = f.parent()
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        eprintln!("pins not saved: {e}");
        return;
    }
    if let Err(e) = std::fs::write(&f, format(pins)) {
        eprintln!("pins not saved: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let pins = vec![
            Pin {
                path: r"C:\Program Files\App\app.exe".into(),
                name: "App".into(),
            },
            Pin {
                path: r"C:\x\tool.exe".into(),
                name: "Tab\there".into(),
            },
        ];
        let back = parse(&format(&pins));
        assert_eq!(back[0], pins[0]);
        assert_eq!(back[1].name, "Tab here");
    }

    #[test]
    fn ignores_a_byte_order_mark() {
        let p = parse("\u{FEFF}C:\\a.exe\tA\n");
        assert_eq!(p[0].path, "C:\\a.exe");
    }

    #[test]
    fn tolerates_blank_and_nameless_lines() {
        let p = parse("\n  \nC:\\a.exe\n");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].name, "");
    }
}
