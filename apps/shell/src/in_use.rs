//! Which programs hear or see the user just now, as a sign on the dock (`Card::InUse`, off
//! until it is wanted), as Windows 11 has one by its clock. Windows keeps it in the registry
//! (`crow_win32::consent`); a thread waits for it to change there, so nothing is looked at
//! meanwhile. Programs that go around Windows' permissions aren't known.

use std::sync::{Arc, Mutex, PoisonError};

use crow_render::{Canvas, Rect};
use crow_win32::consent::{self, Last};
use crow_win32::signal::{KeyWatch, Signal, wait_any};
use crow_win32::{Win, process};

use crate::dock::{Dock, utf16};
use crate::theme::*;

/// To the dock: others do now.
pub const CHANGED: u32 = crow_win32::msg::WM_APP + 220;

const MICROPHONE: &str = "\u{E720}";
const CAMERA: &str = "\u{E722}";
const SIGN_W: f32 = 22.0;
/// Windows writes several things, one after the other.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

/// The programs that use the microphone, and the camera.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InUse {
    pub microphone: Vec<String>,
    pub camera: Vec<String>,
}

impl InUse {
    fn read() -> Self {
        let of = |id| {
            let apps = consent::read(id).map_or(Vec::new(), |t| t.apps);
            let mut names: Vec<String> = apps
                .into_iter()
                .filter(|a| a.last == Last::Now)
                .map(|a| called(&a.name, a.store))
                .collect();
            names.dedup();
            names
        };
        Self {
            microphone: of("microphone"),
            camera: of("webcam"),
        }
    }

    fn signs(&self) -> impl Iterator<Item = (&'static str, &'static str, &[String])> {
        let all = [
            (MICROPHONE, "microphone", &self.microphone[..]),
            (CAMERA, "camera", &self.camera[..]),
        ];
        all.into_iter().filter(|(_, _, who)| !who.is_empty())
    }

    /// "Discord uses the microphone", a line for each.
    fn says(&self) -> String {
        let line = |(_, what, who): (_, &str, &[String])| match who {
            [one] => format!("{one} uses the {what}"),
            all => format!("{} use the {what}", all.join(", ")),
        };
        self.signs().map(line).collect::<Vec<_>>().join("\n")
    }
}

/// What people call an app that Windows knows by its program's path, or by the name of a
/// Store app's family ("Microsoft.WindowsCamera_8wekyb3d8bbwe").
fn called(name: &str, store: bool) -> String {
    if store {
        let name = name.split('_').next().unwrap_or(name);
        return name.rsplit('.').next().unwrap_or(name).to_string();
    }
    let file = name.rsplit('\\').next().unwrap_or(name);
    process::file_description(name).unwrap_or_else(|| file.trim_end_matches(".exe").to_string())
}

/// Says who does, until it is dropped.
pub struct Watch {
    now: Arc<Mutex<InUse>>,
    end: Arc<Signal>,
}

impl Watch {
    pub fn start(win: Win) -> crow_win32::Result<Self> {
        let now = Arc::<Mutex<InUse>>::default();
        let end = Arc::new(Signal::new()?);
        let (state, over) = (now.clone(), end.clone());
        let watch = move || {
            let keys: Vec<KeyWatch> = ["microphone", "webcam"]
                .iter()
                .filter_map(|id| KeyWatch::deep(&consent::key_of(id)))
                .collect();
            loop {
                let found = InUse::read();
                let mut is = state.lock().unwrap_or_else(PoisonError::into_inner);
                if *is != found {
                    *is = found;
                    win.post(CHANGED, 0, 0);
                }
                drop(is);
                let all: Vec<&Signal> = std::iter::once(&*over)
                    .chain(keys.iter().map(|k| &k.changed))
                    .collect();
                match wait_any(&all, None) {
                    Some(i @ 1..) => {
                        std::thread::sleep(SETTLE);
                        keys[i - 1].arm();
                    }
                    _ => return,
                }
            }
        };
        std::thread::Builder::new()
            .name("in-use".into())
            .spawn(watch)
            .map_err(|_| crow_win32::Error::from_thread())?;
        Ok(Self { now, end })
    }

    pub fn now(&self) -> InUse {
        let now = self.now.lock();
        now.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.end.raise();
    }
}

impl Dock {
    /// The room for the signs.
    pub fn in_use_len(&self, upright: bool) -> f32 {
        match self.more.in_use.signs().count() {
            0 => 0.0,
            n if upright => n as f32 * SIGN_W + 6.0,
            n => n as f32 * SIGN_W + 16.0,
        }
    }

    pub fn draw_in_use(&self, c: &mut Canvas<'_>, r: Rect, upright: bool) {
        for (i, (glyph, ..)) in self.more.in_use.signs().enumerate() {
            let from = i as f32 * SIGN_W;
            let at = match upright {
                true => Rect::new(r.x, r.y + 3.0 + from, r.w, SIGN_W),
                false => Rect::new(r.x + 8.0 + from, r.y, SIGN_W, r.h),
            };
            c.text(&utf16(glyph), &self.styles.glyph, at, AMBER);
        }
    }

    pub fn in_use_tooltip(&self) -> String {
        self.more.in_use.says()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_is_said() {
        let of = |m: &[&str], c: &[&str]| InUse {
            microphone: m.iter().map(|s| s.to_string()).collect(),
            camera: c.iter().map(|s| s.to_string()).collect(),
        };
        assert_eq!(of(&[], &[]).says(), "");
        assert_eq!(of(&["Discord"], &[]).says(), "Discord uses the microphone");
        assert_eq!(
            of(&["Discord", "OBS"], &["OBS"]).says(),
            "Discord, OBS use the microphone\nOBS uses the camera"
        );
    }

    #[test]
    fn apps_are_called_as_people_do() {
        let store = "Microsoft.WindowsCamera_8wekyb3d8bbwe";
        assert_eq!(called(store, true), "WindowsCamera");
        assert_eq!(called(r"C:\nowhere\tool.exe", false), "tool");
    }

    /// Only reads.
    #[test]
    fn it_can_be_asked() {
        InUse::read();
    }
}
