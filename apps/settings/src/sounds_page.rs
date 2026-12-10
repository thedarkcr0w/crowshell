//! Settings > Sounds: the sound of each of Windows' events and the schemes they come in, as
//! Windows XP and 7 had them; with CrowShell's own chimes (`chimes.rs`) and the schemes of
//! Windows 7 that Windows still has files of. And the sounds Explorer used to play, which
//! the dock plays now: signing in and notifications.

use crow_config::Settings;
use crow_win32::Win;
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::soundscheme::{self, Event, Scheme, Sounds};

use crate::chimes;
use crate::page::{
    Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, button, choice, primary,
};

const CHOOSE: usize = 1;
const NAME_IT: usize = 2;
const SAVE: usize = 3;
const NOT: usize = 4;
const DELETE: usize = 5;
const NAME: usize = 6;
const SIGN_IN: usize = 7;
const NOTIFY: usize = 8;
const HEAR_SIGN_IN: usize = 9;
const HEAR_NOTE: usize = 10;
/// Line `i` of the open list of schemes is `SCHEME + i`.
const SCHEME: usize = 100;
/// Event `i`'s buttons: `EVENT + 10 * i` plus one of these.
const EVENT: usize = 1000;
const PLAY: usize = 0;
const BROWSE: usize = 1;
const SILENT: usize = 2;

/// Something to choose in the list of schemes.
enum Offer {
    /// One the registry has.
    Known(Scheme),
    /// One of CrowShell's, made when it is chosen.
    Ours(&'static str),
    /// One of Windows 7's.
    Seven(String, Sounds),
}

impl Offer {
    fn name(&self) -> String {
        match self {
            Offer::Known(s) => s.name.clone(),
            Offer::Ours(n) => format!("CrowShell {n}"),
            Offer::Seven(n, _) => n.clone(),
        }
    }
}

enum Found {
    /// A file for an event (app, event).
    File(String, String, String),
    Done(Note),
}

pub struct SoundsPage {
    events: Vec<Event>,
    schemes: Vec<Scheme>,
    current: String,
    changed: bool,
    offers: Option<Vec<Offer>>,
    name: Option<Form<1>>,
    armed: Armed,
    worker: Worker<Found>,
}

/// "Windows Ding" of "C:\Windows\Media\Windows Ding.wav".
fn stem(file: &str) -> String {
    let p = std::path::Path::new(file);
    let name = p.file_stem().unwrap_or_default().to_string_lossy();
    match p.is_file() {
        true => name.into_owned(),
        false => format!("{name} (not there)"),
    }
}

fn failed(what: &str, e: impl std::fmt::Display) -> Note {
    Some((format!("{what}: {e}"), true))
}

/// Makes a scheme and uses it.
fn install(name: &str, sounds: &Sounds) -> Note {
    let store = soundscheme::user();
    match store.install(name, sounds).and_then(|id| store.choose(&id)) {
        Ok(()) => Some((format!("Sounds: {name}"), false)),
        Err(e) => failed("Can't use it", e.message()),
    }
}

impl SoundsPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            events: Vec::new(),
            schemes: Vec::new(),
            current: String::new(),
            changed: false,
            offers: None,
            name: None,
            armed: Armed::default(),
            worker: Worker::new(win),
        };
        p.refresh();
        p
    }

    fn offers(&self) -> Vec<Offer> {
        let known = |name: &str| self.schemes.iter().any(|s| s.name == name);
        let ours = chimes::FAMILIES.iter().map(|f| Offer::Ours(f.0));
        let seven = soundscheme::forgotten().into_iter();
        let mut out: Vec<Offer> = self.schemes.iter().cloned().map(Offer::Known).collect();
        out.extend(ours.filter(|o| !known(&o.name())));
        out.extend(
            seven
                .map(|(n, s)| Offer::Seven(n, s))
                .filter(|o| !known(&o.name())),
        );
        out
    }

    fn scheme_rows(&self) -> Vec<Row> {
        let now = self.schemes.iter().find(|s| s.id == self.current);
        let name = now.map_or("Your own sounds", |s| &s.name);
        let sub = match self.changed {
            true => "With sounds changed since",
            false => "The sounds programs and Windows make",
        };
        let mut buttons = vec![choice("Choose\u{2026}", self.offers.is_some(), CHOOSE)];
        buttons.push(choice("Save as\u{2026}", self.name.is_some(), NAME_IT));
        if now.is_some_and(|s| s.own) {
            buttons.push(self.armed.button("Delete", DELETE));
        }
        let mut rows = vec![Row::new('\u{E767}', name, sub).with(buttons)];
        if let Some(f) = &self.name {
            let row = Row::new('\u{E74E}', "Save these sounds as a scheme", "");
            let field = f.field(0, "Name", NAME, 220.0);
            let buttons = vec![primary("Save", SAVE), button("Cancel", NOT)];
            rows.push(row.field(field).with(buttons));
        }
        for (i, o) in self.offers.iter().flatten().enumerate() {
            let on = matches!(o, Offer::Known(s) if s.id == self.current);
            rows.push(Row::pick(o.name(), on, SCHEME + i));
        }
        rows
    }

    fn event_row(&self, i: usize) -> Row {
        let e = &self.events[i];
        let id = EVENT + 10 * i;
        let (glyph, sub) = match &e.sound {
            Some(f) => ('\u{E767}', stem(f)),
            None => ('\u{E74F}', "No sound".into()),
        };
        let mut buttons = Vec::new();
        if e.sound.is_some() {
            buttons.push(button("Play", id + PLAY));
        }
        buttons.push(button("Browse\u{2026}", id + BROWSE));
        if e.sound.is_some() {
            buttons.push(button("None", id + SILENT));
        }
        Row::new(glyph, &e.name, sub).with(buttons)
    }

    fn pick_for(&mut self, i: usize) {
        let e = &self.events[i];
        let (app, id) = (e.app.clone(), e.id.clone());
        let begin = e.sound.clone();
        let start = begin
            .filter(|f| std::path::Path::new(f).is_file())
            .unwrap_or_else(soundscheme::media);
        let picker = Picker {
            what: Pick::File,
            title: format!("Sound for \u{201C}{}\u{201D}", e.name),
            start: Some(start.into()),
            filters: vec![("Sounds".into(), "*.wav".into())],
            ..Default::default()
        };
        self.worker.then(move |r| match filesapp::pick(&picker) {
            Ok(chosen) => {
                if let Some(f) = chosen.first() {
                    r.send(Found::File(app, id, f.to_string_lossy().into_owned()));
                }
            }
            Err(e) => r.send(Found::Done(failed("Can't choose a file", e))),
        });
    }

    fn set(&mut self, app: &str, id: &str, sound: Option<&str>) -> Note {
        let r = soundscheme::user().set(app, id, sound);
        self.refresh();
        r.err().and_then(|e| failed("Can't change it", e.message()))
    }

    fn choose(&mut self, i: usize) -> Note {
        let offer = self.offers.take()?.into_iter().nth(i)?;
        let name = offer.name();
        match offer {
            Offer::Known(s) => {
                let r = soundscheme::user().choose(&s.id);
                self.refresh();
                r.err().and_then(|e| failed("Can't use it", e.message()))
            }
            Offer::Ours(family) => {
                self.worker.then(move |r| {
                    r.send(Found::Done(match chimes::make(family) {
                        Ok(sounds) => install(&name, &sounds),
                        Err(e) => failed("Can't make the sounds", e),
                    }));
                });
                None
            }
            Offer::Seven(_, sounds) => {
                let note = install(&name, &sounds);
                self.refresh();
                note
            }
        }
    }

    fn save(&mut self) -> Note {
        let name = self.name.as_ref()?.get(0).trim().to_string();
        if name.is_empty() {
            return Some(("It needs a name.".into(), true));
        }
        self.name = None;
        let r = soundscheme::user().save(&name);
        self.refresh();
        match r {
            Ok(_) => Some((format!("Saved as \u{201C}{name}\u{201D}"), false)),
            Err(e) => failed("Can't save it", e.message()),
        }
    }

    fn change(f: impl FnOnce(&mut Settings)) -> Note {
        let mut s = Settings::load();
        f(&mut s);
        let r = s.save();
        crate::tell_dock();
        r.err().and_then(|e| failed("Can't save it", e))
    }
}

impl Source for SoundsPage {
    fn refresh(&mut self) {
        let store = soundscheme::user();
        self.events = store.events();
        self.schemes = store.schemes();
        self.current = store.current();
        self.changed = store.changed();
    }

    fn woke(&mut self) -> Note {
        let mut note = None;
        for f in self.worker.take() {
            match f {
                Found::File(app, id, file) => note = self.set(&app, &id, Some(&file)).or(note),
                Found::Done(n) => {
                    self.refresh();
                    note = n.or(note);
                }
            }
        }
        note
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        let s = Settings::load();
        let mut out = vec![Group::new("Sound scheme", self.scheme_rows())];
        let own = [
            (
                '\u{E77B}',
                "When I sign in",
                "Once the dock is there, as Windows XP and 7 did",
                s.sound_sign_in,
                SIGN_IN,
                HEAR_SIGN_IN,
            ),
            (
                '\u{EA8F}',
                "Notifications",
                "With each banner, unless \u{201C}Do not disturb\u{201D} is on",
                s.sound_notify,
                NOTIFY,
                HEAR_NOTE,
            ),
        ];
        let rows = own.map(|(glyph, title, sub, on, id, hear)| {
            Row::new(glyph, title, sub)
                .with(vec![button("Play", hear)])
                .switched(on, id)
        });
        out.push(Group::new("Played by CrowShell", rows.into()));

        let mut app = None;
        for (i, e) in self.events.iter().enumerate() {
            if app != Some(&e.app) {
                app = Some(&e.app);
                out.push(Group::new(&e.app_name, Vec::new()));
            }
            let row = self.event_row(i);
            if let Some(g) = out.last_mut() {
                g.rows.push(row);
            }
        }
        if self.events.is_empty() {
            let none = Row::new('\u{E7BA}', "Windows has no list of sounds", "");
            out.push(Group::new("Windows", vec![none.tone(Tone::Warning)]));
        }
        out
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            CHOOSE => {
                self.offers = match self.offers {
                    Some(_) => None,
                    None => Some(self.offers()),
                };
                None
            }
            NAME_IT => {
                self.name = match self.name.take() {
                    Some(_) => None,
                    None => Some(Form {
                        focus: Some(0),
                        ..Default::default()
                    }),
                };
                None
            }
            SAVE => self.save(),
            NOT => {
                self.name = None;
                None
            }
            NAME => {
                if let Some(f) = &mut self.name {
                    f.focus = Some(0);
                }
                None
            }
            DELETE => {
                if !self.armed.click(id, win) {
                    return None;
                }
                let r = soundscheme::user().delete(&self.current);
                self.refresh();
                r.err().and_then(|e| failed("Can't delete it", e.message()))
            }
            SIGN_IN => Self::change(|s| s.sound_sign_in = !s.sound_sign_in),
            NOTIFY => Self::change(|s| s.sound_notify = !s.sound_notify),
            HEAR_SIGN_IN => Self::hear(soundscheme::SIGN_IN),
            HEAR_NOTE => Self::hear(soundscheme::NOTIFICATION),
            id if id >= EVENT => {
                let (i, what) = ((id - EVENT) / 10, (id - EVENT) % 10);
                let e = self.events.get(i)?.clone();
                match what {
                    PLAY => {
                        let f = e.sound?;
                        let ok = soundscheme::play(&f);
                        (!ok).then(|| (format!("Can't play {f}"), true))
                    }
                    BROWSE => {
                        self.pick_for(i);
                        None
                    }
                    SILENT => self.set(&e.app, &e.id, None),
                    _ => None,
                }
            }
            id if id >= SCHEME => self.choose(id - SCHEME),
            _ => None,
        }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.name.as_mut()?.typed(c) {
            Typed::Done => Some(self.save()),
            Typed::Left => {
                self.name = None;
                Some(None)
            }
            _ => Some(None),
        }
    }

    fn pasted(&mut self, text: &str) {
        if let Some(f) = &mut self.name {
            f.pasted(text);
        }
    }
}

impl SoundsPage {
    fn hear(event: &str) -> Note {
        let ok = soundscheme::play_event(event);
        (!ok).then(|| ("It has no sound: choose one below.".into(), true))
    }
}
