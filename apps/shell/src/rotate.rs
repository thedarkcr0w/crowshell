//! The wallpaper changing by itself: the next picture of the user's folders
//! (`wallpaper.*` settings), or of Windows' own wallpapers when there are none.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::Mutex;

use crow_config::Settings;
use crow_win32::{personalize, wallpaper};

/// The picture shown last.
static LAST: Mutex<Option<String>> = Mutex::new(None);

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
            let Some(p) = next(&all, last.as_deref(), shuffle.then(chance)) else {
                return;
            };
            match wallpaper::set_all(p) {
                Ok(()) => *last = Some(p.clone()),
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
