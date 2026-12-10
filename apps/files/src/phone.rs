//! Phones and cameras that are no drives, as folders: `crow:phone\Pixel 9\Internal
//! storage\DCIM` (`crow_win32::mtp`). They can be looked at, and files copied out and in;
//! nothing on one is renamed or deleted from here.
//!
//! Asking one takes a moment, so a folder's contents arrive piece by piece from a thread.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crow_win32::fileinfo::long;
use crow_win32::mtp::{DEVICE, Object, Phone};
use crow_win32::{Win, eject};

use crate::archive::{Fail, On, clean};
use crate::listing::Entry;

/// Where all of them are.
pub const ROOT: &str = "crow:phone";

pub fn is_phone(p: &Path) -> bool {
    p.as_os_str().to_string_lossy().starts_with(ROOT)
}

/// Whether files can be put there: a storage of one, or a folder in it.
pub fn takes(p: &Path) -> bool {
    is_phone(p) && p.components().count() >= 3
}

/// The place of one.
pub fn place(name: &str) -> PathBuf {
    Path::new(ROOT).join(name)
}

/// What is plugged in: names (no two the same) and how to open each.
pub fn all() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for p in eject::phones() {
        let name = clean(&p.name.replace(['/', '\\'], "-")).unwrap_or_else(|| "Phone".into());
        let free = (2..)
            .map(|n| format!("{name} ({n})"))
            .find(|n| out.iter().all(|o| o.0 != *n));
        let name = match out.iter().any(|o| o.0 == name) {
            true => free.unwrap_or(name),
            false => name,
        };
        out.push((name, p.path));
    }
    out
}

/// The ids of what was listed, by path: finding something by its name takes long.
static KNOWN: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

fn remember(p: &Path, id: &str) {
    if let Ok(mut k) = KNOWN.lock() {
        let k = k.get_or_insert_with(HashMap::new);
        if k.len() > 200_000 {
            k.clear();
        }
        k.insert(key(p), id.into());
    }
}

fn known(p: &Path) -> Option<String> {
    KNOWN.lock().ok()?.as_ref()?.get(&key(p)).cloned()
}

/// The name of something on one, as a name of a file here.
fn name_of(o: &Object) -> Option<String> {
    clean(&o.name.replace(['/', '\\'], "_"))
}

fn words(e: crow_win32::Error) -> Fail {
    Fail::Other(match e.message().trim() {
        "" => "It doesn't answer".into(),
        m => m.into(),
    })
}

/// Opens the one a path is on. (It must be unlocked, and set to transfer files.)
fn open(p: &Path) -> Result<Phone, Fail> {
    let name = p.components().nth(1);
    let name = name.map(|n| n.as_os_str().to_string_lossy().into_owned());
    let of = all().into_iter().find(|a| Some(&a.0) == name.as_ref());
    let gone = || Fail::Other("It isn't connected any more".into());
    let (_, path) = of.ok_or_else(gone)?;
    Phone::open(&path).map_err(words)
}

/// The id of a folder or file.
fn find(phone: &Phone, p: &Path) -> Result<String, Fail> {
    if p.components().count() <= 2 {
        return Ok(DEVICE.into());
    }
    if let Some(id) = known(p) {
        return Ok(id);
    }
    let gone = || Fail::Other("That isn't on it any more".into());
    let parent = p.parent().ok_or_else(gone)?;
    let dir = find(phone, parent)?;
    let mut found = None;
    phone
        .children(&dir, &mut |o| {
            if let Some(name) = name_of(&o) {
                remember(&parent.join(&name), &o.id);
                if key(&parent.join(&name)) == key(p) {
                    found = Some(o.id);
                }
            }
            found.is_none()
        })
        .map_err(words)?;
    found.ok_or_else(gone)
}

/// A folder being read.
pub struct Reading {
    pub dir: PathBuf,
    pub rx: Receiver<Msg>,
}

pub enum Msg {
    Found(Vec<Entry>),
    /// That was all, or why there is no more.
    Done(Result<(), String>),
}

fn entry(dir: &Path, o: &Object) -> Option<Entry> {
    let name = name_of(o)?;
    Some(Entry {
        path: dir.join(&name),
        is_dir: o.is_dir,
        size: (!o.is_dir).then_some(o.size),
        modified: o.modified,
        name,
        ..Default::default()
    })
}

/// Starts reading a folder; `msg` is posted to `win` with each piece.
pub fn read(win: Win, msg: u32, dir: PathBuf) -> Reading {
    let (tx, rx) = channel();
    let d = dir.clone();
    let spawned = std::thread::Builder::new()
        .name("files-phone".into())
        .spawn(move || {
            let _com = crow_win32::com::init_sta();
            let tell = |m: Msg| {
                let there = tx.send(m).is_ok();
                win.post(msg, 0, 0);
                there
            };
            let r = list(&d, &tell);
            tell(Msg::Done(r.map_err(|e| e.words())));
        });
    if let Err(e) = spawned {
        eprintln!("phone not read: {e}");
    }
    Reading { dir, rx }
}

fn list(dir: &Path, tell: &dyn Fn(Msg) -> bool) -> Result<(), Fail> {
    const EVERY: Duration = Duration::from_millis(200);
    let phone = open(dir)?;
    let id = find(&phone, dir)?;
    let mut batch = Vec::new();
    let mut at = Instant::now();
    phone
        .children(&id, &mut |o| {
            if let Some(e) = entry(dir, &o) {
                remember(&e.path, &o.id);
                batch.push(e);
            }
            if at.elapsed() < EVERY {
                return true;
            }
            at = Instant::now();
            // Nobody listens any more: that is enough.
            tell(Msg::Found(std::mem::take(&mut batch)))
        })
        .map_err(words)?;
    tell(Msg::Found(batch));
    Ok(())
}

/// The folder with all that is connected.
pub fn devices() -> Vec<Entry> {
    all()
        .into_iter()
        .map(|(name, _)| Entry {
            path: place(&name),
            is_dir: true,
            name,
            ..Default::default()
        })
        .collect()
}

/// Files that are to be copied from one.
pub struct Load {
    phone: Phone,
    /// Ids, and where they go below the folder copied to.
    files: Vec<(String, PathBuf, Object)>,
    folders: Vec<PathBuf>,
}

impl Load {
    /// Looks at what there is to copy.
    pub fn of(items: &[PathBuf]) -> Result<Self, Fail> {
        let first = items.first().ok_or(Fail::Stopped)?;
        let mut load = Self {
            phone: open(first)?,
            files: Vec::new(),
            folders: Vec::new(),
        };
        for p in items {
            let parent = p.parent().unwrap_or(p);
            let dir = find(&load.phone, parent)?;
            let mut one = None;
            load.phone
                .children(&dir, &mut |o| {
                    let same = name_of(&o).is_some_and(|n| key(&parent.join(n)) == key(p));
                    if same {
                        one = Some(o);
                    }
                    one.is_none()
                })
                .map_err(words)?;
            if let Some(o) = one {
                load.add(o, PathBuf::new())?;
            }
        }
        Ok(load)
    }

    fn add(&mut self, o: Object, below: PathBuf) -> Result<(), Fail> {
        let Some(name) = name_of(&o) else {
            return Ok(());
        };
        let path = below.join(name);
        if !o.is_dir {
            self.files.push((o.id.clone(), path, o));
            return Ok(());
        }
        // Nothing is that deep but a riddle.
        if path.components().count() > 60 {
            return Ok(());
        }
        self.folders.push(path.clone());
        let mut inside = Vec::new();
        self.phone
            .children(&o.id, &mut |o| {
                inside.push(o);
                true
            })
            .map_err(words)?;
        for o in inside {
            self.add(o, path.clone())?;
        }
        Ok(())
    }

    /// How many files, and how big they are.
    pub fn amount(&self) -> (u64, u64) {
        let bytes = self.files.iter().map(|f| f.2.size).sum();
        (self.files.len() as u64, bytes)
    }

    /// Copies them into a folder.
    pub fn copy(&self, to: &Path, on: &mut On<'_>) -> Result<(), Fail> {
        for f in &self.folders {
            std::fs::create_dir_all(long(&to.join(f)))?;
        }
        for (id, path, o) in &self.files {
            let mut f = File::create(free_place(long(&to.join(path))))?;
            let whole = self
                .phone
                .copy_out(id, &mut f, &mut |n| on(n, path))
                .map_err(words)?;
            if !whole {
                return Err(Fail::Stopped);
            }
            let unix = o
                .modified
                .and_then(|t| t.checked_sub(116_444_736_000_000_000));
            if let Some(t) = unix {
                let t = std::time::UNIX_EPOCH + Duration::from_nanos(t.saturating_mul(100));
                let _ = f.set_modified(t);
            }
            if !on(0, path) {
                return Err(Fail::Stopped);
            }
        }
        Ok(())
    }
}

/// Copies files and folders into a folder of one. A name that is taken there gets a number:
/// nothing is replaced.
pub fn send(items: &[PathBuf], dest: &Path, on: &mut On<'_>) -> Result<(), Fail> {
    let phone = open(dest)?;
    let dir = find(&phone, dest)?;
    for p in items {
        send_one(&phone, p, &dir, on)?;
    }
    Ok(())
}

fn send_one(phone: &Phone, p: &Path, dir: &str, on: &mut On<'_>) -> Result<(), Fail> {
    let m = std::fs::symlink_metadata(long(p))?;
    if m.is_symlink() {
        return Ok(());
    }
    let name = crate::fileops::file_name(p);
    let mut there: Vec<(String, bool, String)> = Vec::new();
    phone
        .children(dir, &mut |o| {
            there.push((o.name.to_lowercase(), o.is_dir, o.id));
            true
        })
        .map_err(words)?;
    let taken = |n: &str| there.iter().find(|t| t.0 == n.to_lowercase());
    if m.is_dir() {
        let id = match taken(&name) {
            Some((_, true, id)) => id.clone(),
            Some(_) => return Err(Fail::Other(format!("There is a file called {name}"))),
            None => phone.make_folder(dir, &name).map_err(words)?,
        };
        let all = std::fs::read_dir(long(p))?.flatten();
        for e in all {
            send_one(phone, &e.path(), &id, on)?;
        }
        return Ok(());
    }
    let name = free_name(&name, &|n| taken(n).is_some());
    let mut f = File::open(long(p))?;
    let whole = phone
        .write(dir, &name, m.len(), &mut f, &mut |n| on(n, p))
        .map_err(words)?;
    match whole {
        true => Ok(()),
        false => Err(Fail::Stopped),
    }
}

/// Two files may be called the same: on a phone, or only here. The second gets another name.
fn free_place(place: PathBuf) -> PathBuf {
    let (Some(dir), Some(name)) = (place.parent(), place.file_name()) else {
        return place;
    };
    let name = name.to_string_lossy();
    dir.join(free_name(&name, &|n| dir.join(n).exists()))
}

/// "a.txt", "a (2).txt" and so on. (Pure; unit tested.)
fn free_name(name: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    (1u64..)
        .map(|n| match n {
            1 => name.to_string(),
            n => format!("{stem} ({n}){ext}"),
        })
        .find(|n| !taken(n))
        .unwrap_or_else(|| name.to_string())
}

/// The pictures on one: what is in the camera's folder of each storage.
pub fn pictures(name: &str) -> Result<Vec<PathBuf>, Fail> {
    let root = place(name);
    let phone = open(&root)?;
    let folder = |dir: &Path, only: &dyn Fn(&Object) -> bool| -> Result<Vec<PathBuf>, Fail> {
        let id = find(&phone, dir)?;
        let mut out = Vec::new();
        phone
            .children(&id, &mut |o| {
                if let Some(name) = name_of(&o).filter(|_| only(&o)) {
                    remember(&dir.join(&name), &o.id);
                    out.push(dir.join(name));
                }
                true
            })
            .map_err(words)?;
        Ok(out)
    };
    let mut out = Vec::new();
    for storage in folder(&root, &|o| o.is_dir)? {
        let camera = folder(&storage, &|o| {
            o.is_dir && o.name.eq_ignore_ascii_case("DCIM")
        })?;
        for dcim in camera {
            out.extend(folder(&dcim, &|o| !o.name.starts_with('.'))?);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_of_phones() {
        let p = place("Pixel 9").join("Internal storage").join("DCIM");
        assert!(is_phone(&p) && is_phone(Path::new(ROOT)));
        assert!(!is_phone(Path::new(r"C:\crow:phone")));
        assert!(takes(&p) && !takes(&place("Pixel 9")));
        assert_eq!(p.parent().unwrap().file_name().unwrap(), "Internal storage");
        // Nothing is found on one that isn't there.
        assert!(matches!(open(&p), Err(Fail::Other(_))));
    }

    #[test]
    fn names_that_are_taken() {
        let taken = |n: &str| ["a.txt", "a (2).txt", "b"].contains(&n);
        assert_eq!(free_name("a.txt", &taken), "a (3).txt");
        assert_eq!(free_name("b", &taken), "b (2)");
        assert_eq!(free_name("c.txt", &taken), "c.txt");
        let d = std::env::temp_dir().join(format!("crow-place-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("IMG_1.HEIC"), "x").unwrap();
        assert_eq!(free_place(d.join("IMG_1.heic")), d.join("IMG_1 (2).heic"));
        assert_eq!(free_place(d.join("IMG_2.heic")), d.join("IMG_2.heic"));
        std::fs::remove_dir_all(&d).unwrap();
        let o = Object {
            id: "1".into(),
            name: "a/b:c".into(),
            is_dir: false,
            size: 3,
            modified: None,
        };
        assert_eq!(name_of(&o).as_deref(), Some("a_b_c"));
        let e = entry(Path::new(r"crow:phone\x\y"), &o).unwrap();
        assert_eq!((e.size, e.is_dir), (Some(3), false));
    }
}
