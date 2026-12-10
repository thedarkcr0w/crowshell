//! What CrowShell's Files does for the other apps: a file's Properties, "Open with", and
//! choosing a file or folder, each in a window of Files' (`crowshell-files.exe`, next to every
//! CrowShell app).

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const FILES: &str = "crowshell-files.exe";
/// `CREATE_NO_WINDOW`: no console window for a debug build.
const NO_WINDOW: u32 = 0x0800_0000;
/// A command line holds 32767 characters; longer lists go through a file.
const LONGEST: usize = 30_000;

/// A program of CrowShell's, next to this one.
pub fn companion(exe: &str) -> Option<PathBuf> {
    let here = std::env::current_exe().ok()?.with_file_name(exe);
    if here.is_file() {
        return Some(here);
    }
    // Task Manager's stand-in ([`crate::taskmanager`]) has none next to it. With an
    // administrator's rights it must not run what is where anybody can put it.
    let dir = std::env::var_os("LOCALAPPDATA").filter(|_| !crate::elevation::elevated())?;
    let p = PathBuf::from(dir).join(r"Programs\CrowShell").join(exe);
    p.is_file().then_some(p)
}

fn files() -> std::io::Result<Command> {
    let exe = companion(FILES)
        .ok_or_else(|| std::io::Error::other("CrowShell Files is not next to this app"))?;
    let mut c = Command::new(exe);
    c.creation_flags(NO_WINDOW).stderr(Stdio::null());
    Ok(c)
}

/// Adds paths to a command line; a long list is written to a file that Files deletes.
fn add_paths(c: &mut Command, paths: &[PathBuf]) -> std::io::Result<()> {
    let length: usize = paths.iter().map(|p| p.as_os_str().len() + 3).sum();
    if length < LONGEST {
        c.args(paths);
        return Ok(());
    }
    let name = format!("crowshell-list-{}-{}", std::process::id(), length);
    let list = std::env::temp_dir().join(name);
    let mut f = std::fs::File::create(&list)?;
    for p in paths {
        writeln!(f, "{}", p.to_string_lossy())?;
    }
    let mut arg = std::ffi::OsString::from("@");
    arg.push(list);
    c.arg(arg);
    Ok(())
}

/// The paths of a command line made by `add_paths`.
pub fn paths_of(args: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for a in args {
        match a.strip_prefix('@') {
            Some(list) => {
                let text = std::fs::read_to_string(list).unwrap_or_default();
                out.extend(text.lines().map(PathBuf::from));
                let name = Path::new(list).file_name().map(|n| n.to_string_lossy());
                if name.is_some_and(|n| n.starts_with("crowshell-list-")) {
                    let _ = std::fs::remove_file(list);
                }
            }
            None => out.push(PathBuf::from(a)),
        }
    }
    out
}

/// Shows the properties of files, folders or drives.
pub fn properties(paths: &[PathBuf]) -> std::io::Result<()> {
    let mut c = files()?;
    c.arg("--properties");
    add_paths(&mut c, paths)?;
    c.spawn().map(drop)
}

/// Shows a file in its folder, selected.
pub fn show(file: &Path) -> std::io::Result<()> {
    files()?.arg("--select").arg(file).spawn().map(drop)
}

/// Asks what to open a file with.
pub fn open_with(file: &Path) -> std::io::Result<()> {
    files()?.arg("--open-with").arg(file).spawn().map(drop)
}

/// Asks what all files of a file's kind are to be opened with.
pub fn choose_app(file: &Path) -> std::io::Result<()> {
    let mut c = files()?;
    c.args(["--open-with", "--always"]).arg(file);
    c.spawn().map(drop)
}

/// Moves files to the Recycle Bin, with Files' own windows. Blocks until it is done: worker
/// threads only. False when some stayed.
pub fn recycle(paths: &[PathBuf]) -> std::io::Result<bool> {
    let mut c = files()?;
    c.arg("--recycle");
    add_paths(&mut c, paths)?;
    Ok(c.status()?.success())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Pick {
    #[default]
    Folder,
    File,
    /// Several files.
    Files,
    /// A name for a file to be saved.
    Save,
}

/// What to choose. Only `what` is needed.
#[derive(Clone, Debug, Default)]
pub struct Picker {
    pub what: Pick,
    /// "Wallpaper folder".
    pub title: String,
    /// Where to begin: a folder, or a file in it.
    pub start: Option<PathBuf>,
    /// The kinds of files shown, the first one at first: `("Pictures", "*.jpg;*.png")`.
    pub filters: Vec<(String, String)>,
    /// The name offered for saving.
    pub name: String,
}

/// Lets the user choose files or a folder. Blocks until they did: worker threads only.
/// Nothing when they chose nothing.
///
/// ```no_run
/// use crow_win32::filesapp::{self, Pick, Picker};
/// let chosen = filesapp::pick(&Picker {
///     what: Pick::Folder,
///     title: "Wallpaper folder".into(),
///     ..Default::default()
/// });
/// ```
pub fn pick(p: &Picker) -> std::io::Result<Vec<PathBuf>> {
    let mut c = files()?;
    c.arg("--pick").arg(match p.what {
        Pick::Folder => "folder",
        Pick::File => "file",
        Pick::Files => "files",
        Pick::Save => "save",
    });
    if !p.title.is_empty() {
        c.arg("--title").arg(&p.title);
    }
    if let Some(s) = &p.start {
        c.arg("--start").arg(s);
    }
    if !p.name.is_empty() {
        c.arg("--name").arg(&p.name);
    }
    if !p.filters.is_empty() {
        let all: Vec<String> = p.filters.iter().map(|(n, f)| format!("{n}|{f}")).collect();
        c.arg("--filter").arg(all.join("|"));
    }
    let out = c.stdin(Stdio::null()).output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    Ok(lines.map(PathBuf::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lists_go_through_a_file() {
        let paths: Vec<PathBuf> = (0..2000)
            .map(|i| PathBuf::from(format!(r"C:\a folder\file number {i}.txt")))
            .collect();
        let mut c = Command::new("x");
        add_paths(&mut c, &paths).unwrap();
        let args: Vec<String> = c
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args.len(), 1);
        assert_eq!(paths_of(&args), paths);
        assert!(!Path::new(&args[0][1..]).exists());
        let mut c = Command::new("x");
        add_paths(&mut c, &paths[..2]).unwrap();
        assert_eq!(c.get_args().count(), 2);
    }
}
