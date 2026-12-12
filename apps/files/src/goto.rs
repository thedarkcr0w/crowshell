//! What is typed into the path bar, as Explorer takes it: folders (from here, too: "..",
//! "sub\folder"), files, "shell:startup", the names of the user's folders, addresses, and
//! programs, which start in the folder that is shown ("cmd").

use std::path::{Component, Path, PathBuf};

use crow_win32::files::{self, Known};
use crow_win32::{installed, shell, startup};

use crate::{RECENT, RECYCLE_BIN, archive, is_virtual, opens_here, pc};

/// Where it leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum To {
    Folder(PathBuf),
    /// A file, or an address.
    Open(String),
    /// A shell, by the name Terminal has for it.
    Terminal(String),
    /// A program and its arguments.
    Run(String, String),
}

/// The user's folders by the names they have in the sidebar.
fn named(name: &str) -> Option<PathBuf> {
    let k = match name.to_lowercase().as_str() {
        "home" | "~" => Known::Profile,
        "desktop" => Known::Desktop,
        "downloads" => Known::Downloads,
        "documents" | "my documents" => Known::Documents,
        "pictures" | "my pictures" => Known::Pictures,
        "music" | "my music" => Known::Music,
        "videos" | "my videos" => Known::Videos,
        "recycle bin" => return Some(RECYCLE_BIN.into()),
        "recent" => return Some(RECENT.into()),
        "this pc" | "computer" | "my computer" => return Some(pc::THIS_PC.into()),
        _ => return None,
    };
    files::known_folder(k).map(PathBuf::from)
}

/// A path without "." and "..". (Pure; unit tested.)
fn plain(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                // Above the top is the top.
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Whether it is an address: "https://...", "mailto:...". A drive's letter is none.
fn is_address(t: &str) -> bool {
    let Some((scheme, _)) = t.split_once(':') else {
        return false;
    };
    scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
}

/// Whether finding out where what was typed leads from `here` means asking a drive that is
/// not the PC's own (a network share, a stick): then it is done on a thread.
pub fn is_far(text: &str, here: &Path) -> bool {
    let line = startup::expand_env(text.trim());
    let t = line.trim_matches('"').trim().replace('/', "\\");
    let p = Path::new(&t);
    if t.is_empty() || is_address(&t) || named(&t).is_some() {
        return false;
    }
    if t.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("shell:")) {
        return false;
    }
    match p.is_absolute() || t.starts_with('\\') {
        true => crate::places::is_far(p),
        // From here, or a program.
        false => !is_virtual(here) && crate::places::is_far(here),
    }
}

/// Where what was typed leads from folder `here`.
pub fn resolve(text: &str, here: &Path) -> Option<To> {
    let line = startup::expand_env(text.trim());
    let t = line.trim_matches('"').trim();
    if t.is_empty() {
        return None;
    }
    let folder = |p: &Path| p.is_dir() || is_virtual(p) || opens_here(p);
    if folder(Path::new(t)) && Path::new(t).is_absolute() || crate::is_recycle_bin(Path::new(t)) {
        return Some(To::Folder(t.into()));
    }
    let place = t.replace('/', "\\");
    if pc::is_server(Path::new(&place)) {
        return Some(To::Folder(place.trim_end_matches('\\').into()));
    }
    if t.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("shell:")) {
        if t.eq_ignore_ascii_case("shell:MyComputerFolder") {
            return Some(To::Folder(pc::THIS_PC.into()));
        }
        return Some(match shell::folder(t).map(PathBuf::from) {
            Some(p) if p.is_dir() => To::Folder(p),
            _ => To::Open(t.into()),
        });
    }
    if is_address(t) {
        return Some(To::Open(t.into()));
    }
    // As written elsewhere: "C:/a/b", "~/a"; and a drive.
    let mut p = t.replace('/', "\\");
    if p.len() == 2 && p.ends_with(':') {
        p.push('\\');
    }
    if let Some(rest) = p.strip_prefix("~\\") {
        p = named("~")?.join(rest).to_string_lossy().into_owned();
    }
    let virt = is_virtual(here) && !archive::inside(here);
    let p = match virt {
        true => PathBuf::from(&p),
        false => here.join(&p),
    };
    if p.is_absolute() {
        let p = plain(&p);
        if folder(&p) {
            return Some(To::Folder(p));
        }
        if p.is_file() {
            return Some(To::Open(p.to_string_lossy().into_owned()));
        }
    }
    if let Some(p) = named(t) {
        return Some(To::Folder(p));
    }
    if t.to_ascii_lowercase().starts_with("www.") {
        return Some(To::Open(format!("https://{t}")));
    }
    // A path that isn't there is no program.
    if t.starts_with('\\') || t.get(1..3) == Some(":\\") {
        return None;
    }
    let (program, args) = installed::split_command(&line);
    let name = program.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    if args.is_empty() && ["cmd", "powershell", "pwsh", "bash", "wsl"].contains(&name) {
        return Some(To::Terminal(name.into()));
    }
    Some(To::Run(windows_own(&program).unwrap_or(program), args))
}

/// Windows' program of a name, by its full path: not one of that name in the folder that is
/// shown.
fn windows_own(name: &str) -> Option<String> {
    if name.contains(['\\', '/', ':']) {
        return None;
    }
    let file = match name.contains('.') {
        true => name.to_string(),
        false => format!("{name}.exe"),
    };
    let p = crow_win32::elevated::system32(&file);
    Path::new(&p).is_file().then_some(p)
}

/// The rest of the folder's name whose beginning was typed: "ndows" for "C:\Wi". Only of
/// folders on a drive: a network may not answer.
pub fn complete(text: &str) -> Option<String> {
    let drive = text.as_bytes();
    if drive.len() < 4 || !drive[0].is_ascii_alphabetic() || drive[1] != b':' {
        return None;
    }
    let at = text.rfind(['\\', '/']).filter(|at| *at >= 2)?;
    let (dir, part) = (&text[..=at], &text[at + 1..]);
    if part.is_empty() || part.trim() != part {
        return None;
    }
    let low = part.to_lowercase();
    let all = std::fs::read_dir(dir).ok()?.flatten();
    let some = all
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.to_lowercase().starts_with(&low));
    let best = some.min_by(|a, b| files::natural(&a.to_lowercase(), &b.to_lowercase()))?;
    let rest: String = best.chars().skip(part.chars().count()).collect();
    Some(rest).filter(|r| !r.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_it_leads() {
        let _com = crow_win32::com::init_sta().unwrap();
        let d = std::env::temp_dir().join(format!("crow-goto-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub one").join("x")).unwrap();
        std::fs::write(d.join("a.txt"), "").unwrap();
        let sub = d.join("sub one");
        let to = |t: &str| resolve(t, &sub);
        let dir = |p: &Path| Some(To::Folder(p.to_path_buf()));
        assert_eq!(to(&format!("\"{}\"", d.display())), dir(&d));
        assert_eq!(to(&d.display().to_string().replace('\\', "/")), dir(&d));
        assert_eq!(to("x"), dir(&sub.join("x")));
        assert_eq!(to(".."), dir(&d));
        assert_eq!(to(r"..\sub one\x\."), dir(&sub.join("x")));
        assert_eq!(
            to(r"..\a.txt"),
            Some(To::Open(d.join("a.txt").display().to_string()))
        );
        assert_eq!(to("C:"), dir(Path::new("C:\\")));
        let profile = files::known_folder(Known::Profile).unwrap();
        assert_eq!(to("%USERPROFILE%"), dir(Path::new(&profile)));
        assert_eq!(to("~"), dir(Path::new(&profile)));
        let start = files::known_folder(Known::Startup).unwrap();
        assert_eq!(to("shell:startup"), dir(Path::new(&start)));
        assert_eq!(to("recycle bin"), dir(Path::new(RECYCLE_BIN)));
        assert_eq!(to("This PC"), dir(Path::new(pc::THIS_PC)));
        assert_eq!(to(r"\\nas\"), dir(Path::new(r"\\nas")));
        assert_eq!(to("//nas"), dir(Path::new(r"\\nas")));
        assert_eq!(to("cmd"), Some(To::Terminal("cmd".into())));
        assert_eq!(
            to("PowerShell.exe"),
            Some(To::Terminal("powershell".into()))
        );
        assert_eq!(to("no-such-program /x y"), {
            Some(To::Run("no-such-program".into(), "/x y".into()))
        });
        // Windows' own, whatever else is in the folder.
        let Some(To::Run(p, args)) = to("cmd /k dir") else {
            panic!("it is a program");
        };
        assert!(p.to_lowercase().ends_with(r"\system32\cmd.exe") && args == "/k dir");
        assert_eq!(to("www.x.org"), Some(To::Open("https://www.x.org".into())));
        assert_eq!(
            to("https://x.org/a b"),
            Some(To::Open("https://x.org/a b".into()))
        );
        assert_eq!(to(r"C:\not there"), None);
        assert_eq!(to("  "), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn names_are_completed() {
        let d = std::env::temp_dir().join(format!("crow-complete-{}", std::process::id()));
        for n in ["Ébène 2", "Ébène 10", "other"] {
            std::fs::create_dir_all(d.join(n)).unwrap();
        }
        std::fs::write(d.join("file"), "").unwrap();
        let end = |t: &str| complete(&format!("{}\\{t}", d.display()));
        assert_eq!(end("éB").as_deref(), Some("ène 2"));
        assert_eq!(end("other"), None);
        assert_eq!(end("f"), None);
        assert_eq!(end(""), None);
        assert_eq!(complete("C"), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
