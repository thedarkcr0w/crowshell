//! Groups of folders whose contents show together, as Windows 7's libraries did. Kept in
//! `%LOCALAPPDATA%\CrowShell\files-groups`, one folder a line: the group's name, a tab, the
//! path.

use std::path::{Path, PathBuf};

/// The "folder" that shows a group is this and its name.
const PLACE: &str = "crow:Group\\";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub folders: Vec<PathBuf>,
}

impl Group {
    pub fn place(&self) -> PathBuf {
        PathBuf::from(format!("{PLACE}{}", self.name))
    }
}

/// The name of the group a "folder" shows, if it does.
pub fn name_of(p: &Path) -> Option<&str> {
    p.to_str()?.strip_prefix(PLACE)
}

fn file() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join("files-groups"))
}

fn parse(text: &str) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for (name, path) in text.lines().filter_map(|l| l.split_once('\t')) {
        let path = PathBuf::from(path);
        match out.iter_mut().find(|g| g.name == name) {
            Some(g) if g.folders.contains(&path) => {}
            Some(g) => g.folders.push(path),
            None => out.push(Group {
                name: name.into(),
                folders: vec![path],
            }),
        }
    }
    out
}

pub fn load() -> Vec<Group> {
    let text = file().and_then(|f| std::fs::read_to_string(f).ok());
    parse(&text.unwrap_or_default())
}

pub fn save(all: &[Group]) -> std::io::Result<()> {
    let f = file().ok_or_else(|| std::io::Error::other("no folder for it"))?;
    if let Some(dir) = f.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut text = String::new();
    for g in all {
        for p in &g.folders {
            text.push_str(&format!("{}\t{}\n", g.name, p.display()));
        }
    }
    let tmp = f.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, f)
}

/// Adds a folder to a group, or makes a group of it.
pub fn add(all: &mut Vec<Group>, name: Option<&str>, folder: &Path) {
    let folder = folder.to_path_buf();
    if let Some(g) = all.iter_mut().find(|g| Some(g.name.as_str()) == name) {
        if !g.folders.contains(&folder) {
            g.folders.push(folder);
        }
        return;
    }
    let base = crate::fileops::file_name(&folder).replace(['\t', '\\'], " ");
    let mut names = (1..).map(|n| match n {
        1 => base.clone(),
        n => format!("{base} {n}"),
    });
    let name = names.find(|n| !all.iter().any(|g| g.name == *n));
    all.push(Group {
        name: name.unwrap_or(base),
        folders: vec![folder],
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_of_folders() {
        let all = parse("Music\tC:\\a\nMusic\tD:\\b\nMusic\tC:\\a\njunk\nWork\tC:\\w\n");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].folders.len(), 2);
        assert_eq!(name_of(&all[0].place()), Some("Music"));
        assert_eq!(name_of(Path::new("C:\\Music")), None);
        let mut all = all;
        add(&mut all, Some("Work"), Path::new("C:\\x"));
        add(&mut all, None, Path::new("C:\\other\\Music"));
        assert_eq!(all[1].folders.len(), 2);
        assert_eq!(all[2].name, "Music 2");
    }
}
