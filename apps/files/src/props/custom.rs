//! The Customize page of a folder, as Windows 7, 10 and 11's property sheet had it: the
//! folder's own icon, chosen from Windows' (`imageres.dll`, `shell32.dll`) or from any file,
//! and Windows' icon back.
//!
//! It is written where Explorer writes it, so that every program shows it: `IconResource` in
//! `[.ShellClassInfo]` of the folder's `desktop.ini` (what else is there stays). Windows reads
//! that file only when it is hidden and a system file, in a folder that is read-only.
//!
//! The file, and how many icons a file has, are read on a worker: of a folder on a share that
//! is gone Windows says nothing for 20 s.
//! <https://learn.microsoft.com/en-us/windows/win32/shell/how-to-customize-folders-with-desktop-ini>

use std::path::{Path, PathBuf};

use crow_render::{Image, Rect};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, MUTED, TEXT};
use crow_ui::kit::{self, Kind as Look, Ui, button};
use crow_win32::fileinfo::{self, HIDDEN, READ_ONLY, SYSTEM};

use super::{Id as Place, Jobs, M, News, Props};

const SECTION: &str = ".ShellClassInfo";
/// An icon of the grid, and the room around it.
const CELL: f32 = 52.0;
const PIC: f32 = 32.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    Icon(u32),
    /// Where the icons come from: Windows', the older ones, a file of one's own.
    Windows,
    Older,
    Other,
    Default,
}

/// An icon in a file: counted from 0, or the number of a resource below 0.
pub type Icon = (String, i32);

#[derive(Default)]
pub struct Custom {
    /// The icon the folder has, read from its `desktop.ini`.
    had: Option<Icon>,
    /// What is chosen now.
    pub chosen: Option<Icon>,
    /// The file the icons shown are of, and how many it has.
    source: String,
    count: u32,
    /// Pictures of its icons, made when they are first seen; `None` inside: it has none.
    pictures: Vec<Option<Option<Image>>>,
    /// The picture of the chosen one.
    chosen_picture: Option<(Icon, Option<Image>)>,
    px: u32,
    read: bool,
    /// The folder's `desktop.ini` is being read, or (`counting`) the icons of `source` counted.
    loading: bool,
    counting: bool,
    /// Why the folder's `desktop.ini` can't be read: then it is not written either.
    pub trouble: Option<String>,
}

/// What the worker read of a folder.
pub struct Found {
    had: Option<Icon>,
    trouble: Option<String>,
    source: String,
    count: u32,
}

/// Reads the folder's `desktop.ini`, and counts the icons in the file of its icon (Windows'
/// when it has none). Waits for the disk: on a worker.
fn read_folder(folder: &Path) -> Found {
    let (had, trouble) = match std::fs::read(ini_of(folder)) {
        Ok(b) => (
            icon_in(&decode(&b)).map(|(f, i)| (whole(folder, &f), i)),
            None,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, None),
        Err(e) => (None, Some(format!("Its desktop.ini can't be read: {e}"))),
    };
    let source = match &had {
        Some((f, _)) => f.clone(),
        None => system_file("imageres.dll"),
    };
    let count = crow_win32::icon::count(&source);
    Found {
        had,
        trouble,
        source,
        count,
    }
}

fn system_file(name: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32\{name}")
}

/// Text of a `desktop.ini`: UTF-16 when it begins so, else in Windows' code page.
/// (Pure; unit tested.)
fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    crow_win32::codepage::decode(crow_win32::codepage::ansi(), bytes)
}

/// As Windows reads it: plain text when it is all ASCII, else UTF-16 with its mark.
fn encode(text: &str) -> Vec<u8> {
    if text.is_ascii() {
        return text.as_bytes().to_vec();
    }
    let mut v = vec![0xFF, 0xFE];
    v.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    v
}

fn header(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix('[')?
        .strip_suffix(']')
        .map(str::trim)
}

fn key_of(line: &str) -> Option<&str> {
    let (k, _) = line.split_once('=')?;
    Some(k.trim())
}

fn is_icon_key(line: &str) -> bool {
    key_of(line).is_some_and(|k| {
        ["IconResource", "IconFile", "IconIndex"]
            .iter()
            .any(|n| k.eq_ignore_ascii_case(n))
    })
}

/// The icon a `desktop.ini` gives its folder, as written: `IconResource=file,index`, or the
/// older `IconFile` and `IconIndex`. (Pure; unit tested.)
fn icon_in(ini: &str) -> Option<Icon> {
    let mut inside = false;
    let (mut file, mut index) = (None, 0);
    for line in ini.lines() {
        if let Some(h) = header(line) {
            inside = h.eq_ignore_ascii_case(SECTION);
            continue;
        }
        let Some((k, v)) = line.split_once('=').filter(|_| inside) else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        if k.eq_ignore_ascii_case("IconResource") {
            let (f, i) = match v.rsplit_once(',') {
                Some((f, i)) if i.trim().parse::<i32>().is_ok() => (f, i.trim().parse().ok()?),
                _ => (v, 0),
            };
            return Some((f.trim().to_string(), i)).filter(|(f, _)| !f.is_empty());
        }
        if k.eq_ignore_ascii_case("IconFile") {
            file = Some(v.to_string());
        } else if k.eq_ignore_ascii_case("IconIndex") {
            index = v.parse().unwrap_or(0);
        }
    }
    file.filter(|f| !f.is_empty()).map(|f| (f, index))
}

/// A `desktop.ini` with this icon, or none: the icon's lines of `[.ShellClassInfo]` are
/// replaced, everything else stays as it was. Empty when nothing is left in it.
/// (Pure; unit tested.)
fn with_icon(ini: &str, icon: Option<(&str, i32)>) -> String {
    let line = icon.map(|(f, i)| format!("IconResource={f},{i}"));
    let mut out: Vec<String> = Vec::new();
    let mut inside = false;
    let mut found = false;
    for l in ini.lines() {
        if let Some(h) = header(l) {
            inside = h.eq_ignore_ascii_case(SECTION);
            out.push(l.to_string());
            if inside && !found {
                found = true;
                out.extend(line.clone());
            }
            continue;
        }
        if inside && is_icon_key(l) {
            continue;
        }
        out.push(l.to_string());
    }
    if !found && let Some(l) = line {
        out.splice(0..0, [format!("[{SECTION}]"), l]);
    }
    // A section left with nothing in it goes.
    let mut tidy: Vec<String> = Vec::new();
    for (i, l) in out.iter().enumerate() {
        let empty_section = header(l).is_some_and(|h| h.eq_ignore_ascii_case(SECTION))
            && out[i + 1..]
                .iter()
                .take_while(|n| header(n).is_none())
                .all(|n| n.trim().is_empty());
        if !empty_section {
            tidy.push(l.clone());
        }
    }
    while tidy.last().is_some_and(|l| l.trim().is_empty()) {
        tidy.pop();
    }
    let first = tidy.iter().position(|l| !l.trim().is_empty());
    tidy.drain(..first.unwrap_or(tidy.len()));
    if tidy.iter().all(|l| l.trim().is_empty()) {
        return String::new();
    }
    tidy.join("\r\n") + "\r\n"
}

/// Where an icon's file is: as written, with the variables of the environment, and next to
/// the folder when it is not a whole path.
fn whole(folder: &Path, file: &str) -> String {
    let f = crow_win32::startup::expand_env(file);
    let p = Path::new(&f);
    if p.is_absolute() {
        f
    } else {
        folder.join(p).to_string_lossy().into_owned()
    }
}

fn ini_of(folder: &Path) -> PathBuf {
    folder.join("desktop.ini")
}

/// Gives `folder` this icon, or Windows' back.
fn set_icon(folder: &Path, icon: Option<&Icon>) -> Result<(), String> {
    let ini = ini_of(folder);
    let before = match std::fs::read(&ini) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Can't read its desktop.ini: {e}")),
    };
    let text = before.as_deref().map(decode).unwrap_or_default();
    let new = with_icon(&text, icon.map(|(f, i)| (f.as_str(), *i)));
    let failed = |what: &str, e: &crow_win32::Error| super::failed(what, e);
    if new.is_empty() {
        if before.is_some() {
            let _ = fileinfo::set_attributes(&ini, 0, READ_ONLY | HIDDEN | SYSTEM);
            std::fs::remove_file(&ini).map_err(|e| format!("Can't change its desktop.ini: {e}"))?;
        }
    } else {
        let had = fileinfo::attributes(&ini).ok().filter(|_| before.is_some());
        if had.is_some() {
            fileinfo::set_attributes(&ini, 0, READ_ONLY)
                .map_err(|e| failed("Can't change its desktop.ini", &e))?;
        }
        // By way of a new one, which takes its place keeping what Windows knows of it (who
        // may change it, when it was made), and tells those who watch the folder.
        if let Err(e) = crow_win32::saving::over_with(&ini, &encode(&new)) {
            // As it was.
            if let Some(a) = had.filter(|a| a & READ_ONLY != 0) {
                let _ = fileinfo::set_attributes(&ini, a & READ_ONLY, 0);
            }
            return Err(format!("Can't write its desktop.ini: {e}"));
        }
        fileinfo::set_attributes(&ini, HIDDEN | SYSTEM, 0)
            .map_err(|e| failed("Can't hide its desktop.ini", &e))?;
        // Or Windows doesn't look into it.
        let a = fileinfo::attributes(folder).unwrap_or(0);
        if a & (READ_ONLY | SYSTEM) == 0 {
            fileinfo::set_attributes(folder, READ_ONLY, 0)
                .map_err(|e| failed("Can't mark the folder", &e))?;
        }
    }
    crow_win32::files::tell_changed(&folder.to_string_lossy());
    Ok(())
}

impl Custom {
    /// Reads the folder's icon on a worker, the first time.
    pub fn start(&mut self, jobs: &Jobs, folder: &Path, px: u32) {
        self.px = px;
        if self.read {
            return;
        }
        (self.read, self.loading) = (true, true);
        let folder = folder.to_path_buf();
        jobs.run(move |tell| {
            tell(News::Folder(Box::new(read_folder(&folder))));
        });
    }

    /// What the worker read.
    pub fn found(&mut self, f: Found) {
        self.loading = false;
        (self.had, self.trouble) = (f.had, f.trouble);
        self.chosen = self.had.clone();
        if let Some(had) = self.had.clone().filter(|_| f.count == 0) {
            // Its file can't be read now: not on the window's thread either.
            self.chosen_picture = Some((had, None));
        }
        self.source = f.source;
        self.counted_now(f.count);
    }

    /// Shows the icons of another file, counted on a worker.
    fn look_in(&mut self, jobs: &Jobs, source: String) {
        self.source = source.clone();
        self.counting = true;
        self.counted_now(0);
        jobs.run(move |tell| {
            let n = crow_win32::icon::count(&source);
            tell(News::Icons(source, n));
        });
    }

    /// The icons of `source` were counted.
    pub fn counted(&mut self, source: String, n: u32) {
        if source == self.source {
            self.counting = false;
            self.counted_now(n);
        }
    }

    fn counted_now(&mut self, n: u32) {
        self.count = n;
        self.pictures = Vec::new();
        self.pictures.resize_with(n as usize, || None);
    }

    pub fn dirty(&self) -> bool {
        self.read && !self.loading && self.trouble.is_none() && self.chosen != self.had
    }

    /// Writes what was chosen.
    pub fn save(&mut self, folder: &Path) -> Result<(), String> {
        set_icon(folder, self.chosen.as_ref())?;
        self.had = self.chosen.clone();
        Ok(())
    }

    /// A file was chosen to take icons from.
    pub fn chose_file(&mut self, jobs: &Jobs, file: Option<String>) {
        if let Some(f) = file {
            self.look_in(jobs, f);
        }
    }

    fn picture(&mut self, ui: &Ui<'_, '_, Place>, i: u32) -> Option<&Image> {
        let slot = self.pictures.get_mut(i as usize)?;
        if slot.is_none() {
            let icon = crow_win32::icon::resource(&self.source, i as i32, self.px);
            *slot = Some(icon.and_then(|i| ui.r.image_from_icon(&i).ok()));
        }
        slot.as_ref()?.as_ref()
    }

    fn chosen_picture(&mut self, ui: &Ui<'_, '_, Place>) -> Option<&Image> {
        let chosen = self.chosen.clone()?;
        if self
            .chosen_picture
            .as_ref()
            .is_none_or(|(c, _)| *c != chosen)
        {
            let icon = crow_win32::icon::resource(&chosen.0, chosen.1, self.px);
            let pic = icon.and_then(|i| ui.r.image_from_icon(&i).ok());
            self.chosen_picture = Some((chosen, pic));
        }
        self.chosen_picture.as_ref()?.1.as_ref()
    }
}

impl Props {
    pub(super) fn draw_custom(&mut self, ui: &mut Ui<'_, '_, Place>, top: f32) -> f32 {
        let (w, _) = ui.size();
        let right = w - M;
        let page = self.page;
        let place = Place::Custom;
        let c = &mut self.custom;
        let mut y = top;
        ui.text(
            "Folder icon",
            &ui.st.strong,
            Rect::new(M, y, right - M, 20.0),
            TEXT,
        );
        y += 26.0;
        if c.loading {
            let at = Rect::new(M, y, right - M, 20.0);
            ui.text("Reading the folder…", &ui.st.body, at, MUTED);
            return y + 24.0;
        }
        let card = Rect::new(M, y, right - M, 64.0);
        ui.card(card);
        let pic = Rect::new(card.x + 16.0, y + 16.0, PIC, PIC);
        let what = match c.chosen.clone() {
            Some((f, i)) => {
                match c.chosen_picture(ui) {
                    Some(img) => kit::fit(ui.c, img, pic),
                    None => ui.glyph('\u{E7C3}', &ui.st.glyph_big, pic, MUTED),
                }
                let name = Path::new(&f).file_name().unwrap_or_default();
                format!("{}, icon {i}", name.to_string_lossy())
            }
            None => {
                ui.glyph('\u{E8B7}', &ui.st.glyph_big, pic, MUTED);
                "Windows' folder icon".to_string()
            }
        };
        let look = if c.chosen.is_some() {
            Look::Normal
        } else {
            Look::Off
        };
        let b = button(None, "Restore default", place(Id::Default), look);
        let bw = ui.button_w(&b);
        ui.button(Rect::new(card.right() - bw - 14.0, y + 16.0, bw, 32.0), &b);
        let room = card.w - bw - PIC - 60.0;
        let at = Rect::new(pic.right() + 14.0, y + 12.0, room, 20.0);
        ui.text(&what, &ui.st.body, at, TEXT);
        let at = Rect::new(pic.right() + 14.0, y + 33.0, room, 20.0);
        let note = "Every program shows it, Windows' too";
        ui.text(note, &ui.st.small, at, MUTED);
        y += 78.0;
        if let Some(t) = &c.trouble {
            ui.wrapped(t, &ui.st.wrap, Rect::new(M, y, right - M, 60.0), MUTED);
            return y + 40.0;
        }
        // Where the icons come from.
        let windows = system_file("imageres.dll");
        let older = system_file("shell32.dll");
        let on = |yes: bool| if yes { Look::Primary } else { Look::Normal };
        ui.buttons_left(
            M,
            y,
            30.0,
            &[
                button(
                    None,
                    "Windows' icons",
                    place(Id::Windows),
                    on(c.source.eq_ignore_ascii_case(&windows)),
                ),
                button(
                    None,
                    "Older ones",
                    place(Id::Older),
                    on(c.source.eq_ignore_ascii_case(&older)),
                ),
                button(None, "From a file…", place(Id::Other), Look::Normal),
            ],
        );
        y += 40.0;
        let name = Path::new(&c.source).file_name().unwrap_or_default();
        let shown = match c.count {
            _ if c.counting => format!("Looking at {}…", name.to_string_lossy()),
            0 => format!("{} has no icons", name.to_string_lossy()),
            n => format!("{n} icons in {}", c.source),
        };
        ui.text(
            &shown,
            &ui.st.small,
            Rect::new(M, y, right - M, 18.0),
            MUTED,
        );
        y += 24.0;
        let per_row = (((right - M) / CELL).floor() as u32).max(1);
        let rows = c.count.div_ceil(per_row);
        let chosen = c.chosen.clone();
        for row in 0..rows {
            let ry = y + row as f32 * CELL;
            // Only what is in the page is made.
            if ry + CELL < page.y || ry > page.bottom() {
                continue;
            }
            for col in 0..per_row {
                let i = row * per_row + col;
                if i >= c.count {
                    break;
                }
                let cell = Rect::new(M + col as f32 * CELL, ry, CELL - 4.0, CELL - 4.0);
                let this = chosen
                    .as_ref()
                    .is_some_and(|(f, at)| *at == i as i32 && f.eq_ignore_ascii_case(&c.source));
                if this {
                    ui.c.fill_round_rect(cell, 8.0, CARD_HOVER);
                    ui.c.stroke_round_rect(cell, 8.0, ACCENT, 2.0);
                } else if ui.hot(place(Id::Icon(i))) {
                    ui.c.fill_round_rect(cell, 8.0, CARD);
                }
                let at = Rect::new(
                    cell.x + (cell.w - PIC) / 2.0,
                    cell.y + (cell.h - PIC) / 2.0,
                    PIC,
                    PIC,
                );
                if let Some(img) = c.picture(ui, i) {
                    kit::fit(ui.c, img, at);
                }
                ui.hit(cell, place(Id::Icon(i)));
            }
        }
        y + rows as f32 * CELL
    }

    pub(super) fn click_custom(&mut self, id: Id) {
        let c = &mut self.custom;
        match id {
            Id::Icon(i) => c.chosen = Some((c.source.clone(), i as i32)),
            Id::Default => c.chosen = None,
            Id::Windows => c.look_in(&self.jobs, system_file("imageres.dll")),
            Id::Older => c.look_in(&self.jobs, system_file("shell32.dll")),
            Id::Other => {
                self.jobs.run(|tell| {
                    let kinds = [("Icons", "*.ico;*.dll;*.exe;*.icl"), ("All files", "*")];
                    let v = crow_win32::pick::open(None, &kinds, None, false);
                    let f = v
                        .into_iter()
                        .next()
                        .map(|p| p.to_string_lossy().into_owned());
                    tell(News::IconFile(f));
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_is_read_as_written() {
        let ini = "[.ShellClassInfo]\r\nIconResource=C:\\Windows\\System32\\imageres.dll,-3\r\n";
        assert_eq!(
            icon_in(ini),
            Some((r"C:\Windows\System32\imageres.dll".into(), -3))
        );
        // The older way, in another case, after another section.
        let ini =
            "[ViewState]\nMode=\n[.shellclassinfo]\nIconIndex=4\nIconFile=%SystemRoot%\\a.dll\n";
        assert_eq!(icon_in(ini), Some((r"%SystemRoot%\a.dll".into(), 4)));
        // A comma in the name, no number.
        assert_eq!(
            icon_in("[.ShellClassInfo]\nIconResource=C:\\a,b.ico\n"),
            Some((r"C:\a,b.ico".into(), 0))
        );
        assert_eq!(icon_in("[Other]\nIconResource=x.ico,1\n"), None);
        assert_eq!(icon_in(""), None);
    }

    #[test]
    fn only_the_icon_is_changed() {
        let ini = "[.ShellClassInfo]\r\nLocalizedResourceName=@shell32.dll,-21770\r\n\
                   IconResource=old.dll,1\r\nIconFile=x\r\n[ViewState]\r\nMode=\r\n";
        assert_eq!(
            with_icon(ini, Some(("C:\\new.ico", 0))),
            "[.ShellClassInfo]\r\nIconResource=C:\\new.ico,0\r\n\
             LocalizedResourceName=@shell32.dll,-21770\r\n[ViewState]\r\nMode=\r\n"
        );
        assert_eq!(
            with_icon(ini, None),
            "[.ShellClassInfo]\r\nLocalizedResourceName=@shell32.dll,-21770\r\n\
             [ViewState]\r\nMode=\r\n"
        );
        // A new file, and one with no section of its own.
        assert_eq!(
            with_icon("", Some(("a.dll", -3))),
            "[.ShellClassInfo]\r\nIconResource=a.dll,-3\r\n"
        );
        assert_eq!(
            with_icon("[ViewState]\nMode=\n", Some(("a.dll", 2))),
            "[.ShellClassInfo]\r\nIconResource=a.dll,2\r\n[ViewState]\r\nMode=\r\n"
        );
        // What is left of nothing but the icon is nothing; an empty section goes.
        assert_eq!(with_icon("[.ShellClassInfo]\nIconResource=a,1\n", None), "");
        assert_eq!(
            with_icon("[.ShellClassInfo]\nIconResource=a,1\n\n[X]\ny=1\n", None),
            "[X]\r\ny=1\r\n"
        );
    }

    #[test]
    fn written_as_windows_reads_it() {
        assert_eq!(encode("a=b\r\n"), b"a=b\r\n");
        let e = encode("IconResource=C:\\Bilder\u{e4}\\a.ico,0");
        assert_eq!(&e[..2], &[0xFF, 0xFE]);
        assert_eq!(decode(&e), "IconResource=C:\\Bilder\u{e4}\\a.ico,0");
        assert_eq!(decode(b"\xEF\xBB\xBFx=1"), "x=1");
        assert_eq!(decode(b"x=1"), "x=1");
    }

    /// The page doesn't wait for the folder: what can't be read says so when it comes, and
    /// nothing is written then; an icon file that can't be read isn't looked at again.
    #[test]
    fn what_comes_late_is_taken_in() {
        let mut c = Custom {
            read: true,
            loading: true,
            ..Default::default()
        };
        assert!(!c.dirty());
        let far = (r"\\192.0.2.1\x\a.ico".to_string(), 0);
        c.found(Found {
            had: Some(far.clone()),
            trouble: None,
            source: far.0.clone(),
            count: 0,
        });
        assert!(!c.loading && c.chosen == Some(far.clone()) && !c.dirty());
        assert!(matches!(&c.chosen_picture, Some((f, None)) if *f == far));
        c.chosen = None;
        assert!(c.dirty());
        let mut c = Custom::default();
        c.found(Found {
            had: None,
            trouble: Some("Its desktop.ini can't be read: gone".into()),
            source: system_file("imageres.dll"),
            count: 300,
        });
        c.chosen = Some(("x".into(), 1));
        assert!(!c.dirty());
        // A count that comes for a file no longer shown is not taken.
        c.source = "b.dll".into();
        c.counting = true;
        c.counted_now(0);
        c.counted("a.dll".into(), 7);
        assert!(c.counting && c.count == 0);
        c.counted("b.dll".into(), 7);
        assert!(!c.counting && c.count == 7 && c.pictures.len() == 7);
    }

    /// A desktop.ini that can't be written now stays as it was, read-only too; one that can
    /// keeps what it had: its other lines, its attributes, when it was made.
    #[test]
    fn a_desktop_ini_that_is_held() {
        use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
        let dir = std::env::temp_dir().join(format!("crow-custom-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ini = ini_of(&dir);
        let text = "[.ShellClassInfo]\r\nLocalizedResourceName=@shell32.dll,-21770\r\n";
        std::fs::write(&ini, text).unwrap();
        let made = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let f = std::fs::OpenOptions::new().write(true).open(&ini).unwrap();
        f.set_times(std::fs::FileTimes::new().set_created(made))
            .unwrap();
        drop(f);
        let all = READ_ONLY | HIDDEN | SYSTEM;
        fileinfo::set_attributes(&ini, all, 0).unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&ini)
            .unwrap();
        let icon = (system_file("shell32.dll"), 4);
        assert!(set_icon(&dir, Some(&icon)).is_err());
        assert_eq!(fileinfo::attributes(&ini).unwrap() & all, all);
        drop(held);
        set_icon(&dir, Some(&icon)).unwrap();
        let b = std::fs::read(&ini).unwrap();
        assert!(decode(&b).contains("LocalizedResourceName=@shell32.dll,-21770"));
        assert_eq!(
            fileinfo::attributes(&ini).unwrap() & (HIDDEN | SYSTEM),
            HIDDEN | SYSTEM
        );
        assert_eq!(std::fs::metadata(&ini).unwrap().created().unwrap(), made);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fileinfo::set_attributes(&dir, 0, READ_ONLY);
        let _ = fileinfo::set_attributes(&ini, 0, all);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// In a folder of the test's own: written, read back, and taken away again.
    #[test]
    fn a_folder_gets_an_icon_and_loses_it() {
        let dir = std::env::temp_dir().join(format!("crow-custom-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let icon = (system_file("shell32.dll"), 4);
        set_icon(&dir, Some(&icon)).unwrap();
        let ini = ini_of(&dir);
        let a = fileinfo::attributes(&ini).unwrap();
        assert_eq!(a & (HIDDEN | SYSTEM), HIDDEN | SYSTEM);
        assert_ne!(fileinfo::attributes(&dir).unwrap() & READ_ONLY, 0);
        let mut c = Custom::default();
        c.found(read_folder(&dir));
        assert_eq!(c.chosen, Some(icon.clone()));
        assert!(c.count > 4 && !c.dirty());
        // Again over the hidden file, then back to Windows' icon.
        set_icon(&dir, Some(&(icon.0.clone(), 5))).unwrap();
        set_icon(&dir, None).unwrap();
        assert!(!ini.exists());
        let _ = fileinfo::set_attributes(&dir, 0, READ_ONLY);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
