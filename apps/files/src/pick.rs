//! Choosing files or a folder for another app (`--pick folder|file|files|save`): a Files
//! window with a strip at the bottom for the name and the buttons. What is chosen is printed,
//! one path a line; nothing is when the window is closed without choosing
//! (`crow_win32::filesapp::pick` is the other end).
//!
//! ```text
//! crowshell-files --pick save --title "Save the picture" --start C:\Users\me\Pictures \
//!     --name picture.png --filter "Pictures|*.png;*.jpg|All files|*"
//! ```

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use crow_render::{Canvas, Rect, Renderer};
use crow_theme::{AMBER, MUTED, TEXT};
use crow_ui::field::{Field, Typed};
use crow_ui::kit::{Cx, Kind as Look, Styles, Ui, button};
use crow_win32::Win;
use crow_win32::filesapp::Pick as What;

/// How high the strip is.
pub const HEIGHT: f32 = 92.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    Name,
    Filter,
    Ok,
    Cancel,
    /// Writes over the file there.
    Sure,
    No,
}

pub struct Pick {
    pub what: What,
    pub title: String,
    pub start: Option<PathBuf>,
    /// What each is called, and its patterns.
    pub filters: Vec<(String, Vec<String>)>,
    pub filter: usize,
    pub name: RefCell<Field>,
    /// What was selected when it was last looked at.
    pub seen: Option<PathBuf>,
    /// Typing goes to the name (otherwise it filters the list).
    pub typing: bool,
    /// The file that would be written over, while that is asked.
    pub sure: Option<PathBuf>,
    /// What was chosen.
    pub chosen: Vec<PathBuf>,
    st: Styles,
    hits: RefCell<Vec<(Rect, Id)>>,
    /// Where the filter's menu goes (DIPs).
    pub menu_at: Cell<(f32, f32)>,
}

/// Whether a file's name fits a pattern such as "*.jpg" or "report?.*". (Pure; unit tested.)
fn fits(name: &[char], pattern: &[char]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => (0..=name.len()).any(|i| fits(&name[i..], rest)),
        Some(('?', rest)) => !name.is_empty() && fits(&name[1..], rest),
        Some((c, rest)) => name.first() == Some(c) && fits(&name[1..], rest),
    }
}

fn fits_any(name: &str, patterns: &[String]) -> bool {
    let name: Vec<char> = name.to_lowercase().chars().collect();
    patterns.iter().any(|p| {
        // "*.*" is everything, also what has no dot.
        p == "*.*" || fits(&name, &p.chars().collect::<Vec<_>>())
    })
}

/// "Pictures|*.jpg;*.png|All files|*": names and patterns. (Pure; unit tested.)
fn parse_filters(text: &str) -> Vec<(String, Vec<String>)> {
    let parts: Vec<&str> = text.split('|').collect();
    parts
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| {
            let p = c[1].split(';').map(|p| p.trim().to_lowercase());
            (
                c[0].trim().to_string(),
                p.filter(|p| !p.is_empty()).collect(),
            )
        })
        .filter(|(_, p): &(String, Vec<String>)| !p.is_empty())
        .collect()
}

impl Pick {
    /// From a command line; `None` when it makes no sense.
    pub fn parse(args: &[String], r: &Renderer) -> Option<Self> {
        let mut args = args.iter();
        let what = match args.next()?.as_str() {
            "folder" => What::Folder,
            "file" => What::File,
            "files" => What::Files,
            "save" => What::Save,
            _ => return None,
        };
        let mut p = Self {
            what,
            title: String::new(),
            start: None,
            filters: Vec::new(),
            filter: 0,
            name: RefCell::default(),
            seen: None,
            typing: what == What::Save,
            sure: None,
            chosen: Vec::new(),
            st: Styles::new(r).ok()?,
            hits: RefCell::default(),
            menu_at: Cell::default(),
        };
        while let Some(a) = args.next() {
            let value = args.next()?;
            match a.as_str() {
                "--title" => p.title = value.clone(),
                "--start" => p.start = Some(PathBuf::from(value)),
                "--name" => p.name.get_mut().set(value),
                "--filter" => p.filters = parse_filters(value),
                _ => return None,
            }
        }
        p.name.get_mut().select_stem();
        if p.title.is_empty() {
            p.title = match what {
                What::Folder => "Choose a folder",
                What::File => "Choose a file",
                What::Files => "Choose files",
                What::Save => "Save as",
            }
            .into();
        }
        Some(p)
    }

    /// The folder to begin in.
    pub fn folder(&self) -> Option<PathBuf> {
        let s = std::path::absolute(self.start.as_ref()?).ok()?;
        let mut up = s.ancestors();
        up.find(|p| p.is_dir()).map(Path::to_path_buf)
    }

    /// Whether the list shows an entry.
    pub fn shows(&self, name: &str, is_dir: bool) -> bool {
        is_dir
            || self.what != What::Folder
                && self
                    .filters
                    .get(self.filter)
                    .is_none_or(|(_, p)| fits_any(name, p))
    }

    /// The ending files of the chosen kind have.
    fn ending(&self) -> Option<&str> {
        let first = self.filters.get(self.filter)?.1.first()?;
        let ext = first.strip_prefix("*.")?;
        Some(ext).filter(|e| !e.contains(['*', '?']))
    }

    /// Whether a name is one of any of the kinds there are, other than "all files".
    fn known(&self, name: &str) -> bool {
        let some = |f: &&String| !matches!(f.as_str(), "*" | "*.*");
        let mut all = self.filters.iter().flat_map(|(_, f)| f.iter().filter(some));
        all.any(|f| fits_any(name, std::slice::from_ref(f)))
    }

    /// Another kind of files: those are shown, and what is saved becomes one.
    pub fn choose_kind(&mut self, i: usize) {
        self.filter = i;
        let name = self.name.get_mut().text.trim().to_string();
        let is_one = |f: &(String, Vec<String>)| fits_any(&name, &f.1);
        if self.what != What::Save || !self.known(&name) || self.filters.get(i).is_some_and(is_one)
        {
            return;
        }
        if let Some(ext) = self.ending() {
            let name = Path::new(&name).with_extension(ext);
            self.name.get_mut().set(&name.to_string_lossy());
        }
    }

    /// The selection changed: what its name field says.
    pub fn selected(&mut self, path: Option<&Path>) {
        let Some(p) = path else { return };
        let is_dir = p.is_dir();
        if is_dir == (self.what == What::Folder) {
            let text = match self.what {
                What::Folder => p.display().to_string(),
                _ => crate::fileops::file_name(p),
            };
            self.name.get_mut().set(&text);
        }
    }

    /// Takes what is selected, or what is typed. Returns a folder to go to instead, or what
    /// is wrong.
    pub fn take(&mut self, cwd: &Path, selection: &[PathBuf]) -> Result<Option<PathBuf>, String> {
        let typed = self
            .name
            .get_mut()
            .text
            .trim()
            .trim_matches('"')
            .to_string();
        let typed = crow_win32::startup::expand_env(&typed);
        match self.what {
            What::Folder => {
                let p = match selection {
                    [one] if one.is_dir() => one.clone(),
                    _ if typed.is_empty() => cwd.to_path_buf(),
                    _ => cwd.join(&typed),
                };
                if !p.is_dir() {
                    return Err(format!("There is no folder \u{201C}{typed}\u{201D}"));
                }
                self.chosen = vec![p];
            }
            What::Files if selection.len() > 1 => {
                self.chosen = selection.iter().filter(|p| p.is_file()).cloned().collect();
            }
            What::File | What::Files => {
                let p = match selection {
                    [one] if typed.is_empty() => one.clone(),
                    _ if typed.is_empty() => return Err("Choose a file".into()),
                    _ => cwd.join(&typed),
                };
                if p.is_dir() {
                    self.name.get_mut().set("");
                    return Ok(Some(p));
                }
                if !p.is_file() {
                    return Err(format!("There is no file \u{201C}{typed}\u{201D}"));
                }
                self.chosen = vec![p];
            }
            What::Save => {
                if typed.is_empty() {
                    return Err("Give it a name".into());
                }
                let mut p = cwd.join(&typed);
                if p.is_dir() {
                    self.name.get_mut().set("");
                    return Ok(Some(p));
                }
                let name = crate::fileops::file_name(&p);
                if let Some(why) = crate::fileops::bad_name(&name) {
                    return Err(why.into());
                }
                // The kind of file it is to be, unless the name says another: what comes after
                // the last dot of a date, or of "Mr. Smith", is none.
                let says = p.extension().map(|e| e.to_string_lossy());
                let says = says.is_some_and(|e| {
                    e.len() <= 6
                        && e.chars().all(char::is_alphanumeric)
                        && e.chars().any(char::is_alphabetic)
                });
                if let Some(ext) = self.ending().map(String::from)
                    && !says
                    && !self.known(&name)
                {
                    p.set_file_name(format!("{name}.{ext}"));
                }
                if !p.parent().is_some_and(Path::is_dir) {
                    return Err("There is no such folder".into());
                }
                if p.exists() {
                    self.sure = Some(p);
                } else {
                    self.chosen = vec![p];
                }
            }
        }
        Ok(None)
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Id> {
        let hits = self.hits.borrow();
        hits.iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, id)| *id)
    }

    pub fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, hover: Option<Id>) {
        let mut hits = self.hits.borrow_mut();
        hits.clear();
        let mut ui = Ui::new(c, r, &self.st, hover, &mut hits);
        let right = area.right();
        let y = area.y + 4.0;
        let label = match self.what {
            What::Folder => "Folder",
            What::Files => "Files",
            _ => "Name",
        };
        ui.text(
            label,
            &self.st.body,
            Rect::new(area.x, y, 56.0, 34.0),
            MUTED,
        );
        let mut end = right;
        if let Some((name, _)) = self.filters.get(self.filter) {
            end = right - 200.0;
            let at = Rect::new(end + 10.0, y, 190.0, 34.0);
            let b = button(None, name.clone(), Id::Filter, Look::Normal);
            ui.button(at, &b);
            let at_glyph = Rect::new(at.right() - 26.0, y, 20.0, 34.0);
            ui.glyph('\u{E70D}', &self.st.glyph_small, at_glyph, MUTED);
            self.menu_at.set((at.x, at.y));
        }
        let x = area.x + 60.0;
        let at = Rect::new(x, y, end - x, 34.0);
        let mut name = self.name.borrow_mut();
        name.draw(&mut ui, at, Id::Name, self.typing, None, "");
        let y = y + 44.0;
        let left = Rect::new(area.x, y, area.w - 220.0, 32.0);
        if let Some(p) = &self.sure {
            let name = crate::fileops::file_name(p);
            let t = format!("\u{201C}{name}\u{201D} is there already. Replace it?");
            ui.text(&t, &self.st.strong, left, AMBER);
            let yes = button(None, "Replace", Id::Sure, Look::Danger);
            let no = button(None, "No", Id::No, Look::Normal);
            ui.buttons_right(right, y, 32.0, &[yes, no]);
            return;
        }
        ui.text(&self.title, &self.st.strong, left, TEXT);
        let ok = match self.what {
            What::Save => "Save",
            What::Folder => "Choose this folder",
            _ => "Choose",
        };
        let ok = button(None, ok, Id::Ok, Look::Primary);
        let no = button(None, "Cancel", Id::Cancel, Look::Normal);
        ui.buttons_right(right, y, 32.0, &[ok, no]);
    }

    /// Something for the name field.
    pub fn type_in(&mut self, f: impl FnOnce(&mut Field) -> Typed) -> bool {
        self.sure = None;
        f(self.name.get_mut()) != Typed::No
    }

    /// The mouse went down on the name field.
    pub fn press(&mut self, win: Win, r: &Renderer, at: (f32, f32), double: bool) {
        let cx = Cx {
            win: Some(win),
            r,
            st: &self.st,
            at,
            size: (0.0, 0.0),
        };
        self.name.get_mut().press(&cx, double);
    }
}

/// Prints what was chosen.
pub fn print(chosen: &[PathBuf]) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    for p in chosen {
        let _ = writeln!(out, "{}", p.display());
    }
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(args: &[&str]) -> Option<Pick> {
        let _com = crow_win32::com::init_sta();
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        Pick::parse(&args, &Renderer::new().unwrap())
    }

    #[test]
    fn filters() {
        let f = parse_filters("Pictures|*.JPG; *.png|All files|*|odd");
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].1, ["*.jpg", "*.png"]);
        assert!(fits_any("Beach.JPG", &f[0].1) && !fits_any("Beach.txt", &f[0].1));
        assert!(fits_any("no extension", &f[1].1));
        assert!(fits_any("no extension", &["*.*".into()]));
        assert!(fits_any("report1.txt", &["report?.*".into()]));
        assert!(!fits_any("report.txt", &["report?.*".into()]));
    }

    #[test]
    fn another_kind_is_another_ending() {
        let kinds = "PNG|*.png|JPEG|*.jpg;*.jpeg|All files|*.*";
        let mut p = pick(&["save", "--name", "My v1.2.png", "--filter", kinds]).unwrap();
        let mut to = |i: usize| {
            p.choose_kind(i);
            p.name.get_mut().text.clone()
        };
        assert_eq!(to(1), "My v1.2.jpg");
        assert_eq!(to(2), "My v1.2.jpg");
        assert_eq!(to(0), "My v1.2.png");
        p.name.get_mut().set("x.jpeg");
        p.choose_kind(1);
        assert_eq!(p.name.get_mut().text, "x.jpeg");
        p.name.get_mut().set("x.webp");
        p.choose_kind(0);
        assert_eq!(p.name.get_mut().text, "x.webp");
    }

    #[test]
    fn command_lines() {
        let p = pick(&["save", "--name", "a.png", "--filter", "PNG|*.png"]).unwrap();
        assert!(p.what == What::Save && p.typing && p.title == "Save as");
        assert!(p.shows("x.png", false) && !p.shows("x.jpg", false) && p.shows("x", true));
        let p = pick(&["folder", "--title", "Wallpaper folder"]).unwrap();
        assert!(!p.shows("x.png", false) && p.shows("x", true));
        assert!(pick(&["nothing"]).is_none() && pick(&["file", "--title"]).is_none());
    }

    #[test]
    fn taking() {
        let d = std::env::temp_dir().join(format!("crow-pick-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("a.txt"), "").unwrap();
        // Saving: a new name gets the extension, one that is there is asked about.
        let mut p = pick(&["save", "--filter", "Text|*.txt"]).unwrap();
        assert!(p.take(&d, &[]).is_err());
        p.name.get_mut().set("b");
        p.take(&d, &[]).unwrap();
        assert_eq!(p.chosen, [d.join("b.txt")]);
        for (typed, name) in [
            ("Notes 10.12.2026", "Notes 10.12.2026.txt"),
            ("Mr. Smith", "Mr. Smith.txt"),
            ("c.md", "c.md"),
        ] {
            p.chosen.clear();
            p.name.get_mut().set(typed);
            p.take(&d, &[]).unwrap();
            assert_eq!(p.chosen, [d.join(name)]);
        }
        p.chosen.clear();
        p.name.get_mut().set("a");
        p.take(&d, &[]).unwrap();
        assert!(p.chosen.is_empty() && p.sure == Some(d.join("a.txt")));
        p.name.get_mut().set("sub");
        assert_eq!(p.take(&d, &[]), Ok(Some(d.join("sub"))));
        p.name.get_mut().set("a?b");
        assert!(p.take(&d, &[]).is_err());
        // Opening.
        let mut p = pick(&["file"]).unwrap();
        p.name.get_mut().set("none.txt");
        assert!(p.take(&d, &[]).is_err());
        p.selected(Some(&d.join("a.txt")));
        p.take(&d, &[d.join("a.txt")]).unwrap();
        assert_eq!(p.chosen, [d.join("a.txt")]);
        // A folder: the one selected, or the one shown.
        let mut p = pick(&["folder"]).unwrap();
        p.take(&d, &[]).unwrap();
        assert_eq!(p.chosen, std::slice::from_ref(&d));
        p.take(&d, &[d.join("sub")]).unwrap();
        assert_eq!(p.chosen, [d.join("sub")]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
