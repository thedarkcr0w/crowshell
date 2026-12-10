//! How Terminal looks and what it runs: `%LOCALAPPDATA%\CrowShell\terminal.ini`, written by
//! Settings and read by `crowshell-terminal` (again whenever Settings says that settings
//! changed). `key = value` lines, then a section for each profile and color scheme. A file of
//! a newer version keeps what this one does not know.

use std::path::PathBuf;

pub type Rgb = (u8, u8, u8);

named! {
    /// How the cursor looks.
    Cursor {
        #[default]
        Block = "block",
        Bar = "bar",
        Underline = "underline",
        /// The outline of a block.
        Hollow = "hollow",
    }
}

named! {
    /// What a click with the right button does.
    RightClick {
        /// Copies what is selected, or else pastes.
        #[default]
        CopyPaste = "copy_paste",
        Menu = "menu",
    }
}

named! {
    /// What a program that rings the bell gets.
    Bell {
        Nothing = "nothing",
        /// The window lights up for a moment, and its tab has a dot.
        #[default]
        Flash = "flash",
        /// And Windows' sound.
        Sound = "sound",
    }
}

named! {
    /// Where a console program that another program started opens.
    Handed {
        #[default]
        Window = "window",
        /// In a tab of the window that is open.
        Tab = "tab",
    }
}

/// Colors: the 16, and those of plain text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scheme {
    pub name: String,
    /// Black, red, green, yellow, blue, magenta, cyan, white; then the bright ones.
    pub ansi: [Rgb; 16],
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
}

/// A program Terminal runs. One with the name of a program Terminal found changes that one;
/// what is empty in it stays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub command: String,
    pub folder: String,
    /// A character of the icon font.
    pub glyph: Option<char>,
    pub scheme: String,
    pub font: String,
    pub size: Option<u8>,
    /// Its tabs' color.
    pub color: Option<Rgb>,
    /// It is run as an administrator, in a window of its own.
    pub admin: bool,
    /// Not in the menu.
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terminal {
    /// Empty: Cascadia Mono, or Consolas.
    pub font: String,
    pub size: u8,
    /// Characters that the font draws together (`=>`).
    pub ligatures: bool,
    /// Empty: CrowShell's own.
    pub scheme: String,
    /// How solid the background is, in percent.
    pub solid: u8,
    pub cursor: Cursor,
    pub blink: bool,
    pub copy_on_select: bool,
    pub right_click: RightClick,
    /// Ask before several lines are pasted where each would run.
    pub ask_paste: bool,
    pub bell: Bell,
    /// Open the tabs again that were open.
    pub restore: bool,
    /// A tab closes when its program ends well.
    pub close_on_exit: bool,
    /// The profile a new window starts with.
    pub start: String,
    pub scrollback: u32,
    /// Win+` slides a terminal down.
    pub quake: bool,
    pub handed: Handed,
    /// The shells tell which folder they are in and where commands begin.
    pub marks: bool,
    pub profiles: Vec<Profile>,
    /// The user's own.
    pub schemes: Vec<Scheme>,
    /// Lines this version doesn't know.
    unknown: Vec<String>,
}

impl Default for Terminal {
    fn default() -> Self {
        Self {
            font: String::new(),
            size: Self::SIZE,
            ligatures: false,
            scheme: String::new(),
            solid: Self::SOLID,
            cursor: Cursor::Block,
            blink: false,
            copy_on_select: false,
            right_click: RightClick::CopyPaste,
            ask_paste: false,
            bell: Bell::Flash,
            restore: false,
            close_on_exit: false,
            start: String::new(),
            scrollback: 10_000,
            quake: false,
            handed: Handed::Window,
            marks: true,
            profiles: Vec::new(),
            schemes: Vec::new(),
            unknown: Vec::new(),
        }
    }
}

/// "#rrggbb".
pub fn color(s: &str) -> Option<Rgb> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(h, 16).ok()?;
    Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

pub fn color_text((r, g, b): Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

const fn rgb(n: u32) -> Rgb {
    ((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

impl Scheme {
    /// What it is called in the file and in Settings.
    pub const OWN: &str = "CrowShell";

    fn new(name: &str, colors: [u32; 19]) -> Self {
        Self {
            name: name.into(),
            fg: rgb(colors[0]),
            bg: rgb(colors[1]),
            cursor: rgb(colors[2]),
            ansi: std::array::from_fn(|i| rgb(colors[3 + i])),
        }
    }

    /// Those that come with Terminal; the first one is CrowShell's.
    #[rustfmt::skip]
    pub fn built_in() -> Vec<Self> {
        vec![
            Self::new(Self::OWN, [
                0xececf2, 0x141418, 0x0a84ff,
                0x2c2c32, 0xff5f57, 0x30d158, 0xffd60a, 0x0a84ff, 0xbf5af2, 0x64d2ff, 0xd6d6de,
                0x767680, 0xff857d, 0x6ee68c, 0xffe66e, 0x5eacff, 0xda8fff, 0x98e6ff, 0xfafafc,
            ]),
            Self::new("Campbell", [
                0xcccccc, 0x0c0c0c, 0xffffff,
                0x0c0c0c, 0xc50f1f, 0x13a10e, 0xc19c00, 0x0037da, 0x881798, 0x3a96dd, 0xcccccc,
                0x767676, 0xe74856, 0x16c60c, 0xf9f1a5, 0x3b78ff, 0xb4009e, 0x61d6d6, 0xf2f2f2,
            ]),
            Self::new("One Half Dark", [
                0xdcdfe4, 0x282c34, 0xffffff,
                0x282c34, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xdcdfe4,
                0x5a6374, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xdcdfe4,
            ]),
            Self::new("Solarized Dark", [
                0x839496, 0x002b36, 0xffffff,
                0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
                0x586e75, 0xcb4b16, 0x93a1a1, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
            ]),
            Self::new("Tango Dark", [
                0xd3d7cf, 0x000000, 0xffffff,
                0x000000, 0xcc0000, 0x4e9a06, 0xc4a000, 0x3465a4, 0x75507b, 0x06989a, 0xd3d7cf,
                0x555753, 0xef2929, 0x8ae234, 0xfce94f, 0x729fcf, 0xad7fa8, 0x34e2e2, 0xeeeeec,
            ]),
            Self::new("Dracula", [
                0xf8f8f2, 0x282a36, 0xf8f8f2,
                0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
                0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
            ]),
            Self::new("Gruvbox Dark", [
                0xebdbb2, 0x282828, 0xebdbb2,
                0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
                0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
            ]),
            Self::new("Nord", [
                0xd8dee9, 0x2e3440, 0xd8dee9,
                0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
                0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
            ]),
            Self::new("Tokyo Night", [
                0xc0caf5, 0x1a1b26, 0xc0caf5,
                0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
                0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
            ]),
            Self::new("Catppuccin Mocha", [
                0xcdd6f4, 0x1e1e2e, 0xf5e0dc,
                0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
                0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
            ]),
            Self::new("One Half Light", [
                0x383a42, 0xfafafa, 0x4f525d,
                0x383a42, 0xe45649, 0x50a14f, 0xc18301, 0x0184bc, 0xa626a4, 0x0997b3, 0xfafafa,
                0x4f525d, 0xdf6c75, 0x98c379, 0xe4c07a, 0x61afef, 0xc577dd, 0x56b5c1, 0xffffff,
            ]),
            Self::new("Solarized Light", [
                0x657b83, 0xfdf6e3, 0x002b36,
                0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
                0x586e75, 0xcb4b16, 0x93a1a1, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
            ]),
        ]
    }

    /// Text is darker than what it is on.
    pub fn light(&self) -> bool {
        let sum = |c: Rgb| u32::from(c.0) * 3 + u32::from(c.1) * 6 + u32::from(c.2);
        sum(self.bg) > sum(self.fg)
    }
}

impl Profile {
    fn set(&mut self, key: &str, v: &str) -> bool {
        match key {
            "command" => self.command = v.into(),
            "folder" => self.folder = v.into(),
            "icon" => {
                let n = u32::from_str_radix(v, 16).ok();
                self.glyph = n.and_then(char::from_u32);
            }
            "scheme" => self.scheme = v.into(),
            "font" => self.font = v.into(),
            "size" => self.size = v.parse().ok().filter(|s| Terminal::SIZES.contains(s)),
            "color" => self.color = color(v),
            "admin" => self.admin = v == "true",
            "hidden" => self.hidden = v == "true",
            _ => return false,
        }
        true
    }

    fn to_text(&self) -> String {
        let mut s = format!("\n[profile {}]\n", self.name);
        let mut line = |k: &str, v: &str| {
            if !v.is_empty() {
                s.push_str(&format!("{k} = {v}\n"));
            }
        };
        line("command", &self.command);
        line("folder", &self.folder);
        let glyph = self.glyph.map(|g| format!("{:x}", g as u32));
        line("icon", &glyph.unwrap_or_default());
        line("scheme", &self.scheme);
        line("font", &self.font);
        line(
            "size",
            &self.size.map(|n| n.to_string()).unwrap_or_default(),
        );
        line("color", &self.color.map(color_text).unwrap_or_default());
        line("admin", if self.admin { "true" } else { "" });
        line("hidden", if self.hidden { "true" } else { "" });
        s
    }
}

/// What the lines being read belong to.
enum Section {
    Top,
    Profile(Profile),
    Scheme(Scheme, bool),
    Unknown,
}

impl Terminal {
    pub const SIZE: u8 = 13;
    pub const SIZES: std::ops::RangeInclusive<u8> = 8..=32;
    pub const SOLID: u8 = 55;

    pub fn path() -> Option<PathBuf> {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(local.join("CrowShell").join("terminal.ini"))
    }

    fn close(&mut self, section: Section) {
        match section {
            Section::Profile(p) if !p.name.is_empty() => self.profiles.push(p),
            Section::Scheme(s, true) if !s.name.is_empty() => self.schemes.push(s),
            _ => {}
        }
    }

    /// Reads the file; what is missing or wrong stays as it usually is.
    pub fn parse(text: &str) -> Self {
        let mut t = Self::default();
        let mut section = Section::Top;
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let l = line.trim();
            if let Some(name) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                let next = match name.split_once(' ') {
                    Some(("profile", n)) => Section::Profile(Profile {
                        name: n.trim().into(),
                        ..Default::default()
                    }),
                    Some(("scheme", n)) => {
                        let mut s = Scheme::built_in().swap_remove(0);
                        s.name = n.trim().into();
                        Section::Scheme(s, false)
                    }
                    _ => {
                        t.unknown.push(line.into());
                        Section::Unknown
                    }
                };
                t.close(std::mem::replace(&mut section, next));
                continue;
            }
            let Some((k, v)) = l.split_once('=') else {
                if matches!(section, Section::Unknown) {
                    t.unknown.push(line.into());
                }
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            match &mut section {
                Section::Top => {
                    if !t.set(k, v) {
                        // Before the sections, where it was.
                        let sections = t.unknown.iter().position(|u| u.starts_with('['));
                        let at = sections.unwrap_or(t.unknown.len());
                        t.unknown.insert(at, line.into());
                    }
                }
                Section::Profile(p) => {
                    p.set(k, v);
                }
                Section::Scheme(s, good) => match k {
                    "colors" => {
                        let c: Vec<Rgb> = v.split_whitespace().filter_map(color).collect();
                        if let Ok(c) = <[Rgb; 16]>::try_from(c) {
                            (s.ansi, *good) = (c, true);
                        }
                    }
                    "text" => s.fg = color(v).unwrap_or(s.fg),
                    "background" => s.bg = color(v).unwrap_or(s.bg),
                    "cursor" => s.cursor = color(v).unwrap_or(s.cursor),
                    _ => {}
                },
                Section::Unknown => t.unknown.push(line.into()),
            }
        }
        t.close(section);
        t
    }

    fn set(&mut self, k: &str, v: &str) -> bool {
        let on = v == "true";
        match k {
            "font" => self.font = v.into(),
            "size" => {
                let n = v.parse().ok().filter(|n| Self::SIZES.contains(n));
                self.size = n.unwrap_or(self.size);
            }
            "ligatures" => self.ligatures = on,
            "scheme" => self.scheme = v.into(),
            "solid" => {
                let n = v.parse().ok().filter(|n| *n <= 100);
                self.solid = n.unwrap_or(self.solid);
            }
            "cursor" => self.cursor = Cursor::parse(v).unwrap_or_default(),
            "blink" => self.blink = on,
            "copy_on_select" => self.copy_on_select = on,
            "right_click" => self.right_click = RightClick::parse(v).unwrap_or_default(),
            "ask_paste" => self.ask_paste = on,
            "bell" => self.bell = Bell::parse(v).unwrap_or_default(),
            "restore" => self.restore = on,
            "close_on_exit" => self.close_on_exit = on,
            "start" => self.start = v.into(),
            "scrollback" => {
                let n = v.parse::<u32>().ok();
                self.scrollback = n.map_or(self.scrollback, |n| n.clamp(100, 1_000_000));
            }
            "quake" => self.quake = on,
            "handed" => self.handed = Handed::parse(v).unwrap_or_default(),
            "marks" => self.marks = v != "false",
            _ => return false,
        }
        true
    }

    pub fn to_text(&self) -> String {
        let mut s = format!(
            "font = {}\nsize = {}\nligatures = {}\nscheme = {}\nsolid = {}\ncursor = {}\n\
             blink = {}\ncopy_on_select = {}\nright_click = {}\nask_paste = {}\nbell = {}\n\
             restore = {}\nclose_on_exit = {}\nstart = {}\nscrollback = {}\nquake = {}\n\
             handed = {}\nmarks = {}\n",
            self.font,
            self.size,
            self.ligatures,
            self.scheme,
            self.solid,
            self.cursor.name(),
            self.blink,
            self.copy_on_select,
            self.right_click.name(),
            self.ask_paste,
            self.bell.name(),
            self.restore,
            self.close_on_exit,
            self.start,
            self.scrollback,
            self.quake,
            self.handed.name(),
            self.marks,
        );
        let top = self.unknown.iter().position(|l| l.starts_with('['));
        let (top, sections) = self.unknown.split_at(top.unwrap_or(self.unknown.len()));
        for l in top {
            s.push_str(l);
            s.push('\n');
        }
        for p in &self.profiles {
            s.push_str(&p.to_text());
        }
        for c in &self.schemes {
            let colors: Vec<String> = c.ansi.iter().map(|c| color_text(*c)).collect();
            s.push_str(&format!(
                "\n[scheme {}]\ncolors = {}\ntext = {}\nbackground = {}\ncursor = {}\n",
                c.name,
                colors.join(" "),
                color_text(c.fg),
                color_text(c.bg),
                color_text(c.cursor),
            ));
        }
        if !sections.is_empty() {
            s.push('\n');
        }
        for l in sections {
            s.push_str(l);
            s.push('\n');
        }
        s
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let new = p.with_extension("ini.new");
        std::fs::write(&new, self.to_text())?;
        std::fs::rename(new, p)
    }

    /// All schemes there are: those that come with Terminal, and the user's.
    pub fn all_schemes(&self) -> Vec<Scheme> {
        let mut v = Scheme::built_in();
        v.retain(|b| !self.schemes.iter().any(|s| s.name == b.name));
        v.extend(self.schemes.iter().cloned());
        v
    }

    /// A scheme by its name, or CrowShell's.
    pub fn scheme(&self, name: &str) -> Scheme {
        let mut all = self.all_schemes();
        let i = all.iter().position(|s| s.name == name);
        let own = all.iter().position(|s| s.name == Scheme::OWN);
        all.swap_remove(i.or(own).unwrap_or(0))
    }

    /// What the user changed about the profile with this name; made when there is none yet.
    pub fn profile_mut(&mut self, name: &str) -> &mut Profile {
        let i = match self.profiles.iter().position(|p| p.name == name) {
            Some(i) => i,
            None => {
                self.profiles.push(Profile {
                    name: name.into(),
                    ..Default::default()
                });
                self.profiles.len() - 1
            }
        };
        &mut self.profiles[i]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_nonsense() {
        let mut t = Terminal {
            font: "Fira Code".into(),
            size: 15,
            cursor: Cursor::Bar,
            right_click: RightClick::Menu,
            handed: Handed::Tab,
            scheme: "Mine".into(),
            marks: false,
            ..Default::default()
        };
        t.profiles.push(Profile {
            name: "My shell = 1".into(),
            command: r#""C:\a b\x.exe" --flag=1"#.into(),
            glyph: Some('\u{E756}'),
            size: Some(11),
            color: Some((1, 2, 255)),
            admin: true,
            ..Default::default()
        });
        let mut s = Scheme::built_in().remove(5);
        s.name = "Mine".into();
        t.schemes.push(s.clone());
        assert_eq!(Terminal::parse(&t.to_text()), t);
        assert_eq!(t.scheme("Mine"), s);
        assert_eq!(t.scheme("gone").name, Scheme::OWN);

        // What a newer version wrote stays, in its place.
        let odd = "size = 900\nnew = 1\ncursor = star\n[profile ]\n[thing x]\na = b\n\
                   [scheme broken]\ncolors = #fff\n[profile P]\ncommand = c\n";
        let t = Terminal::parse(odd);
        assert_eq!((t.size, t.cursor), (13, Cursor::Block));
        assert_eq!((t.profiles.len(), t.schemes.len()), (1, 0));
        let again = t.to_text();
        assert!(again.contains("new = 1\n"));
        assert!(again.ends_with("[thing x]\na = b\n"));
        assert_eq!(Terminal::parse(&again), t);
    }

    #[test]
    fn schemes_are_whole() {
        let all = Scheme::built_in();
        assert_eq!(all[0].name, Scheme::OWN);
        for (i, s) in all.iter().enumerate() {
            assert!(all[..i].iter().all(|o| o.name != s.name));
            assert_ne!(s.fg, s.bg);
        }
        assert_eq!(all.iter().filter(|s| s.light()).count(), 2);
        assert_eq!(color("#0a84FF"), Some((10, 132, 255)));
        assert_eq!(color("red"), None);
        assert_eq!(color_text((10, 132, 255)), "#0a84ff");
    }
}
