//! The conversations so far: one file each in `%LOCALAPPDATA%\CrowShell\agent\history`,
//! which never leave this PC.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crow_agent::chat::{self, Message, Who};
use crow_agent::config;

/// This many are kept.
const KEPT: usize = 50;

pub fn dir() -> PathBuf {
    config::dir().join("history")
}

/// Where a conversation that begins now is kept.
pub fn new_path(dir: &Path) -> PathBuf {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    dir.join(format!("{now:014}.json"))
}

/// The files of conversations, the newest first.
fn files(dir: &Path) -> Vec<PathBuf> {
    let ours = |p: &PathBuf| {
        p.extension().is_some_and(|e| e == "json")
            && p.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.len() == 14 && s.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(ours)
        .collect();
    v.sort_unstable_by(|a, b| b.cmp(a));
    v
}

pub fn save(path: &Path, messages: &[Message]) {
    if messages.is_empty() {
        return;
    }
    if let Err(e) = config::write(path, &chat::save(messages)) {
        eprintln!("the conversation is not kept: {e}");
        return;
    }
    if let Some(d) = path.parent() {
        for old in files(d).iter().skip(KEPT) {
            let _ = std::fs::remove_file(old);
        }
    }
}

pub fn load(path: &Path) -> Option<Vec<Message>> {
    chat::load(&std::fs::read_to_string(path).ok()?)
}

/// What a conversation is called: how it began.
pub fn title(messages: &[Message]) -> String {
    let first = messages.iter().find(|m| m.who == Who::User);
    let t = first.map_or("", |m| m.text.trim());
    match t.char_indices().nth(40) {
        Some((i, _)) => format!("{}\u{2026}", t[..i].trim_end()),
        None => t.to_string(),
    }
}

/// The latest conversations: where they are, and what they are called.
pub fn latest(dir: &Path, most: usize) -> Vec<(PathBuf, String)> {
    files(dir)
        .into_iter()
        .filter_map(|p| {
            let t = title(&load(&p)?);
            Some((p, t))
        })
        .take(most)
        .collect()
}

/// Forgets all of them.
pub fn clear(dir: &Path) {
    for f in files(dir) {
        let _ = std::fs::remove_file(f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_and_forgets() {
        let d = std::env::temp_dir().join(format!("crow-history-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("notes.json"), "mine").unwrap();
        let m = |t: &str| vec![Message::new(Who::User, t), Message::new(Who::Helper, "ok")];
        save(&d.join("00000000000001.json"), &m("first"));
        let long = "a question that is far longer than what fits into a menu";
        save(&d.join("00000000000002.json"), &m(long));
        std::fs::write(d.join("00000000000003.json"), "broken").unwrap();
        let l = latest(&d, 10);
        assert_eq!(l.len(), 2);
        assert!(l[0].1.starts_with("a question") && l[0].1.ends_with('\u{2026}'));
        assert_eq!(load(&l[1].0).unwrap(), m("first"));
        for i in 10..10 + KEPT as u32 + 5 {
            save(&d.join(format!("{i:014}.json")), &m("x"));
        }
        assert_eq!(files(&d).len(), KEPT);
        clear(&d);
        assert!(files(&d).is_empty());
        // Nothing else.
        assert!(d.join("notes.json").exists());
        assert_eq!(new_path(&d).file_stem().unwrap().len(), 14);
        let _ = std::fs::remove_dir_all(d);
    }
}
