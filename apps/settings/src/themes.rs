//! Themes: the wallpaper, the colors, Aero-glass, the sounds and the screen saver under one
//! name. CrowShell's own are below; the user's are files in `%LOCALAPPDATA%\CrowShell\themes`
//! (`.crowtheme`: `key = value` lines, as in `settings.ini`), which can be given away with
//! their picture inside.

use std::path::{Path, PathBuf};
use std::process::Command;

use crow_config::saver::{STYLES, Saver};
use crow_config::{GlassEffect, Settings};
use crow_render::{Color, Renderer};
use crow_win32::personalize::{self, Switch};
use crow_win32::{filesapp, monitor, pointers, screensaver, soundscheme, wallpaper};

use crate::{chimes, pointer_art};

/// How pointers that have no scheme's name are written.
const FILES: &str = "files:";

pub const EXTENSION: &str = "crowtheme";
/// How it was before the last theme.
const BEFORE: &str = "before.crowtheme";
/// What it is called then, when it was no theme's.
pub const UNNAMED: &str = "Before";
/// Pictures larger than this are not put in a theme that is given away.
const MOST: u64 = 24 * 1024 * 1024;

pub type Rgb = (u8, u8, u8);

/// The picture a theme shows.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Wall {
    /// The one there is stays.
    #[default]
    Keep,
    /// One CrowShell draws (`crowshell-saver --wallpaper`).
    Art(String),
    File(String),
}

/// Aero-glass, as in the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glass {
    pub effect: GlassEffect,
    pub tint: u8,
    pub window_tint: u8,
    pub shine: u8,
    pub grain: u8,
    pub color: Option<Rgb>,
}

/// Pictures that change by themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rotation {
    pub folders: Vec<String>,
    pub seconds: u32,
    pub shuffle: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Theme {
    pub name: String,
    pub wall: Wall,
    pub rotation: Option<Rotation>,
    pub accent: Option<Rgb>,
    /// Light or dark apps and Windows.
    pub light: Option<bool>,
    pub glass: Option<Glass>,
    /// What the scheme is called.
    pub sounds: Option<String>,
    /// One of CrowShell's, a file, or "none".
    pub saver: Option<String>,
    /// The name of a scheme, or the files themselves ("files:a,b,...").
    pub pointers: Option<String>,
    /// Where it is kept; none: one of CrowShell's own.
    pub file: Option<PathBuf>,
}

/// The themes CrowShell has.
pub fn own() -> Vec<Theme> {
    let glass = |effect, tint, window_tint, shine, grain, color| Glass {
        effect,
        tint,
        window_tint,
        shine,
        grain,
        color: Some(color),
    };
    let theme = |name: &str, art: &str, accent, light, glass, sounds: &str, saver: &str| Theme {
        name: name.into(),
        wall: Wall::Art(art.into()),
        rotation: None,
        accent: Some(accent),
        light: Some(light),
        glass: Some(glass),
        sounds: Some(sounds.into()),
        saver: Some(saver.into()),
        pointers: Some(match light {
            true => "CrowShell Dark".into(),
            false => "CrowShell Light".into(),
        }),
        file: None,
    };
    use GlassEffect::{Blurry, Clear, Frosted};
    vec![
        Theme {
            name: "CrowShell".into(),
            light: Some(false),
            ..Default::default()
        },
        theme(
            "Aero",
            "aero",
            (38, 140, 222),
            false,
            glass(Blurry, 38, 46, 74, 30, (44, 112, 176)),
            "CrowShell Glass",
            "bubbles",
        ),
        theme(
            "Luna",
            "luna",
            (58, 110, 235),
            true,
            glass(Blurry, 66, 62, 66, 30, (24, 72, 178)),
            "CrowShell Retro",
            "pipes",
        ),
        theme(
            "Royale Noir",
            "royale",
            (156, 92, 230),
            false,
            glass(Blurry, 64, 62, 40, 30, (30, 16, 44)),
            "CrowShell Retro",
            "ribbons",
        ),
        theme(
            "Graphite",
            "graphite",
            (124, 136, 160),
            false,
            glass(Frosted, 66, 66, 30, 60, (34, 36, 42)),
            "CrowShell Wood",
            "mystify",
        ),
        theme(
            "Clear",
            "clear",
            (28, 150, 206),
            true,
            glass(Clear, 34, 52, 70, 20, (58, 104, 128)),
            "CrowShell Glass",
            "ribbons",
        ),
        theme(
            "Midnight",
            "midnight",
            (94, 138, 255),
            false,
            glass(Blurry, 56, 56, 44, 30, (12, 20, 46)),
            "CrowShell Glass",
            "aurora",
        ),
    ]
}

pub fn folder() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join("themes"))
}

fn hex((r, g, b): Rgb) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

impl Theme {
    /// How it looks now.
    pub fn now(name: &str) -> Self {
        let s = Settings::load();
        let t = personalize::theme();
        let store = soundscheme::user();
        let scheme = store.current();
        let sounds = store
            .schemes()
            .into_iter()
            .find(|x| x.id == scheme)
            .map(|x| x.name);
        let state = screensaver::read();
        let saver = match state.file {
            None => "none".to_string(),
            Some(f) if saver_is_ours(&f) => Saver::load().style,
            Some(f) => f,
        };
        let wall = monitor::primary()
            .and_then(|m| wallpaper::for_monitor(m.monitor).ok())
            .and_then(|w| w.path);
        let (scheme, files) = pointers::user().now();
        let known = pointers::user().schemes();
        let known = scheme.starts_with("CrowShell ") || known.iter().any(|s| s.name == scheme);
        let pointers = match known {
            true => scheme,
            false => format!("{FILES}{}", files.join(",")),
        };
        Self {
            pointers: Some(pointers),
            name: name.into(),
            wall: wall.map_or(Wall::Keep, Wall::File),
            rotation: s.wallpaper_rotate.then(|| Rotation {
                folders: s.wallpaper_folders.clone(),
                seconds: s.wallpaper_seconds,
                shuffle: s.wallpaper_shuffle,
            }),
            accent: s.accent,
            light: Some(t.apps_light),
            glass: s.aero_glass.then_some(Glass {
                effect: s.glass_effect,
                tint: s.glass_tint,
                window_tint: s.glass_window_tint,
                shine: s.glass_shine,
                grain: s.glass_grain,
                color: s.glass_color,
            }),
            sounds,
            saver: Some(saver),
            file: None,
        }
    }

    /// Reads a theme; a picture in it comes back beside it.
    pub fn parse(text: &str) -> (Self, Option<(String, Vec<u8>)>) {
        // Colors, glass and the pictures' folders are spelled as in the settings.
        let (s, _) = Settings::parse(text);
        let mut t = Self {
            accent: s.accent,
            glass: s.aero_glass.then_some(Glass {
                effect: s.glass_effect,
                tint: s.glass_tint,
                window_tint: s.glass_window_tint,
                shine: s.glass_shine,
                grain: s.glass_grain,
                color: s.glass_color,
            }),
            rotation: s.wallpaper_rotate.then_some(Rotation {
                folders: s.wallpaper_folders,
                seconds: s.wallpaper_seconds,
                shuffle: s.wallpaper_shuffle,
            }),
            ..Default::default()
        };
        let (mut picture, mut data) = (None, None);
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            let some = || Some(v.to_string()).filter(|v| !v.is_empty());
            match k.trim() {
                "theme.name" => t.name = v.chars().take(60).collect(),
                "theme.wallpaper" => {
                    t.wall = match v.strip_prefix("art:") {
                        Some(art) => Wall::Art(art.into()),
                        None => some().map_or(Wall::Keep, Wall::File),
                    }
                }
                "theme.light" => t.light = Some(v == "true"),
                "theme.sounds" => t.sounds = some(),
                "theme.saver" => t.saver = some(),
                "theme.pointers" => t.pointers = some(),
                "theme.picture" => picture = some(),
                "theme.picture_data" => data = decode(v),
                _ => {}
            }
        }
        (t, picture.zip(data))
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from("# A theme of CrowShell's (Settings > Themes).\n");
        let mut line = |k: &str, v: &str| out.push_str(&format!("{k} = {v}\n"));
        line("theme.name", &self.name);
        match &self.wall {
            Wall::Keep => {}
            Wall::Art(a) => line("theme.wallpaper", &format!("art:{a}")),
            Wall::File(f) => line("theme.wallpaper", f),
        }
        if let Some(l) = self.light {
            line("theme.light", if l { "true" } else { "false" });
        }
        if let Some(s) = &self.sounds {
            line("theme.sounds", s);
        }
        if let Some(s) = &self.saver {
            line("theme.saver", s);
        }
        if let Some(p) = &self.pointers {
            line("theme.pointers", p);
        }
        line("accent", &self.accent.map_or("default".to_string(), hex));
        line(
            "glass.on",
            if self.glass.is_some() {
                "true"
            } else {
                "false"
            },
        );
        if let Some(g) = self.glass {
            let effect = match g.effect {
                GlassEffect::Clear => "clear",
                GlassEffect::Blurry => "blurry",
                GlassEffect::Frosted => "frosted",
            };
            line("glass.effect", effect);
            for (k, n) in [
                ("glass.tint", g.tint),
                ("glass.window_tint", g.window_tint),
                ("glass.shine", g.shine),
                ("glass.grain", g.grain),
            ] {
                line(k, &n.to_string());
            }
            line("glass.color", &g.color.map_or("default".to_string(), hex));
        }
        if let Some(r) = &self.rotation {
            line("wallpaper.rotate", "true");
            line("wallpaper.folders", &r.folders.join("|"));
            line("wallpaper.seconds", &r.seconds.to_string());
            line(
                "wallpaper.shuffle",
                if r.shuffle { "true" } else { "false" },
            );
        }
        out
    }

    /// A theme in a file; a picture inside is put beside it.
    fn read(file: &Path) -> std::io::Result<Self> {
        let text = std::fs::read_to_string(file)?;
        let (mut t, picture) = Self::parse(&text);
        if t.name.is_empty() {
            return Err(std::io::Error::other("it is not a theme of CrowShell's"));
        }
        if let Some((name, data)) = picture
            && let Some(dir) = file.parent()
        {
            let stem = file.file_stem().unwrap_or_default().to_string_lossy();
            let ext = Path::new(&name)
                .extension()
                .map(|x| x.to_string_lossy().to_lowercase())
                .filter(|x| ["jpg", "jpeg", "png", "bmp", "webp"].contains(&x.as_str()));
            if let Some(ext) = ext {
                let f = dir.join(format!("{stem}.{ext}"));
                if !f.is_file() {
                    std::fs::write(&f, data)?;
                }
                t.wall = Wall::File(f.to_string_lossy().into_owned());
            }
        }
        t.file = Some(file.to_path_buf());
        Ok(t)
    }

    /// The file a theme of this name is kept in.
    fn place(name: &str) -> Option<PathBuf> {
        Some(folder()?.join(file_name(name)))
    }

    /// Keeps it among the user's themes.
    pub fn keep(&self) -> std::io::Result<()> {
        let f = Self::place(&self.name)
            .ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(f, self.to_text())
    }

    /// Writes it into a file to give away, with its picture inside.
    pub fn export(&self, to: &Path) -> std::io::Result<()> {
        let mut t = self.clone();
        // Folders and files are only on this PC.
        t.rotation = None;
        t.pointers = t.pointers.filter(|p| !p.starts_with(FILES));
        let mut text = t.to_text();
        if let Wall::File(f) = &self.wall
            && let Ok(m) = std::fs::metadata(f)
            && m.len() <= MOST
        {
            t.wall = Wall::Keep;
            text = t.to_text();
            let name = Path::new(f).file_name().unwrap_or_default();
            text.push_str(&format!("theme.picture = {}\n", name.to_string_lossy()));
            text.push_str(&format!(
                "theme.picture_data = {}\n",
                encode(&std::fs::read(f)?)
            ));
        }
        std::fs::write(to, text)
    }

    /// Takes a theme from a file among the user's.
    pub fn import(from: &Path) -> std::io::Result<Self> {
        if crate::theme_file::is_windows(from) {
            return crate::theme_file::import(from);
        }
        let text = tamed(&std::fs::read_to_string(from)?);
        let (t, _) = Self::parse(&text);
        let dir = folder()
            .filter(|_| !t.name.is_empty())
            .ok_or_else(|| std::io::Error::other("it is not a theme of CrowShell's"))?;
        std::fs::create_dir_all(&dir)?;
        let to = place_for(&dir, &t.name, &text);
        std::fs::write(&to, text)?;
        Self::read(&to)
    }

    /// The picture on this display: drawn now, if it has to be.
    fn picture(&self) -> Result<Option<PathBuf>, String> {
        match &self.wall {
            Wall::Keep => Ok(None),
            Wall::File(f) if Path::new(f).is_file() => Ok(Some(f.into())),
            Wall::File(f) => Err(format!("{f} is not there any more")),
            Wall::Art(art) => {
                let size = monitor::primary().map_or((1920, 1080), |m| {
                    (m.monitor.width() as u32, m.monitor.height() as u32)
                });
                let dir = folder().ok_or("LOCALAPPDATA is not set")?;
                let _ = std::fs::create_dir_all(&dir);
                let f = dir.join(format!("{art}-{}x{}.jpg", size.0, size.1));
                if f.is_file() || draw(art, size, &f) {
                    Ok(Some(f))
                } else {
                    Err("The wallpaper can't be drawn".into())
                }
            }
        }
    }

    /// Makes everything look and sound as it says. Takes a moment (pictures and sounds may
    /// have to be made): not on the window's thread. `Err`: what went wrong; the rest is
    /// done.
    pub fn apply(&self) -> Result<(), String> {
        let mut wrong = Vec::new();
        let mut s = Settings::load();
        let picture = self.picture().unwrap_or_else(|e| {
            wrong.push(e);
            None
        });
        s.theme = match self.name.as_str() {
            UNNAMED => String::new(),
            n => n.into(),
        };
        s.accent = self.accent;
        s.aero_glass = self.glass.is_some();
        if let Some(g) = self.glass {
            s.glass_effect = g.effect;
            s.glass_tint = g.tint;
            s.glass_window_tint = g.window_tint;
            s.glass_shine = g.shine;
            s.glass_grain = g.grain;
            s.glass_color = g.color;
        }
        match &self.rotation {
            Some(r) => {
                s.wallpaper_rotate = true;
                s.wallpaper_folders = r.folders.clone();
                s.wallpaper_seconds = r.seconds;
                s.wallpaper_shuffle = r.shuffle;
            }
            // Its own picture is to stay.
            None if self.wall != Wall::Keep => s.wallpaper_rotate = false,
            None => {}
        }
        let mut note = |what: &str, r: Result<(), String>| {
            if let Err(e) = r {
                wrong.push(format!("{what}: {e}"));
            }
        };
        let windows = |r: crow_win32::Result<()>| r.map_err(|e| e.message().to_string());
        note("Settings", s.save().map_err(|e| e.to_string()));
        if let Some(p) = picture {
            note(
                "Wallpaper",
                windows(wallpaper::set_all(&p.to_string_lossy())),
            );
        }
        if let Some(l) = self.light {
            let now = personalize::theme();
            if now.apps_light != l {
                note("Colors", windows(personalize::set(Switch::AppsLight, l)));
            }
            if now.system_light != l {
                note("Colors", windows(personalize::set(Switch::SystemLight, l)));
            }
        }
        if let Some(name) = self.sounds.as_ref().filter(|_| s.theme_sounds) {
            note("Sounds", use_sounds(name));
        }
        if let Some(saver) = self.saver.as_ref().filter(|_| s.theme_saver) {
            note("Screen saver", use_saver(saver));
        }
        if let Some(p) = self.pointers.as_ref().filter(|_| s.theme_pointers) {
            note("Mouse pointers", use_pointers(p, self.accent));
        }
        crate::tell_dock();
        match wrong.is_empty() {
            true => Ok(()),
            false => Err(wrong.join("; ")),
        }
    }

    /// Keeps how it looks now, then uses this one.
    pub fn choose(&self) -> Result<(), String> {
        if let Some(dir) = folder() {
            let _ = std::fs::create_dir_all(&dir);
            let before = Settings::load().theme;
            let before = Theme::now(if before.is_empty() { UNNAMED } else { &before });
            std::fs::write(dir.join(BEFORE), before.to_text()).map_err(|e| e.to_string())?;
        }
        self.apply()
    }
}

/// The name of the file a theme is kept in (pure; unit tested).
fn file_name(name: &str) -> String {
    let plain: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let f = format!("{}.{EXTENSION}", plain.to_lowercase());
    match f == BEFORE {
        true => format!("-{f}"), // that one is for going back
        false => f,
    }
}

/// Where a theme that came from somewhere goes: not in the place of another one.
fn place_for(dir: &Path, name: &str, text: &str) -> PathBuf {
    let f = file_name(name);
    let stem = f.trim_end_matches(EXTENSION).trim_end_matches('.');
    let mut all = (1..).map(|n| match n {
        1 => dir.join(&f),
        n => dir.join(format!("{stem}-{n}.{EXTENSION}")),
    });
    let free = |p: &PathBuf| match std::fs::read_to_string(p) {
        Ok(t) => t == text,
        Err(_) => !p.exists(),
    };
    all.find(free).unwrap_or_default()
}

/// Whether a theme that came from somewhere may bring this screen saver: Windows runs it when
/// nobody is there, so only one of ours, or one of Windows' own (pure but for where Windows
/// is; unit tested).
pub fn may_bring(saver: &str) -> bool {
    if saver == "none" || STYLES.iter().any(|(id, _)| *id == saver) {
        return true;
    }
    let saver = saver.to_lowercase();
    ["system32", "syswow64"].iter().any(|d| {
        let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let rest = saver.strip_prefix(&format!("{windows}\\{d}\\").to_lowercase());
        rest.is_some_and(|f| f.ends_with(".scr") && !f.contains(['\\', '/']))
    })
}

/// The text of a theme that came from somewhere, without a screen saver it may not bring.
fn tamed(text: &str) -> String {
    let keep = |l: &&str| match l.split_once('=') {
        Some((k, v)) if k.trim() == "theme.saver" => may_bring(v.trim()),
        _ => true,
    };
    text.lines()
        .filter(keep)
        .map(|l| format!("{l}\n"))
        .collect()
}

/// How it was before the last theme, if that is known.
pub fn before() -> Option<Theme> {
    Theme::read(&folder()?.join(BEFORE)).ok()
}

/// The user's themes.
pub fn users() -> Vec<Theme> {
    let files = folder()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten();
    let mut out: Vec<Theme> = files
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == EXTENSION)
                && p.file_name().is_some_and(|n| n != BEFORE)
        })
        .filter_map(|p| Theme::read(&p).ok())
        .collect();
    out.sort_by_cached_key(|t| t.name.to_lowercase());
    out
}

fn use_sounds(name: &str) -> Result<(), String> {
    let store = soundscheme::user();
    let known = store.schemes().into_iter().find(|s| s.name == name);
    let made = name
        .strip_prefix("CrowShell ")
        .filter(|f| chimes::FAMILIES.iter().any(|x| x.0 == *f));
    let id = match (known, made) {
        (Some(s), _) => s.id,
        (None, Some(family)) => {
            let sounds = chimes::make(family).map_err(|e| e.to_string())?;
            store
                .install(name, &sounds)
                .map_err(|e| e.message().to_string())?
        }
        (None, None) => return Err(format!("there is no scheme \u{201C}{name}\u{201D}")),
    };
    store.choose(&id).map_err(|e| e.message().to_string())
}

fn use_pointers(p: &str, accent: Option<Rgb>) -> Result<(), String> {
    let windows = |r: crow_win32::Result<()>| r.map_err(|e| e.message().to_string());
    let store = pointers::user();
    if let Some(list) = p.strip_prefix(FILES) {
        return windows(pointers::choose("", &pointers::split(list), false));
    }
    if p.starts_with("CrowShell ") {
        let (r, g, b) = accent.unwrap_or((10, 132, 255));
        // As large as they are.
        let size = pointer_art::size_of(&store.now().1).unwrap_or(0);
        let made = Renderer::new()
            .and_then(|x| pointer_art::choose(&x, p, size, Color::rgba(r, g, b, 1.0)));
        return windows(made);
    }
    match store.schemes().into_iter().find(|s| s.name == p) {
        Some(s) => windows(pointers::choose(&s.name, &s.files, s.own)),
        None => Err(format!("there is no scheme \u{201C}{p}\u{201D}")),
    }
}

/// CrowShell's program of screen savers, under the name Windows wants where it has one.
pub fn saver_program() -> Option<PathBuf> {
    filesapp::companion("crowshell-saver.scr")
        .or_else(|| filesapp::companion("crowshell-saver.exe"))
}

/// Whether a screen saver's file is CrowShell's, also by its short name.
pub fn saver_is_ours(file: &str) -> bool {
    file.to_lowercase().contains("crowshell-saver")
        || saver_program().is_some_and(|p| screensaver::short(&p).eq_ignore_ascii_case(file))
}

fn use_saver(saver: &str) -> Result<(), String> {
    let windows = |r: crow_win32::Result<()>| r.map_err(|e| e.message().to_string());
    if saver == "none" {
        return windows(screensaver::choose(None));
    }
    if STYLES.iter().any(|(id, _)| *id == saver) {
        let p = saver_program().ok_or("crowshell-saver is not next to Settings")?;
        let mut s = Saver::load();
        s.style = saver.into();
        s.save().map_err(|e| e.to_string())?;
        return windows(screensaver::choose(Some(&screensaver::short(&p))));
    }
    match Path::new(saver).is_file() {
        true => windows(screensaver::choose(Some(saver))),
        false => Err(format!("{saver} is not there")),
    }
}

/// Has a picture of CrowShell's drawn. Waits for it.
pub fn draw(art: &str, size: (u32, u32), to: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let Some(exe) = saver_program() else {
        return false;
    };
    let done = Command::new(exe)
        .args(["--wallpaper", art, &size.0.to_string(), &size.1.to_string()])
        .arg(to)
        .creation_flags(NO_WINDOW)
        .status();
    done.is_ok_and(|s| s.success()) && to.is_file()
}

const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Bytes as base64.
fn encode(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
        for i in 0..4 {
            if i <= c.len() {
                out.push(LETTERS[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut n, mut bits) = (0u32, 0);
    for c in s.trim_end_matches('=').bytes() {
        let v = LETTERS.iter().position(|l| *l == c)? as u32;
        n = n << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn themes_are_read_as_they_are_written() {
        for t in own() {
            let (back, picture) = Theme::parse(&t.to_text());
            assert_eq!(back, t);
            assert!(picture.is_none());
        }
        let t = Theme {
            name: "Mine".into(),
            wall: Wall::File(r"C:\a = b\c.jpg".into()),
            rotation: Some(Rotation {
                folders: vec![r"D:\x".into(), r"E:\y z".into()],
                seconds: 90,
                shuffle: true,
            }),
            saver: Some("none".into()),
            ..Default::default()
        };
        assert_eq!(Theme::parse(&t.to_text()).0, t);
        assert!(Theme::parse("nonsense").0.name.is_empty());
    }

    #[test]
    fn what_comes_from_somewhere_runs_nothing() {
        for good in ["none", "pipes", r"C:\Windows\System32\scrnsave.scr"] {
            assert!(may_bring(good), "{good}");
        }
        for bad in [
            r"\\server\share\x.scr",
            r"C:\Users\x\Downloads\x.scr",
            r"C:\Windows\Temp\x.scr",
            r"C:\Windows\System32\..\Temp\x.scr",
            r"C:\Windows\System32\cmd.exe",
            r"C:\x\crowshell-saver.scr",
            "",
        ] {
            assert!(!may_bring(bad), "{bad}");
        }
        let t = tamed("theme.name = A\ntheme.saver=C:\\x.scr\ntheme.light = true");
        assert_eq!(t, "theme.name = A\ntheme.light = true\n");
        assert_eq!(tamed("theme.saver = pipes\n"), "theme.saver = pipes\n");
    }

    #[test]
    fn a_theme_takes_no_other_ones_place() {
        assert_eq!(file_name("My Theme!"), "my-theme-.crowtheme");
        assert_ne!(file_name("Before"), BEFORE);
        let dir = std::env::temp_dir().join(format!("crow-themes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let put = |text: &str| {
            let p = place_for(&dir, "Lake", text);
            std::fs::write(&p, text).unwrap();
            p.file_name().unwrap().to_string_lossy().into_owned()
        };
        let names = [put("mine"), put("another"), put("mine")];
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            names,
            ["lake.crowtheme", "lake-2.crowtheme", "lake.crowtheme"]
        );
    }

    #[test]
    fn pictures_travel_along() {
        for n in 0..20u8 {
            let b: Vec<u8> = (0..n).map(|i| i.wrapping_mul(91)).collect();
            assert_eq!(decode(&encode(&b)), Some(b));
        }
        assert_eq!(encode(b"Crow"), "Q3Jvdw==");
        assert!(decode("a b").is_none());
        let dir = std::env::temp_dir().join(format!("crow-theme-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pic = dir.join("pic.png");
        std::fs::write(&pic, b"not really").unwrap();
        let t = Theme {
            name: "Mine".into(),
            wall: Wall::File(pic.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let given = dir.join("given.crowtheme");
        t.export(&given).unwrap();
        std::fs::remove_file(&pic).unwrap();
        let back = Theme::read(&given).unwrap();
        let Wall::File(f) = &back.wall else {
            panic!("{:?}", back.wall)
        };
        assert_eq!(std::fs::read(f).unwrap(), b"not really");
        assert!(f.ends_with("given.png"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
