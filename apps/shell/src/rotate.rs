//! The wallpaper changing by itself: the next picture of the user's folders
//! (`wallpaper.*` settings), or of Windows' own wallpapers when there are none.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::PathBuf;
use std::sync::Mutex;

use crow_config::Settings;
use crow_win32::{personalize, wallpaper};

/// The picture shown last.
static LAST: Mutex<Option<String>> = Mutex::new(None);

/// Keeps it, and by its own time when that was: a picture a day is one a day though the PC is
/// off at night.
fn file() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join("wallpaper-last"))
}

/// How many milliseconds it is until the next change, with `every` seconds between two.
pub fn wait(every: u32) -> u32 {
    let gone = || file()?.metadata().ok()?.modified().ok()?.elapsed().ok();
    left(every, gone().map_or(0, |d| d.as_secs())).saturating_mul(1000)
}

/// The seconds left of `every` (pure; unit tested).
fn left(every: u32, gone: u64) -> u32 {
    // Not in the middle of signing in.
    const SOON: u32 = 30;
    let left = u64::from(every).saturating_sub(gone) as u32;
    left.max(SOON.min(every))
}

/// Any number, different each time.
fn chance() -> usize {
    RandomState::new().build_hasher().finish() as usize
}

/// Which picture comes after `last` (pure; unit tested).
fn next<'a>(all: &'a [String], last: Option<&str>, shuffle: Option<usize>) -> Option<&'a String> {
    let at = last.and_then(|l| all.iter().position(|p| p.eq_ignore_ascii_case(l)));
    match (shuffle, at) {
        (_, None) if shuffle.is_none() => all.first(),
        (Some(n), None) => all.get(n.checked_rem(all.len())?),
        // Any but the one that is there.
        (Some(n), Some(i)) if all.len() > 1 => all.get((i + 1 + n % (all.len() - 1)) % all.len()),
        (_, Some(i)) => all.get((i + 1) % all.len()),
        (None, None) => all.first(),
    }
}

/// Shows the next picture, on a thread of its own (folders may be slow to read).
pub fn step(s: &Settings) {
    let (folders, shuffle) = (s.wallpaper_folders.clone(), s.wallpaper_shuffle);
    let spawned = std::thread::Builder::new()
        .name("wallpaper".into())
        .spawn(move || {
            let _com = crow_win32::com::init_sta();
            let all = if folders.is_empty() {
                personalize::wallpaper_choices(None, 200)
            } else {
                personalize::pictures(&folders, 5000)
            };
            let Ok(mut last) = LAST.lock() else { return };
            if last.is_none() {
                let kept = file().and_then(|f| std::fs::read_to_string(f).ok());
                *last = kept.map(|t| t.trim().to_string());
            }
            let Some(p) = next(&all, last.as_deref(), shuffle.then(chance)) else {
                return;
            };
            match wallpaper::set_all(p) {
                Ok(()) => {
                    *last = Some(p.clone());
                    if let Some(f) = file() {
                        let _ = crow_win32::saving::whole_with(&f, p.as_bytes());
                    }
                }
                Err(e) => eprintln!("wallpaper {p}: {e}"),
            }
        });
    if let Err(e) = spawned {
        eprintln!("wallpaper not changed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_a_day_is_one_a_day() {
        const DAY: u32 = 24 * 60 * 60;
        assert_eq!(left(DAY, 0), DAY);
        assert_eq!(left(DAY, 10 * 3600), DAY - 10 * 3600);
        // It was due while the PC was off.
        assert_eq!(left(DAY, 2 * u64::from(DAY)), 30);
        assert_eq!((left(600, u64::MAX), left(3, 100)), (30, 3));
    }

    #[test]
    fn goes_round_and_never_stays_when_shuffled() {
        let all: Vec<String> = ["a", "b", "c"].map(String::from).into();
        let n = |last, r| next(&all, last, r).map(String::as_str);
        assert_eq!(n(None, None), Some("a"));
        assert_eq!(n(Some("A"), None), Some("b"));
        assert_eq!(n(Some("c"), None), Some("a"));
        assert_eq!(n(Some("gone"), None), Some("a"));
        assert!((0..9).all(|r| n(Some("b"), Some(r)) != Some("b")));
        assert_eq!(n(None, Some(5)), Some("c"));
        assert_eq!(
            next(&all[..1], Some("a"), Some(7)).map(String::as_str),
            Some("a")
        );
        assert_eq!(next(&[], None, Some(3)), None);
    }
}
