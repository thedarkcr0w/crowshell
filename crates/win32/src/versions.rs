//! Programs whose folder is named after their version, so that an update moves them: what they
//! are, whatever the version (`Discord\app-1.0.9272\Discord.exe`,
//! `WindowsApps\Spotify_1.2.3.4_x64__id\Spotify.exe`), and where they are now.

use std::path::{Path, PathBuf};

/// The numbers of a folder's name that is one of a version ("app-1.0.9272", "12.5.1"); `None`
/// of any other.
fn version(name: &str) -> Option<Vec<u64>> {
    let digits = match name.get(..4) {
        Some(app) if app.eq_ignore_ascii_case("app-") => &name[4..],
        _ => name,
    };
    let parts: Option<Vec<u64>> = digits.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| p.len() > 1)
}

/// What a program is told by, in any version: its path in lower case, without the version.
/// (Pure; unit tested.)
pub fn key(path: &str) -> String {
    let lower = path.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut in_store = false;
    for (i, part) in lower.split('\\').enumerate() {
        if i > 0 {
            out.push('\\');
        }
        let mut words = part.split('_');
        match (words.next(), words.next_back()) {
            (Some(name), Some(id)) if in_store => {
                out.push_str(name);
                out.push_str("__");
                out.push_str(id);
            }
            _ if version(part).is_some() => out.push('*'),
            _ => out.push_str(part),
        }
        in_store = part == "windowsapps";
    }
    out
}

/// Whether an update may move the program.
fn moves(path: &str) -> bool {
    key(path).contains("\\*\\") || path.to_lowercase().contains("\\windowsapps\\")
}

/// Whether it was moved, or removed. (Asks the disk, of drives here only.)
pub fn is_gone(path: &str) -> bool {
    moves(path)
        && crate::files::is_on_fixed_drive(path)
        && matches!(Path::new(path).try_exists(), Ok(false))
}

/// Where a program that [`is_gone`] is now: beside its old folder, in that of the newest
/// version. Not for Store apps, whose folders nobody may list (`packages::program_now`).
pub fn now(path: &str) -> Option<String> {
    let path = Path::new(path);
    let parts: Vec<_> = path.iter().collect();
    let at = parts
        .iter()
        .rposition(|p| version(&p.to_string_lossy()).is_some())?;
    let dir: PathBuf = parts[..at].iter().collect();
    let rest: PathBuf = parts[at + 1..].iter().collect();
    let there = std::fs::read_dir(&dir).ok()?.flatten().filter_map(|e| {
        let v = version(&e.file_name().to_string_lossy())?;
        let program = e.path().join(&rest);
        program.is_file().then_some((v, program))
    });
    let (_, newest) = there.max_by(|a, b| a.0.cmp(&b.0))?;
    Some(newest.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_the_same_in_any_version() {
        let same = |a: &str, b: &str| assert_eq!(key(a), key(b));
        same(
            r"C:\Users\me\AppData\Local\Discord\app-1.0.9272\Discord.exe",
            r"c:\users\me\appdata\local\discord\app-1.0.10000\discord.exe",
        );
        same(
            r"C:\Program Files\WindowsApps\Claude_18.5.1.0_x64__pzs8\app\claude.exe",
            r"C:\Program Files\WindowsApps\Claude_19.0.0.0_x64__pzs8\app\claude.exe",
        );
        same(r"C:\x\12.5.1\x.exe", r"C:\x\12.6\x.exe");
        let other = |a: &str, b: &str| assert_ne!(key(a), key(b));
        other(
            r"C:\Program Files\WindowsApps\Claude_18.5.1.0_x64__pzs8\a.exe",
            r"C:\Program Files\WindowsApps\Clock_18.5.1.0_x64__pzs8\a.exe",
        );
        other(
            r"C:\Unity\2022.3.1f1\Unity.exe",
            r"C:\Unity\6000.0.1f1\Unity.exe",
        );
        other(r"C:\Python\310\python.exe", r"C:\Python\311\python.exe");
        // Any other program is told by its path.
        assert_eq!(
            key(r"C:\Program Files\App\App.exe"),
            r"c:\program files\app\app.exe"
        );
        assert_eq!(key(""), "");
        assert_eq!(key("x_y_z.exe"), "x_y_z.exe");
        assert!(!is_gone(r"C:\nowhere\app.exe"));
        assert!(is_gone(r"C:\nowhere\app-1.2.3\app.exe"));
    }

    #[test]
    fn the_newest_version_is_found() {
        let dir = std::env::temp_dir().join(format!("crowshell-versions-{}", std::process::id()));
        for v in ["app-1.0.9", "app-1.0.10", "app-1.0.11"] {
            std::fs::create_dir_all(dir.join(v).join("bin")).unwrap();
        }
        for v in ["app-1.0.9", "app-1.0.10"] {
            std::fs::write(dir.join(v).join(r"bin\App.exe"), b"").unwrap();
        }
        let old = dir.join(r"app-1.0.8\bin\App.exe");
        let found = now(&old.to_string_lossy());
        let want = dir.join(r"app-1.0.10\bin\App.exe");
        assert_eq!(found.as_deref(), want.to_str());
        assert_eq!(
            now(&dir.join(r"app-1.0.8\bin\Other.exe").to_string_lossy()),
            None
        );
        assert_eq!(now(r"C:\nowhere\app-1.2\a.exe"), None);
        assert_eq!(now(r"C:\nowhere\a.exe"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
