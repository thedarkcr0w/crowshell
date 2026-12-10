//! Which fans are set by us now, and what they did before: written down before a fan is set
//! for the first time, so that whoever finds the note can give the fan back, should the
//! process that set it have died. `%LOCALAPPDATA%\CrowShell\fans-set`.

use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Default)]
pub struct Ledger {
    /// `None`: only in memory (tests).
    file: Option<PathBuf>,
    fans: BTreeMap<String, String>,
}

fn path() -> Option<PathBuf> {
    Some(crate::folder()?.join("fans-set"))
}

impl Ledger {
    /// The one everybody shares.
    pub fn open() -> Self {
        let file = path();
        let text = file
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default();
        Self {
            file,
            fans: parse(&text),
        }
    }

    /// Nobody's.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Fans are set by us, as far as the file says.
    pub fn any() -> bool {
        // The file is gone when there are none.
        path().is_some_and(|p| p.exists()) && !Self::open().is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.fans.is_empty()
    }

    pub fn ids(&self) -> Vec<String> {
        self.fans.keys().cloned().collect()
    }

    /// What a fan did before it was set by us, if it is.
    pub fn before(&self, id: &str) -> Option<&str> {
        self.fans.get(id).map(String::as_str)
    }

    /// Notes that a fan is about to be set. Not noted, it must not be.
    pub fn note(&mut self, id: &str, before: &str) -> std::io::Result<()> {
        self.fans.insert(id.into(), before.into());
        let r = self.save();
        if r.is_err() {
            self.fans.remove(id);
        }
        r
    }

    /// A fan was given back.
    pub fn strike(&mut self, id: &str) {
        if self.fans.remove(id).is_some()
            && let Err(e) = self.save()
        {
            eprintln!("fans: can't write the note about them: {e}");
        }
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        if self.fans.is_empty() {
            return match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let lines = self.fans.iter().map(|(id, b)| format!("{id} = {b}\n"));
        crate::write(file, &lines.collect::<String>())
    }
}

fn parse(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(id, b)| (id.trim().to_string(), b.trim().to_string()))
        .filter(|(id, _)| !id.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_and_strikes() {
        let dir = std::env::temp_dir().join(format!("crow-fans-{}", std::process::id()));
        let file = dir.join("fans-set");
        let mut l = Ledger {
            file: Some(file.clone()),
            ..Ledger::default()
        };
        l.note("a", "80 63 1").unwrap();
        l.note("b", "").unwrap();
        let read = parse(&std::fs::read_to_string(&file).unwrap());
        assert_eq!(read, l.fans);
        assert_eq!(l.before("b"), Some(""));
        l.strike("a");
        l.strike("a");
        l.strike("b");
        assert!(l.is_empty() && !file.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unwritable_means_not_set() {
        // A folder where the file should be.
        let dir = std::env::temp_dir().join(format!("crow-fans-x-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("f")).unwrap();
        let mut l = Ledger {
            file: Some(dir.join("f")),
            ..Ledger::default()
        };
        assert!(l.note("a", "x").is_err());
        assert!(l.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
