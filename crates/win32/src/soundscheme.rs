//! Sounds of events and the schemes they come in, as Windows XP's and 7's "Sounds" page had
//! them: which events there are, the sound of each, schemes to choose, save and delete, and
//! playing a sound. All of it is the user's own: `HKCU\AppEvents`.
//!
//! - `EventLabels\<event>`: what an event is called (`DispFileName`: in the user's language).
//!   `ExcludeFromCPL` keeps it out of Windows' own page.
//! - `Schemes\Apps\<app>\<event>\<scheme>`: the sound of an event in a scheme, its default
//!   value; `.Current` is what is played. `.Default` is Windows' own app and Windows' scheme.
//! - `Schemes\Names\<scheme>`: what a scheme is called; the default value of `Schemes` is the
//!   one chosen.
//!
//! - <https://learn.microsoft.com/en-us/archive/msdn-magazine/2006/may/c-at-work-web-version-checking-adding-sound-to-an-app>
//! - <https://learn.microsoft.com/en-us/windows/win32/intl/using-registry-string-redirection>
//! - <https://learn.microsoft.com/en-us/previous-versions/dd743680(v=vs.85)>

use windows::Win32::Media::Audio::{
    PlaySoundW, SND_ASYNC, SND_FILENAME, SND_FLAGS, SND_NODEFAULT, SND_SYSTEM,
};
use windows::core::PCWSTR;

use crate::registry::{self, Key, Kind, Root, Value};

/// The scheme Windows comes with, and the one without sounds.
pub const DEFAULT: &str = ".Default";
pub const NONE: &str = ".None";
/// What schemes CrowShell made are called in the registry.
const OURS: &str = "CrowShell.";
const CURRENT: &str = ".Current";

/// Events CrowShell plays itself, because Explorer, which did, is not there: signing in, and
/// a notification.
pub const SIGN_IN: &str = "WindowsLogon";
pub const NOTIFICATION: &str = "Notification.Default";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The program it belongs to, and the event, as the registry calls them.
    pub app: String,
    pub id: String,
    pub app_name: String,
    pub name: String,
    /// The file that is played; none.
    pub sound: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scheme {
    pub id: String,
    pub name: String,
    /// Not Windows' own: it may be deleted.
    pub own: bool,
}

/// Sounds for events, by the event's id: what a scheme is made of.
pub type Sounds = Vec<(String, String)>;

/// Where the sounds are kept.
#[derive(Clone, Debug)]
pub struct Store(Key);

/// The user's.
pub fn user() -> Store {
    Store(Key::new(Root::CurrentUser, "AppEvents"))
}

/// Makes a key with everything above it.
pub(crate) fn ensure(key: &Key) -> crate::Result<()> {
    if registry::values(key).is_ok() {
        return Ok(());
    }
    if let Some(up) = key.parent() {
        ensure(&up)?;
    }
    registry::create_key(key)
}

fn text(key: &Key, name: &str) -> Option<String> {
    let v = registry::value(key, name).ok()??;
    Some(v.text()).filter(|t| !t.is_empty())
}

pub(crate) fn put(key: &Key, name: &str, t: &str) -> crate::Result<()> {
    ensure(key)?;
    let kind = if t.contains('%') {
        Kind::Expand
    } else {
        Kind::Text
    };
    // Text is always read; the error is for numbers.
    let Ok(v) = Value::parse(name, kind, t) else {
        return Ok(());
    };
    registry::set(key, &v)
}

/// The file an entry of the registry names: variables filled in, and Windows' Media folder
/// when no folder is said.
fn file(entry: &str) -> String {
    let f = crate::startup::expand_env(entry.trim());
    if f.contains(['\\', '/']) {
        f
    } else {
        format!(r"{}\{f}", media())
    }
}

/// Windows' folder of sounds.
pub fn media() -> String {
    crate::startup::expand_env(r"%SystemRoot%\Media")
}

impl Store {
    fn apps(&self) -> Key {
        self.0.child(r"Schemes\Apps")
    }

    fn names(&self) -> Key {
        self.0.child(r"Schemes\Names")
    }

    fn sound(&self, app: &str, event: &str, scheme: &str) -> Option<String> {
        let k = self.apps().child(app).child(event).child(scheme);
        text(&k, "").map(|t| file(&t))
    }

    /// What an app or event is called.
    fn label(&self, key: &Key) -> Option<String> {
        text(key, "DispFileName")
            .and_then(|n| crate::personalize::resolve_name(&n))
            .or_else(|| text(key, ""))
    }

    /// App and event of all there are.
    fn every(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for app in registry::keys(&self.apps()).unwrap_or_default() {
            let events = registry::keys(&self.apps().child(&app.name)).unwrap_or_default();
            out.extend(events.into_iter().map(|e| (app.name.clone(), e.name)));
        }
        out
    }

    /// The events that can be given a sound, Windows' own first. The ones Windows' own page
    /// leaves out are left out, but for signing in.
    pub fn events(&self) -> Vec<Event> {
        let mut out = Vec::new();
        for (app, id) in self.every() {
            let l = self.0.child("EventLabels").child(&id);
            let hidden = registry::value(&l, "ExcludeFromCPL")
                .ok()
                .flatten()
                .and_then(|v| v.number())
                .is_some_and(|n| n != 0);
            if hidden && id != SIGN_IN {
                continue;
            }
            let Some(name) = self.label(&l) else {
                continue; // of a program that is gone
            };
            let app_name = self.label(&self.apps().child(&app));
            out.push(Event {
                sound: self.sound(&app, &id, CURRENT),
                app_name: app_name.unwrap_or_else(|| app.clone()),
                app,
                id,
                name,
            });
        }
        out.sort_by_cached_key(|e| {
            let first = (e.app != DEFAULT, e.app_name.to_lowercase());
            (first, e.name.to_lowercase())
        });
        out
    }

    pub fn schemes(&self) -> Vec<Scheme> {
        let mut out: Vec<Scheme> = registry::keys(&self.names())
            .unwrap_or_default()
            .into_iter()
            .map(|c| {
                let name = text(&self.names().child(&c.name), "")
                    .and_then(|n| crate::personalize::resolve_name(&n));
                Scheme {
                    name: name.unwrap_or_else(|| c.name.clone()),
                    own: c.name != DEFAULT && c.name != NONE,
                    id: c.name,
                }
            })
            .collect();
        out.sort_by_cached_key(|s| (s.own, s.id != DEFAULT, s.name.to_lowercase()));
        out
    }

    /// The scheme chosen last.
    pub fn current(&self) -> String {
        text(&self.0.child("Schemes"), "").unwrap_or_else(|| DEFAULT.into())
    }

    /// Whether sounds were changed since a scheme was chosen.
    pub fn changed(&self) -> bool {
        let scheme = self.current();
        self.every().iter().any(|(app, e)| {
            let (now, then) = (self.sound(app, e, CURRENT), self.sound(app, e, &scheme));
            now.map(|n| n.to_lowercase()) != then.map(|t| t.to_lowercase())
        })
    }

    /// Gives an event a sound, or none.
    pub fn set(&self, app: &str, event: &str, sound: Option<&str>) -> crate::Result<()> {
        let k = self.apps().child(app).child(event).child(CURRENT);
        put(&k, "", sound.unwrap_or_default())
    }

    /// Uses a scheme. Events it says nothing about are silent, as with Windows' own page.
    pub fn choose(&self, scheme: &str) -> crate::Result<()> {
        for (app, e) in self.every() {
            let k = self.apps().child(&app).child(&e);
            let raw = text(&k.child(scheme), "").unwrap_or_default();
            put(&k.child(CURRENT), "", &raw)?;
        }
        put(&self.0.child("Schemes"), "", scheme)
    }

    /// Keeps the sounds of now as a scheme, which is then the one chosen; one of that name
    /// is replaced, but not Windows' own. Returns its id.
    pub fn save(&self, name: &str) -> crate::Result<String> {
        let mut now = Vec::new();
        for (app, e) in self.every() {
            let k = self.apps().child(&app).child(&e);
            let sound = text(&k.child(CURRENT), "").unwrap_or_default();
            now.push((app, e, sound));
        }
        let id = self.write(name, &now)?;
        put(&self.0.child("Schemes"), "", &id)?;
        Ok(id)
    }

    /// Makes a scheme of CrowShell's: Windows' sounds, but for the ones in `sounds`.
    pub fn install(&self, name: &str, sounds: &Sounds) -> crate::Result<String> {
        let mut all = Vec::new();
        for (app, e) in self.every() {
            let k = self.apps().child(&app).child(&e);
            let ours = sounds.iter().find(|(id, _)| *id == e);
            let sound = match ours {
                Some((_, f)) => f.clone(),
                None => text(&k.child(DEFAULT), "").unwrap_or_default(),
            };
            all.push((app, e, sound));
        }
        self.write(name, &all)
    }

    fn write(&self, name: &str, sounds: &[(String, String, String)]) -> crate::Result<String> {
        let known = self.schemes();
        let same = known
            .iter()
            .find(|s| s.own && s.name.to_lowercase() == name.to_lowercase());
        let id = match same {
            Some(s) => s.id.clone(),
            None => {
                // Short and plain, as Windows' own page makes them.
                let plain: String = name.chars().filter(|c| c.is_alphanumeric()).collect();
                let mut ids = (0..).map(|n| format!("{OURS}{plain}{n}"));
                let free = ids.find(|i| known.iter().all(|s| s.id != *i));
                free.unwrap_or_default()
            }
        };
        put(&self.names().child(&id), "", name)?;
        for (app, e, sound) in sounds {
            let k = self.apps().child(app).child(e).child(&id);
            match sound.is_empty() {
                true if registry::values(&k).is_ok() => registry::delete_key(&k)?,
                true => {}
                false => put(&k, "", sound)?,
            }
        }
        Ok(id)
    }

    /// Deletes a scheme that is not Windows' own. The sounds that are played stay.
    pub fn delete(&self, scheme: &str) -> crate::Result<()> {
        if scheme.is_empty() || [DEFAULT, NONE, CURRENT].contains(&scheme) {
            return Ok(());
        }
        for (app, e) in self.every() {
            let k = self.apps().child(&app).child(&e).child(scheme);
            if registry::values(&k).is_ok() {
                registry::delete_key(&k)?;
            }
        }
        registry::delete_key(&self.names().child(scheme))?;
        if self.current() == scheme {
            put(&self.0.child("Schemes"), "", DEFAULT)?;
        }
        Ok(())
    }
}

/// Windows 7's sound schemes, whose files Windows still has (folders in its Media folder) but
/// does not offer: name and sounds. What such a folder has no sound for is Windows' own.
pub fn forgotten() -> Vec<(String, Sounds)> {
    let store = user();
    let mut plain = Vec::new();
    for (app, e) in store.every() {
        let sound = store.sound(&app, &e, DEFAULT);
        let name = sound.and_then(|f| f.rsplit('\\').next().map(str::to_lowercase));
        plain.extend(name.map(|n| (e, n)));
    }
    let dirs = std::fs::read_dir(media()).into_iter().flatten().flatten();
    let mut out = Vec::new();
    for d in dirs.filter(|d| d.path().is_dir()) {
        let sounds: Sounds = plain
            .iter()
            .filter_map(|(e, name)| {
                let f = d.path().join(name);
                f.is_file()
                    .then(|| (e.clone(), f.to_string_lossy().into_owned()))
            })
            .collect();
        if sounds.len() >= 3 {
            out.push((d.file_name().to_string_lossy().into_owned(), sounds));
        }
    }
    out.sort();
    out
}

fn start(file: &str, flags: SND_FLAGS) -> bool {
    let w = crate::wide(file);
    // SAFETY: a NUL-terminated file name, which PlaySoundW has read when it returns.
    unsafe { PlaySoundW(PCWSTR(w.as_ptr()), None, flags) }.as_bool()
}

/// Plays a sound file and returns at once; whether it could. It ends with the process.
pub fn play(file: &str) -> bool {
    start(file, SND_FILENAME | SND_ASYNC | SND_NODEFAULT)
}

/// Plays the sound the user gave an event of Windows' ([`SIGN_IN`], [`NOTIFICATION`]), as
/// one of Windows' sounds in the volume mixer. Returns at once; nothing when it has no sound.
/// For a process that goes on running: the sound ends with it.
pub fn play_event(id: &str) -> bool {
    user()
        .sound(DEFAULT, id, CURRENT)
        .is_some_and(|f| start(&f, SND_FILENAME | SND_ASYNC | SND_NODEFAULT | SND_SYSTEM))
}

/// Stops the sound this process plays.
pub fn stop() {
    // SAFETY: no name: what plays is stopped.
    let _ = unsafe { PlaySoundW(PCWSTR::null(), None, SND_FLAGS(0)) };
}

/// A place in the registry for one test, deleted when it is over.
#[cfg(test)]
pub(crate) struct TestKey(pub Key);

#[cfg(test)]
impl TestKey {
    pub fn new(name: &str) -> Self {
        let base = Key::new(Root::CurrentUser, r"Software\CrowShellTest");
        let k = base.child(&format!("{name}{}", std::process::id()));
        ensure(&k).unwrap();
        Self(k)
    }
}

#[cfg(test)]
impl Drop for TestKey {
    fn drop(&mut self) {
        let _ = registry::delete_key(&self.0);
        // The last one out takes the key all these tests share.
        if let Some(base) = self.0.parent()
            && registry::keys(&base).is_ok_and(|k| k.is_empty())
        {
            let _ = registry::delete_key(&base);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemes_are_chosen_saved_and_deleted() {
        let test = TestKey::new("Sounds");
        let root = test.0.clone();
        let s = Store(root.clone());
        for (e, label, sound) in [("Ding", "A ding", "ding.wav"), ("Exit", "The end", "")] {
            put(&root.child("EventLabels").child(e), "", label).unwrap();
            let k = s.apps().child(DEFAULT).child(e);
            put(&k.child(CURRENT), "", sound).unwrap();
            put(&k.child(DEFAULT), "", sound).unwrap();
        }
        put(&s.apps().child(DEFAULT), "", "Windows").unwrap();
        put(&s.names().child(DEFAULT), "", "Windows Default").unwrap();
        put(&s.names().child(NONE), "", "No Sounds").unwrap();

        let ding = format!(r"{}\ding.wav", media());
        let events = s.events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].name, "A ding");
        assert_eq!(events[0].app_name, "Windows");
        assert_eq!(events[0].sound.as_deref(), Some(ding.as_str()));
        assert_eq!(events[1].sound, None);
        assert_eq!((s.current().as_str(), s.changed()), (DEFAULT, false));

        s.set(DEFAULT, "Exit", Some(r"C:\bye.wav")).unwrap();
        assert!(s.changed());
        let id = s.save("My sounds").unwrap();
        assert_eq!((s.current(), s.changed()), (id.clone(), false));
        assert_eq!(s.save("my SOUNDS").unwrap(), id); // the same one

        s.choose(NONE).unwrap();
        assert!(s.events().iter().all(|e| e.sound.is_none()));
        s.choose(&id).unwrap();
        assert_eq!(s.events()[1].sound.as_deref(), Some(r"C:\bye.wav"));
        assert_eq!(s.events()[0].sound.as_deref(), Some(ding.as_str()));

        let glass = s
            .install("Glass", &vec![("Ding".into(), r"C:\g.wav".into())])
            .unwrap();
        s.choose(&glass).unwrap();
        assert_eq!(s.events()[0].sound.as_deref(), Some(r"C:\g.wav"));
        assert_eq!(s.schemes().len(), 4);
        assert!(s.schemes()[0].id == DEFAULT && !s.schemes()[0].own);

        s.delete(DEFAULT).unwrap(); // Windows' own stays
        s.delete(&glass).unwrap();
        assert_eq!((s.schemes().len(), s.current().as_str()), (3, DEFAULT));
        // What was played goes on.
        assert_eq!(s.events()[0].sound.as_deref(), Some(r"C:\g.wav"));
    }

    #[test]
    fn reads_the_users_sounds() {
        let s = user();
        for e in s.events() {
            assert!(!e.name.is_empty() && !e.name.starts_with('@'), "{e:?}");
        }
        for (name, sounds) in forgotten() {
            assert!(!name.is_empty() && sounds.len() >= 3);
        }
    }
}
