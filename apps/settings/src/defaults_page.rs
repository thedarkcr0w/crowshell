//! Settings > Default apps: which app opens web links, mail, PDFs, pictures, video, music,
//! text and archives.
//!
//! Windows lets only its own window change its defaults, and that needs Explorer. So what is
//! chosen here is for what CrowShell opens (Files, the desktop, the launcher), and Windows'
//! own default, which other programs go by, is shown beside it. Any other kind of file is
//! found by its ending; and folders that other programs open can open in Files
//! (`crow_win32::folderverb`), console programs in Terminal (`crow_win32::handoff`).

use crow_win32::handlers::{self, Handler};
use crow_win32::{Win, defaults, files, folderverb};

use crate::page::{Form, Group, Note, Row, Source, Typed, Worker, button};
use crate::terminal_page::Consoles;

/// (association, what it is, glyph when there is no icon).
const TYPES: [(&str, &str, char); 13] = [
    ("http", "Web links", '\u{E774}'),
    ("mailto", "Mail links", '\u{E715}'),
    (".pdf", "PDF documents", '\u{EA90}'),
    (".jpg", "Photos (JPEG)", '\u{EB9F}'),
    (".png", "Pictures (PNG)", '\u{EB9F}'),
    (".gif", "Moving pictures (GIF)", '\u{EB9F}'),
    (".mp4", "Videos (MP4)", '\u{E714}'),
    (".mkv", "Videos (MKV)", '\u{E714}'),
    (".mp3", "Music (MP3)", '\u{EC4F}'),
    (".flac", "Music (FLAC)", '\u{EC4F}'),
    (".txt", "Text files", '\u{E8A5}'),
    (".zip", "ZIP archives", '\u{E7B8}'),
    (".html", "Web pages (files)", '\u{E774}'),
];

/// Type `t`'s button is `OPEN + t`; program `p` for it is `PICK + 100 * t + p`, and Windows'
/// choice the last of its hundred.
const OPEN: usize = 100;
const PICK: usize = 1000;
const WINDOWS: usize = 99;
const FIND: usize = 1;
const FOLDERS: usize = 2;
const CLEAR: usize = 3;
const CONSOLES: usize = 4;
const TERMINAL: usize = 5;
/// So many are shown of what is found.
const MOST: usize = 12;

struct Kind {
    /// ".jpg", "http".
    assoc: String,
    title: String,
    glyph: char,
    /// `None` until it was read.
    opens: Option<Opens>,
    /// It may be something else by now.
    stale: bool,
}

/// What opens a kind of file. The first time Windows takes half a second to say so for all of
/// [`TYPES`]: read by the worker.
struct Opens {
    /// The one CrowShell uses.
    chosen: Option<Handler>,
    /// Windows' default: its name and program.
    windows: Option<(String, Option<String>)>,
}

pub struct DefaultsPage {
    /// [`TYPES`], and what was found after them.
    kinds: Vec<Kind>,
    find: Form<1>,
    /// Every kind of file, once one is looked for.
    all: Option<Vec<String>>,
    /// Folders other programs open do in Files.
    folders: bool,
    consoles: Consoles,
    /// The type whose programs are listed, and they.
    open: Option<(usize, Vec<Handler>)>,
    reader: Worker<(String, Opens)>,
}

impl DefaultsPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            kinds: Vec::new(),
            find: Form::default(),
            all: None,
            folders: false,
            consoles: Consoles::new(win),
            open: None,
            reader: Worker::new(win),
        };
        p.kinds = TYPES
            .iter()
            .map(|(assoc, title, glyph)| {
                let title = match assoc.starts_with('.') {
                    true => title.to_string(),
                    false => format!("{title} ({assoc})"),
                };
                kind(assoc, title, *glyph)
            })
            .collect();
        p.refresh();
        p
    }

    /// Has what isn't known yet read.
    fn read(&mut self) {
        let stale = self.kinds.iter().filter(|k| k.stale);
        let wanted: Vec<String> = stale.map(|k| k.assoc.clone()).collect();
        if wanted.is_empty() {
            return;
        }
        self.reader.run(move |r| {
            for assoc in wanted {
                let o = opens(&assoc);
                r.send((assoc, o));
            }
        });
    }

    /// Shows the kinds of files whose ending starts with what was typed.
    fn look(&mut self) {
        self.open = None;
        let mut before = self.kinds.split_off(TYPES.len());
        let what = self.find.get(0).trim().trim_start_matches(['*', '.']);
        if what.is_empty() {
            return;
        }
        let what = format!(".{}", what.to_lowercase());
        let all = self.all.get_or_insert_with(handlers::known);
        let new: Vec<Kind> = all
            .iter()
            .filter(|k| k.starts_with(&what))
            .take(MOST)
            .map(|k| {
                if let Some(i) = before.iter().position(|b| b.assoc == *k) {
                    return before.swap_remove(i);
                }
                let title = files::type_name(k, false).unwrap_or_else(|| "Files".into());
                kind(k, format!("{title} ({k})"), '\u{E8A5}')
            })
            .collect();
        self.kinds.extend(new);
        self.read();
    }
}

fn kind(assoc: &str, title: String, glyph: char) -> Kind {
    Kind {
        assoc: assoc.into(),
        title,
        glyph,
        opens: None,
        stale: true,
    }
}

fn opens(assoc: &str) -> Opens {
    let chosen = handlers::chosen(assoc).map(|id| {
        let found = handlers::list(assoc).into_iter().find(|h| h.id == id);
        found.unwrap_or(Handler {
            name: "An app that is gone".into(),
            id,
            app: None,
        })
    });
    Opens {
        chosen,
        windows: defaults::default_app(assoc),
    }
}

impl DefaultsPage {
    /// A kind's row, and its programs when they are shown.
    fn rows(&self, t: usize) -> Vec<Row> {
        let k = &self.kinds[t];
        let o = k.opens.as_ref();
        let chosen = o.and_then(|o| o.chosen.as_ref());
        let default = o.and_then(|o| o.windows.as_ref());
        let windows = match o {
            Some(_) => default.map_or("No app", |w| &w.0),
            None => "\u{2026}",
        };
        let sub = match chosen {
            Some(h) if h.name != windows => {
                format!("{} \u{B7} other programs use {windows}", h.name)
            }
            _ => windows.to_string(),
        };
        let icon = match chosen {
            Some(h) => (h.program().is_some() || h.app.is_some()).then(|| h.icon_path()),
            None => default.and_then(|w| w.1.clone()),
        };
        let open = self.open.as_ref().filter(|o| o.0 == t);
        let label = if open.is_some() { "Close" } else { "Change" };
        let mut rows = vec![
            Row::new(k.glyph, &k.title, sub)
                .icon(icon)
                .with(vec![button(label, OPEN + t)]),
        ];
        let Some((_, programs)) = open else {
            return rows;
        };
        let id = chosen.map(|h| h.id.as_str());
        let first = PICK + 100 * t;
        for (p, h) in programs.iter().enumerate().take(WINDOWS) {
            rows.push(Row::pick(&h.name, id == Some(h.id.as_str()), first + p));
        }
        let text = format!("As Windows does ({windows})");
        rows.push(Row::pick(text, id.is_none(), first + WINDOWS));
        rows
    }
}

impl Source for DefaultsPage {
    fn woke(&mut self) -> Note {
        for (assoc, o) in self.reader.take() {
            // What was chosen meanwhile is newer.
            let wanted = |k: &&mut Kind| k.assoc == assoc && k.stale;
            if let Some(k) = self.kinds.iter_mut().find(wanted) {
                (k.opens, k.stale) = (Some(o), false);
            }
        }
        self.read(); // what was looked for meanwhile
        self.consoles.woke()
    }

    fn busy(&self) -> bool {
        self.consoles.busy()
    }

    fn refresh(&mut self) {
        self.folders = folderverb::is_on();
        self.consoles.refresh();
        for k in &mut self.kinds {
            k.stale = true;
        }
        self.read();
        let open = self.open.take();
        self.look();
        self.open = open.filter(|o| o.0 < self.kinds.len());
    }

    fn groups(&mut self) -> Vec<Group> {
        let rows = (0..TYPES.len()).flat_map(|t| self.rows(t)).collect();
        let about = "What Files, the desktop and the launcher open things with. Other programs \
                     go by Windows' own defaults, which only Windows can change, in a window \
                     that needs Explorer.";
        let mut find = Row::new(
            '\u{E721}',
            "Find a kind of file",
            "By its ending, like \"svg\" or \"psd\"",
        )
        .field(self.find.field(0, "Its ending", FIND, 180.0));
        let typed = self.find.get(0).trim();
        if !typed.is_empty() {
            find = find.with(vec![button("Clear", CLEAR)]);
        }
        let mut others = vec![find];
        others.extend((TYPES.len()..self.kinds.len()).flat_map(|t| self.rows(t)));
        if !typed.is_empty() && self.kinds.len() == TYPES.len() {
            others.push(Row::new('\u{E8A5}', "Nothing ends like that here", ""));
        }
        let folders = Row::new(
            '\u{E8B7}',
            "Open folders from other programs in Files",
            "\"Show in folder\" in a browser, for example. Turning it off puts back what was there.",
        )
        .detail("In Explorer too, when it runs. A program that asks for Explorer by its name still starts it")
        .switched(self.folders, FOLDERS);
        vec![
            Group::new("", rows).about(about),
            Group::new("Other kinds of files", others),
            Group::new("Folders", vec![folders]),
            Group::new(
                "Console programs",
                vec![
                    self.consoles.row(CONSOLES),
                    Row::new(
                        '\u{E756}',
                        "Terminal",
                        "How it looks, what runs in it, and where console programs open",
                    )
                    .with(vec![button("Terminal's settings", TERMINAL)]),
                ],
            ),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        self.find.focus = (id == FIND).then_some(0);
        match id {
            FIND => return None,
            CLEAR => {
                self.find.clear();
                self.look();
                return None;
            }
            CONSOLES => return self.consoles.switch(),
            TERMINAL => {
                crate::go(win, crate::SEC_TERMINAL);
                return None;
            }
            FOLDERS => {
                let r = match self.folders {
                    true => folderverb::turn_off(),
                    false => folderverb::turn_on(),
                };
                self.folders = folderverb::is_on();
                return r
                    .err()
                    .map(|e| (format!("Not changed: {}", e.message()), true));
            }
            _ => {}
        }
        if id < PICK {
            let t = id.checked_sub(OPEN)?;
            let assoc = &self.kinds.get(t)?.assoc;
            self.open = match &self.open {
                Some((o, _)) if *o == t => None,
                _ => Some((t, handlers::list(assoc))),
            };
            return None;
        }
        let (t, p) = ((id - PICK) / 100, (id - PICK) % 100);
        let k = self.kinds.get_mut(t)?;
        let (_, programs) = self.open.take()?;
        let id = programs.get(p).map(|h| h.id.as_str());
        let r = handlers::choose(&k.assoc, id.filter(|_| p != WINDOWS));
        (k.opens, k.stale) = (Some(opens(&k.assoc)), false);
        r.err().map(|e| (format!("Not changed: {e}"), true))
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.find.typed(c) {
            Typed::Nothing => None,
            _ => {
                self.look();
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.find.pasted(text);
        self.look();
    }
}
