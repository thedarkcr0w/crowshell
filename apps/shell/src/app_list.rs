//! Reading the installed apps and their icons in a process of its own.
//!
//! The shell's Applications folder brings half of the Start menu into the process that reads it
//! (Windows.UI.Xaml, StartTileData, the state repository: 33 MB of memory and 60 modules that
//! are never unloaded), for a list that is read once. So the dock starts itself as
//! `crowshell --list-apps <px>` or `--app-icons <px> <app id>...`, which write what they find to
//! their standard output and end, and Windows takes all of it back.
//!
//! The format, per app, little endian: name and parsing name (each a `u32` length and UTF-8),
//! the icon's width and height (`u32`; zero without one) and its premultiplied BGRA pixels.

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;

use crow_render::kept::{self, Sheet};
use crow_win32::shell::{self, AppEntry, Bgra};

/// `CREATE_NO_WINDOW`: no console of its own (debug builds are console programs).
/// <https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags>
const NO_WINDOW: u32 = 0x0800_0000;
/// More than any name or icon is; a length above this means the output is not ours.
const MAX_TEXT: u32 = 64 * 1024;
const MAX_SIDE: u32 = 1024;

const KEPT: &str = "apps";

pub const LIST: &str = "--list-apps";
pub const ICONS: &str = "--app-icons";

/// Calls `each` for every installed app, icons at `px` pixels. Reads them here if the other
/// process cannot be started. Slow: for worker threads with a COM apartment.
pub fn installed(px: u32, mut each: impl FnMut(AppEntry)) -> crow_win32::Result<()> {
    let mut n = 0;
    let r = from_helper(&[LIST.to_string(), px.to_string()], |a| {
        n += 1;
        each(a);
    });
    match r {
        Ok(()) if n > 0 => Ok(()),
        r => {
            eprintln!("app list: {r:?} after {n} apps; reading it in this process");
            // Apps already listed are skipped by whoever lists them.
            everything(px, each)
        }
    }
}

/// Every installed app. Windows' list of them is kept by Explorer: while that doesn't run,
/// what is installed is missing from it, and what was removed is still there. So the Start
/// menu's folders are looked at, too.
pub fn everything(px: u32, mut each: impl FnMut(AppEntry)) -> crow_win32::Result<()> {
    let mut names = std::collections::HashSet::new();
    shell::installed_apps(px, |a| {
        let path = std::path::Path::new(&a.parsing);
        if path.is_absolute() && !path.exists() {
            return;
        }
        // One of Windows' may have the name of one of ours.
        if !crow_win32::instead::stands_for_app(&a.parsing) {
            names.insert(a.name.to_lowercase());
        }
        each(a);
    })?;
    for (name, parsing) in crate::programs::startable() {
        if names.insert(name.to_lowercase()) {
            each(AppEntry {
                icon: crow_win32::files::icon(&parsing, px),
                name,
                parsing,
            });
        }
    }
    Ok(())
}

/// The apps that were installed the last time, with icons of `px` pixels: a `note` is the name,
/// and the `name` the parsing name.
pub fn kept(px: u32) -> Option<Arc<Sheet>> {
    Sheet::open(KEPT, &px.to_string()).filter(|s| !s.items().is_empty())
}

/// Whether so many apps are missing from a list that Windows is more likely not ready yet (its
/// services come up while the user signs in) than that they were removed: a quarter of them,
/// or every Store app. Told by their parsing names. (Pure; unit tested.)
pub fn too_few<'a>(old: impl Iterator<Item = &'a str>, new: impl Iterator<Item = &'a str>) -> bool {
    let count = |(all, store), id: &str| (all + 1, store + usize::from(id.contains('!')));
    let (old, old_store) = old.fold((0usize, 0), count);
    let (new, new_store) = new.fold((0usize, 0), count);
    let missing = old.saturating_sub(new);
    missing >= 5 && missing * 4 >= old || old_store >= 5 && new_store == 0
}

/// Keeps the installed apps for the next time.
pub fn keep(px: u32, all: &[AppEntry]) {
    let item = |a: &AppEntry| {
        let icon = a.icon.clone().unwrap_or_default();
        kept::Item {
            name: a.parsing.clone(),
            note: a.name.clone(),
            width: icon.width,
            height: icon.height,
            data: icon.data,
        }
    };
    let all: Vec<kept::Item> = all.iter().map(item).collect();
    kept::keep_items(KEPT, &px.to_string(), &all);
}

/// What was installed is compared with what there was, as it comes: usually all of it is the
/// same, and then none of it needs to be in memory.
#[derive(Default)]
pub struct News<'a> {
    before: Option<&'a Sheet>,
    /// So many were as before.
    same: usize,
    /// All of them, once one was not.
    all: Option<Vec<AppEntry>>,
}

impl<'a> News<'a> {
    pub fn since(before: Option<&'a Sheet>) -> Self {
        Self {
            before,
            ..Default::default()
        }
    }

    pub fn add(&mut self, a: AppEntry) {
        if let Some(all) = &mut self.all {
            return all.push(a);
        }
        let before = self.before.and_then(|s| entry(s, self.same));
        if before.is_some_and(|b| b == a) {
            self.same += 1;
        } else {
            let mut all = self.those_before();
            all.push(a);
            self.all = Some(all);
        }
    }

    fn those_before(&self) -> Vec<AppEntry> {
        let entries = self
            .before
            .map(|s| (0..self.same).filter_map(|i| entry(s, i)));
        entries.into_iter().flatten().collect()
    }

    /// All that there is now, if it isn't what there was.
    pub fn end(self) -> Option<Vec<AppEntry>> {
        if self.all.is_none() && self.before.is_some_and(|s| s.items().len() > self.same) {
            return Some(self.those_before()); // the last ones are gone
        }
        self.all
    }
}

fn entry(s: &Sheet, i: usize) -> Option<AppEntry> {
    let held = s.items().get(i)?;
    let icon = match held.width {
        0 => None,
        _ => {
            let p = s.pixels(i)?;
            Some(Bgra {
                width: p.width,
                height: p.height,
                data: p.data,
            })
        }
    };
    Some(AppEntry {
        name: held.note.clone(),
        parsing: held.name.clone(),
        icon,
    })
}

/// The icons of apps by their app user model id, `px` pixels, in no particular order; apps
/// without one are left out. Slow: for worker threads.
pub fn icons(px: u32, ids: &[String]) -> io::Result<Vec<(String, Bgra)>> {
    let mut args = vec![ICONS.to_string(), px.to_string()];
    args.extend(ids.iter().cloned());
    let mut found = Vec::new();
    from_helper(&args, |a| found.extend(a.icon.map(|i| (a.parsing, i))))?;
    Ok(found)
}

/// The icon of one app by its app user model id, read in this process.
pub fn icon(px: u32, id: &str) -> Option<Bgra> {
    crow_win32::files::thumbnail(&format!("shell:AppsFolder\\{id}"), px)
}

/// Runs this program with `args` and calls `each` for everything it writes.
pub fn from_helper(args: &[String], mut each: impl FnMut(AppEntry)) -> io::Result<()> {
    let mut helper = Command::new(std::env::current_exe()?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .creation_flags(NO_WINDOW)
        .spawn()?;
    let mut r = Ok(());
    if let Some(out) = helper.stdout.take() {
        let mut out = BufReader::new(out);
        loop {
            match read(&mut out) {
                Ok(Some(a)) => each(a),
                Ok(None) => break,
                Err(e) => {
                    r = Err(e);
                    break;
                }
            }
        }
    }
    // Its output is closed (dropped above) or at its end: it is about to end, too.
    let status = helper.wait()?;
    r?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("ended with {status}")))
    }
}

/// `--list-apps <px>`: writes the installed apps.
pub fn write_list(px: u32) -> crow_win32::Result<i32> {
    let mut out = BufWriter::new(io::stdout().lock());
    let mut r = Ok(());
    everything(px, |a| {
        if r.is_ok() {
            r = write(&mut out, &a);
        }
    })?;
    Ok(finish(r.and_then(|()| out.flush())))
}

/// `--app-icons <px> <app id>...`: writes those apps, without names.
pub fn write_icons(px: u32, ids: &[String]) -> crow_win32::Result<i32> {
    let mut out = BufWriter::new(io::stdout().lock());
    let mut r = Ok(());
    for id in ids {
        let a = AppEntry {
            name: String::new(),
            parsing: id.clone(),
            icon: icon(px, id),
        };
        r = r.and_then(|()| write(&mut out, &a));
    }
    Ok(finish(r.and_then(|()| out.flush())))
}

/// The exit code. The dock that asked may be gone, and its end of the pipe with it.
fn finish(r: io::Result<()>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("app list not written: {e}");
            1
        }
    }
}

/// Writes one app (or any picture) the way [`from_helper`] reads it.
pub fn write(out: &mut impl Write, a: &AppEntry) -> io::Result<()> {
    for text in [&a.name, &a.parsing] {
        out.write_all(&(text.len() as u32).to_le_bytes())?;
        out.write_all(text.as_bytes())?;
    }
    let none = Bgra::default();
    let icon = a.icon.as_ref().unwrap_or(&none);
    out.write_all(&icon.width.to_le_bytes())?;
    out.write_all(&icon.height.to_le_bytes())?;
    out.write_all(&icon.data)
}

/// The next app; `None` at the end.
fn read(from: &mut impl Read) -> io::Result<Option<AppEntry>> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
    let mut first = [0u8; 4];
    // The end is only the end between two apps.
    let mut got = 0;
    while got < 4 {
        match from.read(&mut first[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let name = text(from, u32::from_le_bytes(first))?;
    let len = number(from)?;
    let parsing = text(from, len)?;
    let (width, height) = (number(from)?, number(from)?);
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(bad("icon size"));
    }
    let mut data = vec![0u8; (width * height * 4) as usize];
    from.read_exact(&mut data)?;
    let icon = (width > 0 && height > 0).then_some(Bgra {
        width,
        height,
        data,
    });
    return Ok(Some(AppEntry {
        name,
        parsing,
        icon,
    }));

    fn number(from: &mut impl Read) -> io::Result<u32> {
        let mut b = [0u8; 4];
        from.read_exact(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    fn text(from: &mut impl Read, len: u32) -> io::Result<String> {
        if len > MAX_TEXT {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "text length"));
        }
        let mut b = vec![0u8; len as usize];
        from.read_exact(&mut b)?;
        String::from_utf8(b).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, icon: Option<Bgra>) -> AppEntry {
        AppEntry {
            name: name.into(),
            parsing: format!("id of {name}"),
            icon,
        }
    }

    #[test]
    fn a_list_is_not_believed_when_most_of_it_is_gone() {
        let list = |apps: usize, store: usize| -> Vec<String> {
            let apps = (0..apps).map(|i| format!("{i}.exe"));
            apps.chain((0..store).map(|i| format!("{i}_x!App")))
                .collect()
        };
        let too_few = |old: &[String], new: &[String]| {
            super::too_few(
                old.iter().map(String::as_str),
                new.iter().map(String::as_str),
            )
        };
        let full = list(200, 60);
        assert!(!too_few(&full, &full));
        assert!(!too_few(&full, &list(190, 58)), "some were removed");
        assert!(too_few(&full, &list(100, 60)));
        assert!(too_few(&full, &list(200, 0)), "no Store app any more");
        assert!(too_few(&full, &[]));
        // Few are soon half as many.
        assert!(!too_few(&list(4, 0), &list(1, 0)));
        assert!(!too_few(&[], &full));
    }

    #[test]
    fn apps_arrive_as_they_were_sent() {
        let icon = Bgra {
            width: 2,
            height: 1,
            data: vec![1, 2, 3, 4, 5, 6, 7, 8],
        };
        let mut pipe = Vec::new();
        write(&mut pipe, &app("Nötes ☃", Some(icon.clone()))).unwrap();
        write(&mut pipe, &app("", None)).unwrap();
        let mut from = pipe.as_slice();
        let a = read(&mut from).unwrap().unwrap();
        assert_eq!(
            (a.name.as_str(), a.parsing.as_str()),
            ("Nötes ☃", "id of Nötes ☃")
        );
        assert_eq!(a.icon.unwrap().data, icon.data);
        let b = read(&mut from).unwrap().unwrap();
        assert!(b.name.is_empty() && b.icon.is_none());
        assert!(read(&mut from).unwrap().is_none());
    }

    #[test]
    fn a_cut_or_foreign_stream_is_an_error() {
        let mut pipe = Vec::new();
        write(&mut pipe, &app("Calculator", None)).unwrap();
        for n in 1..pipe.len() {
            assert!(read(&mut &pipe[..n]).is_err(), "{n} bytes");
        }
        assert!(read(&mut &b"this is not a list of apps"[..]).is_err());
    }
}
