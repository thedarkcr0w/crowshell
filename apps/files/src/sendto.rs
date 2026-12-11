//! Two of Explorer's menus: "Send to" (the desktop, a zip file, drives, and what is in
//! Windows' SendTo folder) and "New" (the kinds of documents that programs registered).

use std::path::{Path, PathBuf};

use crow_win32::files;
use crow_win32::registry::{self, Key, Kind, Root};

/// Where files can be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A shortcut on the desktop.
    Desktop,
    Zip,
    /// Copied into a folder or drive.
    Folder(PathBuf),
    /// Opened with a program.
    Program(PathBuf),
}

/// What "Send to" offers, with its names.
pub fn targets(drives: &[files::Drive]) -> Vec<(String, Target)> {
    let mut out = vec![
        ("Desktop (shortcut)".to_string(), Target::Desktop),
        ("Zip file".to_string(), Target::Zip),
    ];
    if let Some(d) = files::known_folder(files::Known::Documents) {
        out.push(("Documents".into(), Target::Folder(d.into())));
    }
    let dir = std::env::var_os("APPDATA").map(PathBuf::from);
    let dir = dir.map(|d| d.join(r"Microsoft\Windows\SendTo"));
    let list = dir.and_then(|d| std::fs::read_dir(d).ok());
    for e in list.into_iter().flatten().flatten() {
        let p = e.path();
        let ext = p.extension().map(|x| x.to_string_lossy().to_lowercase());
        // The others are Windows' own (a mail, the fax), and need Explorer.
        if ext.as_deref() != Some("lnk") {
            continue;
        }
        let Some(to) = files::link_target(&p) else {
            continue;
        };
        let name = p.file_stem().map(|s| s.to_string_lossy().into_owned());
        let target = if to.is_dir() {
            Target::Folder(to)
        } else if to.is_file() {
            Target::Program(to)
        } else {
            continue;
        };
        out.push((name.unwrap_or_default(), target));
    }
    let home = std::env::var("SystemDrive").unwrap_or_default();
    for d in drives {
        let letter = d.root.trim_end_matches('\\');
        if d.total.is_none() || letter.eq_ignore_ascii_case(&home) {
            continue;
        }
        let name = match d.label.as_str() {
            "" => letter.to_string(),
            l => format!("{l} ({letter})"),
        };
        out.push((name, Target::Folder(PathBuf::from(&d.root))));
    }
    out
}

/// Puts shortcuts to files on the desktop: how many.
pub fn to_desktop(items: &[PathBuf]) -> Result<usize, String> {
    let desktop = files::known_folder(files::Known::Desktop).ok_or("There is no desktop")?;
    shortcuts(items, Path::new(&desktop)).map(|v| v.len())
}

/// Makes shortcuts to files in a folder: where they are.
pub fn shortcuts(items: &[PathBuf], folder: &Path) -> Result<Vec<PathBuf>, String> {
    let mut made = Vec::new();
    for p in items {
        let name = match p.file_name() {
            Some(n) => n.to_string_lossy().into_owned(),
            // A drive.
            None => p.display().to_string().replace([':', '\\'], ""),
        };
        made.push(shortcut(p, folder, &format!("{name} - Shortcut"))?);
    }
    Ok(made)
}

/// Makes a shortcut of a name in a folder: where it is.
pub fn shortcut(to: &Path, folder: &Path, name: &str) -> Result<PathBuf, String> {
    let lnk = crate::fileops::unique(folder, name, "lnk");
    let dir = to.parent().filter(|_| to.is_file());
    let what = crow_win32::shortcut::Shortcut {
        target: to.to_string_lossy().into_owned(),
        dir: dir.map(|d| d.display().to_string()).unwrap_or_default(),
        ..Default::default()
    };
    crow_win32::shortcut::create(&lnk, &what).map_err(|e| e.message())?;
    Ok(lnk)
}

/// What a new document begins with.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Start {
    Nothing,
    Data(Vec<u8>),
    File(PathBuf),
}

/// A kind of document that "New" makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    /// "Word document".
    pub name: String,
    /// Without the dot.
    pub ext: String,
    start: Start,
}

impl Template {
    /// Makes one in `dir`.
    pub fn make(&self, dir: &Path) -> std::io::Result<PathBuf> {
        use std::io::Write;
        let p = crate::fileops::unique(dir, &format!("New {}", self.name), &self.ext);
        let data = match &self.start {
            Start::Nothing => Vec::new(),
            Start::Data(d) => d.clone(),
            Start::File(f) => std::fs::read(f)?,
        };
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)?;
        f.write_all(&data)?;
        Ok(p)
    }
}

/// What a ShellNew key says.
fn start_of(key: &Key, ext: &str) -> Option<Start> {
    let values = registry::values(key).ok()?;
    let find = |name: &str| {
        let mut all = values.iter();
        all.find(|v| v.name.eq_ignore_ascii_case(name))
    };
    if let Some(d) = find("Data") {
        return Some(Start::Data(match d.kind {
            Kind::Text | Kind::Expand => d.text().into_bytes(),
            _ => d.data.clone(),
        }));
    }
    if let Some(f) = find("FileName") {
        let f = crow_win32::startup::expand_env(&f.text());
        let root = std::env::var("SystemRoot").unwrap_or_default();
        let user = std::env::var("APPDATA").unwrap_or_default();
        let places = [
            PathBuf::from(&f),
            Path::new(&root).join("ShellNew").join(&f),
            Path::new(&user)
                .join(r"Microsoft\Windows\Templates")
                .join(&f),
        ];
        let mut there = places
            .into_iter()
            .filter(|p| p.is_absolute() && p.is_file());
        return there.next().map(Start::File);
    }
    // A zip file that is really empty is none.
    if find("NullFile").is_some() && ext != "zip" {
        return Some(Start::Nothing);
    }
    None
}

/// The kinds of documents there are, by name. Takes a moment: worker threads.
pub fn templates() -> Vec<Template> {
    let classes = Key::new(Root::ClassesRoot, "");
    let mut out: Vec<Template> = Vec::new();
    for k in registry::keys(&classes).unwrap_or_default() {
        let Some(ext) = k.name.strip_prefix('.') else {
            continue;
        };
        let ext = ext.to_lowercase();
        if !k.keys || ["lnk", "txt", "library-ms", "contact"].contains(&ext.as_str()) {
            continue;
        }
        let key = classes.child(&k.name);
        // Directly, or under the program it belongs to.
        let start = start_of(&key.child("ShellNew"), &ext).or_else(|| {
            let program = registry::value(&key, "").ok()??.text();
            if program.is_empty() {
                return None;
            }
            start_of(&key.child(&program).child("ShellNew"), &ext)
        });
        if let Some(start) = start {
            let name = files::type_name(&format!("x.{ext}"), false);
            out.push(Template {
                name: name.unwrap_or_else(|| format!("{} file", ext.to_uppercase())),
                ext,
                start,
            });
        }
    }
    out.sort_by_key(|t| t.name.to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads only.
    #[test]
    fn documents_and_places() {
        let _com = crow_win32::com::init_sta().unwrap();
        for t in templates() {
            println!("{} .{} {:?}", t.name, t.ext, t.start);
            assert!(!t.ext.contains('.'));
        }
        let all = targets(&[files::Drive {
            root: "Q:\\".into(),
            label: "Stick".into(),
            free: Some(1),
            total: Some(2),
        }]);
        assert!(all.contains(&("Stick (Q:)".into(), Target::Folder("Q:\\".into()))));
    }

    #[test]
    fn new_documents() {
        let d = std::env::temp_dir().join(format!("crow-new-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let t = Template {
            name: "Note".into(),
            ext: "nt".into(),
            start: Start::Data(b"hi".to_vec()),
        };
        assert_eq!(t.make(&d).unwrap(), d.join("New Note.nt"));
        assert_eq!(t.make(&d).unwrap(), d.join("New Note (2).nt"));
        assert_eq!(std::fs::read(d.join("New Note.nt")).unwrap(), b"hi");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
