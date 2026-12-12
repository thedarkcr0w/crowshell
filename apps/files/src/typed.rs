//! What was typed into the path bar, kept as Explorer kept its typed paths: the last 25, the
//! newest first, in `%LOCALAPPDATA%\CrowShell\files-typed`. Down in the path bar shows them
//! under it; Down and Up go through them, Enter or a click goes there, Esc puts back what was
//! there before. (Pure but for the file; unit tested.)

use std::path::PathBuf;

/// How many are kept, and shown at once.
pub const MOST: usize = 25;
pub const SHOWN: usize = 12;
/// A line of the list, DIPs.
pub const ROW_H: f32 = 30.0;

#[derive(Default)]
pub struct Typed {
    /// The newest first.
    pub list: Vec<String>,
    /// The line chosen while the list is open.
    pub at: Option<usize>,
    /// What the path bar had before a line was chosen.
    before: String,
}

fn file() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join("files-typed"))
}

/// The lines of the file.
fn parse(text: &str) -> Vec<String> {
    let lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    lines.take(MOST).map(String::from).collect()
}

impl Typed {
    /// Reads them again (another window may have added some); the list is closed.
    pub fn load(&mut self) {
        self.at = None;
        if cfg!(test) {
            return; // the user's stay as they are
        }
        let text = file().and_then(|f| std::fs::read_to_string(f).ok());
        self.list = parse(&text.unwrap_or_default());
    }

    /// `text` led somewhere: it is the newest, once.
    pub fn remember(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.list.retain(|t| !t.eq_ignore_ascii_case(text));
        self.list.insert(0, text.to_string());
        self.list.truncate(MOST);
        self.at = None;
        if cfg!(test) {
            return;
        }
        let Some(f) = file() else { return };
        if let Some(dir) = f.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            eprintln!("what was typed isn't kept: {e}");
            return;
        }
        let mut text = self.list.join("\r\n");
        text.push_str("\r\n");
        if let Err(e) = crow_win32::saving::whole_with(&f, text.as_bytes()) {
            eprintln!("what was typed isn't kept: {e}");
        }
    }

    /// Down (`down`) or Up while the path bar has `now`: the line to show in it, if another.
    pub fn step(&mut self, down: bool, now: &str) -> Option<String> {
        let last = self.list.len().checked_sub(1)?;
        let at = match (self.at, down) {
            (None, _) => {
                self.before = now.to_string();
                0
            }
            (Some(i), true) => (i + 1).min(last),
            // Above the first: the list closes, the text is as it was.
            (Some(0), false) => return self.close(),
            (Some(i), false) => i - 1,
        };
        self.at = Some(at);
        self.list.get(at).cloned()
    }

    /// Esc: the list closes; what was in the path bar before, if a line was chosen.
    pub fn close(&mut self) -> Option<String> {
        self.at.take()?;
        Some(std::mem::take(&mut self.before))
    }

    /// The first line shown, so that the chosen one is seen.
    pub fn first_shown(&self) -> usize {
        self.at.map_or(0, |a| a.saturating_sub(SHOWN - 1))
    }

    /// How many lines are shown.
    pub fn rows(&self) -> usize {
        self.list.len().min(SHOWN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_first_once() {
        let mut t = Typed::default();
        for p in ["C:\\a", "D:\\b", "c:\\A", "  ", "cmd"] {
            t.remember(p);
        }
        assert_eq!(t.list, ["cmd", "c:\\A", "D:\\b"]);
        for i in 0..40 {
            t.remember(&format!("E:\\{i}"));
        }
        assert_eq!(t.list.len(), MOST);
        assert_eq!(t.list[0], "E:\\39");
        assert_eq!(parse("a\r\n\r\n  b  \n"), ["a", "b"]);
        assert_eq!(parse(&"x\n".repeat(100)).len(), MOST);
    }

    #[test]
    fn down_and_up_go_through_them() {
        let mut t = Typed::default();
        assert_eq!(t.step(true, "here"), None, "nothing typed yet");
        t.list = vec!["a".into(), "b".into(), "c".into()];
        assert_eq!(t.step(true, "here").as_deref(), Some("a"));
        assert_eq!(t.step(true, "a").as_deref(), Some("b"));
        assert_eq!(t.step(true, "b").as_deref(), Some("c"));
        assert_eq!(t.step(true, "c").as_deref(), Some("c"), "the last stays");
        assert_eq!(t.step(false, "c").as_deref(), Some("b"));
        assert_eq!(t.step(false, "b").as_deref(), Some("a"));
        assert_eq!(
            t.step(false, "a").as_deref(),
            Some("here"),
            "back to what was there"
        );
        assert_eq!(t.at, None);
        t.step(true, "there");
        assert_eq!(t.close().as_deref(), Some("there"));
        assert_eq!(t.close(), None, "closed already");
    }

    #[test]
    fn the_chosen_line_is_seen() {
        let mut t = Typed {
            list: (0..20).map(|i| i.to_string()).collect(),
            ..Default::default()
        };
        assert_eq!((t.rows(), t.first_shown()), (SHOWN, 0));
        t.at = Some(SHOWN - 1);
        assert_eq!(t.first_shown(), 0);
        t.at = Some(15);
        assert_eq!(t.first_shown(), 15 + 1 - SHOWN);
    }
}
