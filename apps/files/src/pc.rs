//! Places that only hold others: This PC with its drives, and another computer ("\\server")
//! with the folders it shares. Nothing in them is a file: it can be opened and no more.

use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;

use crow_win32::{Win, shares};

use crate::listing::Entry;
use crate::{Model, folder_label, listing, phone};

/// This PC, as the "folder" shown.
pub const THIS_PC: &str = "crow:ThisPC";

pub fn is_this_pc(p: &Path) -> bool {
    p.as_os_str() == THIS_PC
}

/// "\\server", without a folder of it.
pub fn is_server(p: &Path) -> bool {
    let s = p.to_string_lossy();
    let Some(name) = s.strip_prefix(r"\\").map(|n| n.trim_end_matches('\\')) else {
        return false;
    };
    !name.is_empty() && !name.contains(['\\', '/', '?', ':', '*']) && name != "."
}

/// The computer that a folder on the network is on: "\\server" for "\\server\x\y".
pub fn server_of(p: &Path) -> Option<PathBuf> {
    let s = p.to_string_lossy();
    let name = s.strip_prefix(r"\\")?.split('\\').next()?;
    let server = PathBuf::from(format!(r"\\{name}"));
    is_server(&server).then_some(server)
}

/// Whether a place only holds others.
pub fn holds_places(p: &Path) -> bool {
    is_this_pc(p) || is_server(p)
}

/// What is above a folder that has no parent on its disk.
pub fn above(p: &Path) -> Option<PathBuf> {
    match p.to_string_lossy().starts_with(r"\\") {
        true => server_of(p).filter(|s| s != p),
        false => Some(THIS_PC.into()),
    }
}

/// Asks a computer what it shares, on a thread: it may not be there.
pub fn read(win: Win, msg: u32, dir: PathBuf) -> phone::Reading {
    let (tx, rx) = channel();
    let d = dir.clone();
    let spawned = std::thread::Builder::new()
        .name("files-network".into())
        .spawn(move || {
            let name = d.to_string_lossy().trim_end_matches('\\').to_string();
            let found = shares::of(&name).map(|v| {
                let one = |s: shares::Share| Entry {
                    path: PathBuf::from(format!(r"{name}\{}", s.name)),
                    name: s.name,
                    is_dir: true,
                    ..Default::default()
                };
                v.into_iter().map(one).collect()
            });
            let done = match found {
                Ok(v) => tx.send(phone::Msg::Found(v)).map(|_| Ok(())),
                Err(e) => Ok(Err(e.message().trim().to_string())),
            };
            if let Ok(done) = done {
                let _ = tx.send(phone::Msg::Done(done));
            }
            win.post(msg, 0, 0);
        });
    if let Err(e) = spawned {
        eprintln!("the network isn't asked: {e}");
    }
    phone::Reading { dir, rx }
}

impl Model {
    pub(crate) fn in_this_pc(&self) -> bool {
        is_this_pc(&self.cwd)
    }

    /// The drives, and phones.
    pub(crate) fn read_this_pc(&self) -> Vec<Entry> {
        let drives = self.drives.iter().filter(|d| {
            // As in the sidebar.
            !self.options.hide_empty || d.total.is_some()
        });
        let drive = |d: &crow_win32::files::Drive| {
            let letter = d.root.trim_end_matches('\\');
            let name = match d.label.as_str() {
                "" => format!("Local Disk ({letter})"),
                l => format!("{l} ({letter})"),
            };
            Entry {
                name,
                path: d.root.clone().into(),
                is_dir: true,
                size: d.total,
                ..Default::default()
            }
        };
        let phone = |name: &String| Entry {
            name: name.clone(),
            path: phone::place(name),
            is_dir: true,
            ..Default::default()
        };
        let drives = drives.map(drive);
        drives.chain(self.phones.iter().map(phone)).collect()
    }

    /// What there is to say of a drive.
    pub(crate) fn drive_text(&self, e: &Entry) -> String {
        let mut all = self.drives.iter();
        let drive = all.find(|d| Path::new(&d.root) == e.path);
        match drive.map(|d| d.free) {
            Some(Some(free)) => format!("{} free", listing::size_text(free)),
            Some(None) => "Nothing in it".into(),
            None => String::new(),
        }
    }

    /// The parts of a path on the network: the computer, and the rest.
    pub(crate) fn network_crumb(&self, prefix: &str) -> Option<(String, PathBuf, String)> {
        let server = server_of(Path::new(prefix))?;
        let share = prefix.rsplit('\\').next()?.to_string();
        Some((folder_label(&server), server, share))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_and_what_is_above() {
        let p = Path::new;
        assert!(is_server(p(r"\\nas")) && is_server(p(r"\\nas\")) && is_server(p(r"\\10.0.0.2")));
        assert!(!is_server(p(r"\\nas\x")) && !is_server(p(r"\\?")) && !is_server(p(r"\\")));
        assert!(!is_server(p(r"C:\")) && !is_server(p(r"\\.")) && !is_server(p("nas")));
        assert_eq!(above(p(r"C:\")), Some(THIS_PC.into()));
        assert_eq!(above(p(r"\\nas\x")), Some(r"\\nas".into()));
        assert_eq!(above(p(r"\\nas")), None);
        assert_eq!(above(p(r"\\?\C:\")), None);
    }

    #[test]
    fn drives_are_no_files() {
        let mut m = Model::empty().unwrap();
        m.drives = vec![crow_win32::files::Drive {
            root: "Q:\\".into(),
            label: "Stick".into(),
            free: Some(3 << 30),
            total: Some(8 << 30),
        }];
        m.open_dir(THIS_PC.into(), false);
        assert_eq!(m.entries.len(), 1);
        assert_eq!(m.entries[0].name, "Stick (Q:)");
        assert_eq!(m.drive_text(&m.entries[0].clone()), "3.00 GB free");
        // Selected, but nothing to delete, copy or drag.
        m.select_all();
        assert!(m.selection().is_empty());
        m.select_only(0);
        assert!(m.selection().is_empty() && m.selected_entry().is_some());
    }
}
