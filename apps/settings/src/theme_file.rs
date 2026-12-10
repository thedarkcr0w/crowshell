//! Windows' own themes (`.theme`, and the packs `.themepack` and `.deskthemepack`, which are
//! cabinets with the pictures in them): read into one of ours.
//!
//! <https://learn.microsoft.com/en-us/windows/win32/controls/themesfileformat-overview>

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crow_win32::startup::expand_env;
use crow_win32::{codepage, elevated, personalize, pointers, soundscheme};

use crate::themes::{self, Rotation, Theme, Wall};

const PACKS: [&str; 2] = ["themepack", "deskthemepack"];

fn extension(file: &Path) -> String {
    let e = file.extension().unwrap_or_default();
    e.to_string_lossy().to_lowercase()
}

/// Whether a file is one of Windows' themes.
pub fn is_windows(file: &Path) -> bool {
    let e = extension(file);
    e == "theme" || PACKS.contains(&e.as_str())
}

/// What an `.ini` file says: sections, and what is in them, in small letters.
type Ini = HashMap<String, HashMap<String, String>>;

/// (Pure; unit tested.)
fn ini(text: &str) -> Ini {
    let mut out = Ini::new();
    let mut section = String::new();
    for l in text.lines().map(str::trim) {
        if let Some(s) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = s.to_lowercase();
        } else if let Some((k, v)) = l.split_once('=')
            && !l.starts_with(';')
        {
            let of = out.entry(section.clone()).or_default();
            of.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    out
}

fn text_of(b: &[u8]) -> String {
    match b {
        [0xFF, 0xFE, rest @ ..] => {
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            String::from_utf16_lossy(&units)
        }
        b => match std::str::from_utf8(b) {
            Ok(t) => t.trim_start_matches('\u{FEFF}').into(),
            Err(_) => codepage::decode(codepage::ansi(), b),
        },
    }
}

/// Whether a path, or where a name is from ("@\\\\pc\\x.dll,-1"), is on another PC. Only to ask
/// whether something is there signs this user in on that PC, whosever it is: a theme from the
/// internet must not make that happen.
fn far(name: &str) -> bool {
    let n = name.trim_start_matches(['@', '"', ' ']).replace('/', "\\");
    n.starts_with("\\\\")
}

/// A file or folder named in a theme that is in `dir`; nothing (a name no file has) for one on
/// another PC than the theme.
fn place(name: &str, dir: &Path) -> PathBuf {
    let p = placed(name, dir);
    match far(&p.to_string_lossy()) && !p.starts_with(dir) {
        true => PathBuf::from("?"),
        false => p,
    }
}

fn placed(name: &str, dir: &Path) -> PathBuf {
    let n = name.trim().trim_matches('"');
    let lower = n.to_lowercase();
    let n = if lower.starts_with("%resourcedir%") {
        format!("%SystemRoot%\\Resources{}", &n["%resourcedir%".len()..])
    } else if lower.starts_with("%themedir%") {
        let rest = n["%themedir%".len()..].trim_start_matches('\\');
        return dir.join(rest);
    } else {
        n.to_string()
    };
    // What isn't a full path is beside the theme.
    dir.join(expand_env(&n))
}

/// Reads a theme's text; it is in `dir`. `there` asks the disk. (Pure otherwise; unit
/// tested.)
fn parse(text: &str, dir: &Path, there: &dyn Fn(&Path) -> bool) -> Theme {
    let all = ini(text);
    let get = |s: &str, k: &str| {
        let v = all.get(s).and_then(|s| s.get(k));
        v.map(String::as_str).filter(|v| !v.is_empty())
    };
    let mut t = Theme {
        name: get("theme", "displayname").unwrap_or_default().into(),
        ..Default::default()
    };
    if let Some(w) = get("control panel\\desktop", "wallpaper") {
        let f = place(w, dir);
        if there(&f) {
            t.wall = Wall::File(f.to_string_lossy().into_owned());
        }
    }
    // Several pictures that take turns.
    if let Some(root) = get("slideshow", "imagesrootpath") {
        let root = place(root, dir);
        let ms: Option<u64> = get("slideshow", "interval").and_then(|n| n.parse().ok());
        if there(&root) {
            t.rotation = Some(Rotation {
                folders: vec![root.to_string_lossy().into_owned()],
                seconds: (ms.unwrap_or(1_800_000) / 1000).clamp(10, 86_400) as u32,
                shuffle: get("slideshow", "shuffle") == Some("1"),
            });
        }
    }
    let automatic = get("visualstyles", "autocolorization") == Some("1");
    if let Some(c) = get("visualstyles", "colorizationcolor").filter(|_| !automatic) {
        let hex = c.to_lowercase();
        let n = u32::from_str_radix(hex.trim_start_matches("0x"), 16).ok();
        t.accent = n.map(|n| ((n >> 16) as u8, (n >> 8) as u8, n as u8));
    }
    t.light = match get("visualstyles", "appmode").map(str::to_lowercase) {
        Some(m) if m == "light" => Some(true),
        Some(m) if m == "dark" => Some(false),
        _ => None,
    };
    t.sounds = get("sounds", "schemename").map(Into::into);
    let files: Vec<String> = pointers::ROLES
        .iter()
        .map(
            |(id, _)| match get("control panel\\cursors", &id.to_lowercase()) {
                Some(f) if place(f, dir) != Path::new("?") => {
                    place(f, dir).to_string_lossy().into_owned()
                }
                _ => String::new(),
            },
        )
        .collect();
    if files.iter().any(|f| !f.is_empty()) && files.iter().all(|f| !f.contains(',')) {
        t.pointers = Some(format!("files:{}", files.join(",")));
    }
    let saver = get("boot", "scrnsave.exe").map(|s| place(s, dir));
    if let Some(s) = saver.filter(|s| there(s)) {
        t.saver = Some(s.to_string_lossy().into_owned());
    }
    t
}

/// The sounds a theme brings: what for, and the file.
fn sounds(text: &str, dir: &Path) -> Vec<(String, String)> {
    const APPS: &str = "appevents\\schemes\\apps\\";
    let mut out = Vec::new();
    for (section, of) in ini(text) {
        let Some(rest) = section.strip_prefix(APPS) else {
            continue;
        };
        let mut parts = rest.split('\\');
        let event = parts.nth(1).unwrap_or_default();
        let f = of.get("defaultvalue").map(|f| place(f, dir));
        if let Some(f) = f.filter(|f| f.is_file() && !event.is_empty()) {
            out.push((event.to_string(), f.to_string_lossy().into_owned()));
        }
    }
    out
}

/// Unpacks a pack into a folder: where its theme is.
fn unpack(file: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    std::fs::create_dir_all(dir)?;
    // (By the file itself: it doesn't understand every name.)
    let done = Command::new(elevated::system32("tar.exe"))
        .args(["-xf", "-"])
        .current_dir(dir)
        .stdin(std::fs::File::open(file)?)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW)
        .status()?;
    let mut all = std::fs::read_dir(dir)?.flatten().map(|e| e.path());
    let theme = all.find(|p| extension(p) == "theme");
    match theme {
        Some(t) if done.success() => Ok(t),
        _ => Err(std::io::Error::other("it can't be unpacked")),
    }
}

/// Takes one of Windows' themes among the user's.
pub fn import(from: &Path) -> std::io::Result<Theme> {
    let stem = from.file_stem().unwrap_or_default().to_string_lossy();
    let file = match PACKS.contains(&extension(from).as_str()) {
        true => {
            let plain: String = stem
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '-' })
                .collect();
            let dir = themes::folder().ok_or_else(|| std::io::Error::other("no folder for it"))?;
            unpack(from, &dir.join(plain))?
        }
        false => from.to_path_buf(),
    };
    let dir = file.parent().unwrap_or(&file).to_path_buf();
    let text = text_of(&std::fs::read(&file)?);
    if !ini(&text).contains_key("theme") {
        return Err(std::io::Error::other("it is not a theme"));
    }
    let mut t = parse(&text, &dir, &|p| p.exists());
    t.saver = t.saver.filter(|s| themes::may_bring(s));
    let resolved = |n: &str| match far(&expand_env(n)) {
        true => None,
        false => personalize::resolve_name(n),
    };
    let name = resolved(&t.name);
    t.name = name.unwrap_or_default().chars().take(60).collect();
    if t.name.is_empty() {
        t.name = stem.chars().take(60).collect();
    }
    if themes::own().iter().any(|o| o.name == t.name) {
        t.name.push_str(" (Windows)");
    }
    // Sounds by the name of a scheme that is there, or that comes with it.
    let store = soundscheme::user();
    let mine = sounds(&text, &dir);
    let scheme = t.sounds.take();
    let scheme = scheme.and_then(|s| resolved(&s));
    t.sounds = match store
        .schemes()
        .into_iter()
        .find(|s| Some(&s.name) == scheme.as_ref())
    {
        Some(s) => Some(s.name),
        None if mine.is_empty() => None,
        None => {
            let name = t.name.clone();
            store.install(&name, &mine).ok().map(|_| name)
        }
    };
    // A scheme of pointers that is known goes by its name.
    if let Some(list) = t.pointers.as_ref().and_then(|p| p.strip_prefix("files:")) {
        let files = pointers::split(list);
        let mut known = pointers::user().schemes().into_iter();
        if let Some(s) = known.find(|s| s.files == files) {
            t.pointers = Some(s.name);
        }
    }
    t.keep()?;
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "; A theme\r\n[Theme]\r\nDisplayName=Lake\r\n\
        [Control Panel\\Cursors]\r\nArrow=%SystemRoot%\\cursors\\a.cur\r\nHelp=\r\n\
        [Control Panel\\Desktop]\r\nWallpaper=DesktopBackground\\img1.jpg\r\n\
        [VisualStyles]\r\nAutoColorization=0\r\nColorizationColor=0XC4680081\r\nAppMode=Dark\r\n\
        [Slideshow]\r\nInterval=600000\r\nShuffle=1\r\nImagesRootPath=DesktopBackground\r\n\
        [Sounds]\r\nSchemeName=@mmres.dll,-800\r\n[boot]\r\nSCRNSAVE.EXE=\r\n";

    #[test]
    fn windows_themes_are_read() {
        let dir = Path::new(r"C:\themes\lake");
        let t = parse(TEXT, dir, &|p| p.starts_with(dir));
        assert_eq!(t.name, "Lake");
        assert_eq!(
            t.wall,
            Wall::File(r"C:\themes\lake\DesktopBackground\img1.jpg".into())
        );
        assert_eq!((t.accent, t.light), (Some((0x68, 0, 0x81)), Some(false)));
        let r = t.rotation.unwrap();
        assert_eq!(r.folders, [r"C:\themes\lake\DesktopBackground"]);
        assert_eq!((r.seconds, r.shuffle), (600, true));
        assert!(t.saver.is_none());
        assert!(
            t.pointers
                .unwrap()
                .ends_with(r"\cursors\a.cur,,,,,,,,,,,,,,,,")
        );
        // What isn't there is left out.
        let t = parse(TEXT, dir, &|_| false);
        assert_eq!((t.wall, t.rotation), (Wall::Keep, None));
        let t = parse("nonsense", dir, &|_| true);
        assert!(t.name.is_empty());
    }

    #[test]
    fn nothing_is_asked_of_another_pc() {
        let dir = Path::new(r"C:\themes\x");
        let asked = std::cell::RefCell::new(Vec::new());
        let there = |p: &Path| {
            asked.borrow_mut().push(p.to_path_buf());
            true
        };
        let text = "[Theme]\nDisplayName=@\\\\pc\\x\\y.dll,-1\n\
            [Control Panel\\Desktop]\nWallpaper=\\\\pc\\x\\a.jpg\n\
            [Control Panel\\Cursors]\nArrow=//pc/x/a.cur\n\
            [Slideshow]\nImagesRootPath=%ThemeDir%\\..\\y\n\
            [boot]\nSCRNSAVE.EXE=\\\\?\\UNC\\pc\\x\\a.scr\n";
        let t = parse(text, dir, &there);
        assert!(asked.borrow().iter().all(|p| !far(&p.to_string_lossy())));
        assert!(far(&t.name));
        assert!(t.pointers.is_none(), "{:?}", t.pointers);
        // One that is there itself brings its own.
        let dir = Path::new(r"\\pc\themes\x");
        assert_eq!(place(r"%ThemeDir%\a.jpg", dir), dir.join("a.jpg"));
        assert_eq!(place(r"\\other\a.jpg", dir), Path::new("?"));
    }

    #[test]
    fn text_comes_in_several_ways() {
        let wide: Vec<u8> = "\u{FEFF}[Theme]"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(text_of(&wide), "[Theme]");
        assert_eq!(text_of(b"\xEF\xBB\xBF[Theme]"), "[Theme]");
        assert_eq!(text_of(b"; \xA9"), "; ©");
        assert!(is_windows(Path::new(r"C:\a.DeskThemePack")));
        assert!(!is_windows(Path::new(r"C:\a.crowtheme")));
    }

    /// The themes that come with Windows.
    #[test]
    fn windows_own_are_themes() {
        let dir = crow_win32::elevated::system32("..\\Resources\\Themes");
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if extension(&p) == "theme" {
                let text = text_of(&std::fs::read(&p).unwrap());
                let t = parse(&text, p.parent().unwrap(), &|p| p.exists());
                assert!(!t.name.is_empty(), "{}", p.display());
            }
        }
    }
}
