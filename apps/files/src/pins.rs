//! Folders pinned to the sidebar, saved one path per line in
//! `%LOCALAPPDATA%\CrowShell\files-pins.txt` (written whole on each change).

use std::path::{Path, PathBuf};

/// At most this many pins (the sidebar does not scroll).
pub const MAX: usize = 10;

fn file() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("CrowShell")
            .join("files-pins.txt"),
    )
}

/// The saved pins, in order (missing or unreadable file: none).
pub fn load() -> Vec<PathBuf> {
    file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|s| parse(&s))
        .unwrap_or_default()
}

/// Pins from the file's text: one path per line, blank lines and repeats skipped (pure).
pub fn parse(s: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for line in s.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let p = PathBuf::from(line);
        if !out.iter().any(|q| same(q, &p)) && out.len() < MAX {
            out.push(p);
        }
    }
    out
}

/// Whether two paths name the same folder (case-insensitive, as Windows compares).
pub fn same(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
}

pub fn save(pins: &[PathBuf]) -> std::io::Result<()> {
    let f = file().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
    if let Some(dir) = f.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text: String = pins.iter().map(|p| format!("{}\n", p.display())).collect();
    let tmp = f.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &f)
}

#[cfg(test)]
mod tests {
    use super::{MAX, parse};
    use std::path::PathBuf;

    #[test]
    fn parses_skipping_blanks_and_repeats() {
        let p = parse("C:\\Games\n\n  D:\\Music  \nc:\\games\n");
        assert_eq!(p, [PathBuf::from("C:\\Games"), PathBuf::from("D:\\Music")]);
        let many: String = (0..20).map(|i| format!("C:\\f{i}\n")).collect();
        assert_eq!(parse(&many).len(), MAX);
    }
}
