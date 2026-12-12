//! How folders are shown: the view, the columns, groups and habits. Kept in
//! `%LOCALAPPDATA%\CrowShell\files-options` (key = value; what can't be read is left at its
//! default).

use std::path::PathBuf;

use crate::listing::Sort;

/// How a folder's contents are drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewMode {
    ExtraLarge,
    Large,
    Medium,
    List,
    Tiles,
    Details,
    Content,
}

impl ViewMode {
    /// From the biggest to the smallest, as Ctrl+wheel goes through them.
    pub const ALL: [ViewMode; 7] = [
        ViewMode::ExtraLarge,
        ViewMode::Large,
        ViewMode::Medium,
        ViewMode::Tiles,
        ViewMode::Content,
        ViewMode::Details,
        ViewMode::List,
    ];

    pub fn title(self) -> &'static str {
        match self {
            ViewMode::ExtraLarge => "Extra large icons",
            ViewMode::Large => "Large icons",
            ViewMode::Medium => "Medium icons",
            ViewMode::List => "List",
            ViewMode::Tiles => "Tiles",
            ViewMode::Details => "Details",
            ViewMode::Content => "Content",
        }
    }

    /// One thing a line, all across.
    pub fn rows(self) -> bool {
        matches!(self, ViewMode::Details | ViewMode::Content)
    }

    pub fn row_h(self) -> f32 {
        match self {
            ViewMode::Content => 60.0,
            _ => 32.0,
        }
    }

    /// How big a tile is.
    pub fn tile(self) -> (f32, f32) {
        match self {
            ViewMode::ExtraLarge => (264.0, 264.0),
            ViewMode::Large => (184.0, 188.0),
            ViewMode::List => (252.0, 30.0),
            ViewMode::Tiles => (272.0, 68.0),
            _ => (132.0, 132.0),
        }
    }

    /// How big the picture in it is.
    pub fn thumb(self) -> f32 {
        match self {
            ViewMode::ExtraLarge => 216.0,
            ViewMode::Large => 144.0,
            ViewMode::Medium => 88.0,
            ViewMode::Tiles => 48.0,
            ViewMode::Content => 44.0,
            ViewMode::List | ViewMode::Details => 20.0,
        }
    }

    /// Pictures of what is in the files, instead of their type's icon.
    pub fn pictures(self) -> bool {
        !matches!(self, ViewMode::List | ViewMode::Details)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Off,
    Name,
    Type,
    Changed,
    Size,
}

impl Group {
    pub const ALL: [(Group, &'static str); 5] = [
        (Group::Off, "None"),
        (Group::Name, "Name"),
        (Group::Type, "Type"),
        (Group::Changed, "Date modified"),
        (Group::Size, "Size"),
    ];
}

#[derive(Clone, PartialEq, Debug)]
pub struct Options {
    /// For folders opened from now on.
    pub view: ViewMode,
    /// The columns after the name.
    pub columns: Vec<Sort>,
    pub group: Group,
    pub folders_first: bool,
    /// Names with their extensions.
    pub extensions: bool,
    /// Typing goes to the file of that name, instead of filtering.
    pub jump: bool,
    pub checkboxes: bool,
    /// A strip at the bottom says more about what is selected.
    pub strip: bool,
    /// How big folders are, in the Size column.
    pub folder_sizes: bool,
    /// One click opens.
    pub single_click: bool,
    /// More rows in the same room.
    pub compact: bool,
    /// The icon of its kind instead of what is in a file.
    pub icons_only: bool,
    /// The window's title is the folder's path.
    pub full_path: bool,
    /// Drives with nothing in them are not shown.
    pub hide_empty: bool,
    /// Names of compressed and encrypted files are in color.
    pub colored: bool,
    /// Each folder remembers its own view and order.
    pub own_views: bool,
    /// Shortcuts have Windows' small arrow in lists.
    pub arrows: bool,
    /// Backspace goes to the folder before (Windows 7 and later), not up (XP).
    pub back_key: bool,
    /// The sidebar is a tree of folders, as in Windows 7 and XP.
    pub tree: bool,
    /// The tree opens down to the folder shown.
    pub expand_open: bool,
    /// The preview pane shows what Windows' previewers draw (fonts, PDFs, mail, films). Off:
    /// they run in another program, and one that hangs holds Files' window up too.
    pub previewers: bool,
    /// The preview pane is open.
    pub preview: bool,
    /// Columns of other widths than they begin with.
    pub widths: Vec<(Sort, f32)>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            view: ViewMode::Details,
            columns: vec![Sort::Modified, Sort::Type, Sort::Size],
            group: Group::Off,
            folders_first: true,
            extensions: true,
            jump: false,
            checkboxes: false,
            strip: false,
            folder_sizes: false,
            single_click: false,
            compact: false,
            icons_only: false,
            full_path: false,
            hide_empty: false,
            colored: false,
            own_views: false,
            arrows: false,
            back_key: false,
            tree: false,
            expand_open: false,
            previewers: false,
            preview: false,
            widths: Vec::new(),
        }
    }
}

/// The switches: what each says, and more about it.
pub const SWITCHES: [(&str, &str); 18] = [
    (
        "Folders first",
        "Folders come before files, however they are sorted.",
    ),
    (
        "File name extensions",
        "\u{201C}Letter.docx\u{201D} instead of \u{201C}Letter\u{201D}.",
    ),
    (
        "Details strip",
        "At the bottom: a picture of what is selected, and what there is to know about it.",
    ),
    (
        "Folder sizes",
        "The Size column says how big folders are, too. It takes a moment.",
    ),
    (
        "Check boxes",
        "Tick files to select them, without holding Ctrl.",
    ),
    (
        "Open with one click",
        "Instead of two. Ctrl+click and the check boxes select.",
    ),
    (
        "Typing finds a file",
        "It selects the one whose name begins so. Otherwise it filters the folder.",
    ),
    ("Compact list", "Less space between the rows of Details."),
    (
        "Icons, never pictures",
        "The icon of its kind, instead of a small picture of what is in a file.",
    ),
    (
        "Full path in the title",
        "The window is called \u{201C}D:\\Music\\Live\u{201D} instead of \u{201C}Live\u{201D}.",
    ),
    (
        "Hide empty drives",
        "Card readers without a card, and the like.",
    ),
    (
        "Compressed and encrypted files in color",
        "By Windows: the names of compressed ones in blue, of encrypted ones in green.",
    ),
    (
        "Every folder keeps its view",
        "Downloads by date, Pictures as large icons: as each was left, the next time too.",
    ),
    (
        "Arrow on shortcuts",
        "The small arrow that Windows draws on their icons.",
    ),
    (
        "Backspace goes back",
        "To the folder before, as in Windows 7 and later. Otherwise up, as in XP (Alt+Up too).",
    ),
    (
        "Folders as a tree in the sidebar",
        "As in Windows 7 and XP: your folders and the drives open to show the folders in them.",
    ),
    (
        "Expand to open folder",
        "With the tree: it opens down to the folder shown.",
    ),
    (
        "Windows' previewers in the preview pane",
        "Fonts, PDFs, mail and films as Windows' own previewers show them, where one is installed.",
    ),
];

impl Options {
    pub fn switch(&mut self, i: usize) -> Option<&mut bool> {
        Some(match i {
            0 => &mut self.folders_first,
            1 => &mut self.extensions,
            2 => &mut self.strip,
            3 => &mut self.folder_sizes,
            4 => &mut self.checkboxes,
            5 => &mut self.single_click,
            6 => &mut self.jump,
            7 => &mut self.compact,
            8 => &mut self.icons_only,
            9 => &mut self.full_path,
            10 => &mut self.hide_empty,
            11 => &mut self.colored,
            12 => &mut self.own_views,
            13 => &mut self.arrows,
            14 => &mut self.back_key,
            15 => &mut self.tree,
            16 => &mut self.expand_open,
            17 => &mut self.previewers,
            _ => return None,
        })
    }

    pub fn is_on(&self, i: usize) -> bool {
        self.clone().switch(i).is_some_and(|b| *b)
    }

    /// How wide a column is.
    pub fn width(&self, c: Sort) -> f32 {
        let own = self.widths.iter().find(|w| w.0 == c);
        own.map_or(c.width(), |w| w.1)
    }

    pub fn set_width(&mut self, c: Sort, w: f32) {
        self.widths.retain(|o| o.0 != c);
        let w = w.clamp(crate::cols::NARROWEST, crate::cols::WIDEST);
        self.widths.push((c, w));
    }

    fn file() -> Option<PathBuf> {
        let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
        Some(dir.join("files-options"))
    }

    pub fn load() -> Self {
        let text = Self::file().and_then(|f| std::fs::read_to_string(f).ok());
        Self::parse(&text.unwrap_or_default())
    }

    pub fn save(&self) -> std::io::Result<()> {
        if cfg!(test) {
            return Ok(()); // the user's stay as they are
        }
        let f = Self::file().ok_or_else(|| std::io::Error::other("no folder for it"))?;
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = f.with_extension("tmp");
        std::fs::write(&tmp, self.text())?;
        std::fs::rename(tmp, f)
    }

    pub fn parse(text: &str) -> Self {
        let mut o = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "view" => {
                    let mut all = ViewMode::ALL.into_iter();
                    o.view = all.find(|m| m.title() == v).unwrap_or(o.view);
                }
                "group" => {
                    let mut all = Group::ALL.into_iter();
                    o.group = all.find(|g| g.1 == v).map_or(o.group, |g| g.0);
                }
                "columns" => {
                    let names = v.split(',').map(str::trim);
                    o.columns = names.filter_map(Sort::named).collect();
                    o.columns.retain(|c| *c != Sort::Name);
                }
                "preview" => o.preview = v == "yes",
                "widths" => {
                    for w in v.split(',') {
                        let Some((name, w)) = w.split_once(':') else {
                            continue;
                        };
                        let w: Option<f32> = w.trim().parse().ok();
                        let w = w.filter(|w| w.is_finite());
                        if let (Some(c), Some(w)) = (Sort::named(name.trim()), w) {
                            o.set_width(c, w);
                        }
                    }
                }
                _ => {
                    let i = SWITCHES.iter().position(|(name, _)| *name == k);
                    if let Some(b) = i.and_then(|i| o.switch(i)) {
                        *b = v == "yes";
                    }
                }
            }
        }
        o
    }

    fn text(&self) -> String {
        let group = Group::ALL.iter().find(|g| g.0 == self.group);
        let columns: Vec<&str> = self.columns.iter().map(|c| c.title()).collect();
        let mut t = format!(
            "view = {}\ngroup = {}\ncolumns = {}\n",
            self.view.title(),
            group.map_or("", |g| g.1),
            columns.join(", ")
        );
        if self.preview {
            t.push_str("preview = yes\n");
        }
        if !self.widths.is_empty() {
            let all = self.widths.iter();
            let all = all.map(|(c, w)| format!("{}: {w}", c.title()));
            let all: Vec<String> = all.collect();
            t.push_str(&format!("widths = {}\n", all.join(", ")));
        }
        for (i, (name, _)) in SWITCHES.iter().enumerate() {
            let on = if self.is_on(i) { "yes" } else { "no" };
            t.push_str(&format!("{name} = {on}\n"));
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_there_and_back() {
        let mut o = Options::default();
        assert_eq!(Options::parse(&o.text()), o);
        o.view = ViewMode::Large;
        o.group = Group::Changed;
        o.columns = vec![Sort::Size, Sort::Owner];
        o.preview = true;
        o.set_width(Sort::Modified, 210.5);
        o.set_width(Sort::Size, 1.0);
        for i in 0..SWITCHES.len() {
            let b = o.switch(i).unwrap();
            *b = !*b;
        }
        assert_eq!(Options::parse(&o.text()), o);
        let odd = "view = Nonsense\ncolumns = Name, Bogus, Size\njunk\nFolders first = no\n\
                   widths = Size, Type: x, Name: 3, Size: NaN\n";
        let o = Options::parse(odd);
        assert_eq!(o.view, ViewMode::Details);
        assert_eq!(o.columns, [Sort::Size]);
        assert!(o.widths.is_empty());
        assert!(!o.folders_first && o.extensions);
    }
}
