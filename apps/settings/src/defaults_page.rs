//! Settings > Default apps: which app opens web links, mail, PDFs, pictures, video, music,
//! text and archives.
//!
//! Windows lets only its own window change its defaults, and that needs Explorer. So what is
//! chosen here is for what CrowShell opens (Files, the desktop, the launcher), and Windows'
//! own default, which other programs go by, is shown beside it.

use crow_win32::Win;
use crow_win32::defaults;
use crow_win32::handlers::{self, Handler};

use crate::page::{Group, Note, Row, Source, button};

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

struct Kind {
    /// The one CrowShell uses.
    chosen: Option<Handler>,
    /// Windows' default: its name and program.
    windows: Option<(String, Option<String>)>,
}

pub struct DefaultsPage {
    kinds: Vec<Kind>,
    /// The type whose programs are listed, and they.
    open: Option<(usize, Vec<Handler>)>,
}

impl DefaultsPage {
    pub fn new() -> Self {
        let mut p = Self {
            kinds: Vec::new(),
            open: None,
        };
        p.refresh();
        p
    }
}

impl Source for DefaultsPage {
    fn refresh(&mut self) {
        let kind = |assoc: &str| {
            let chosen = handlers::chosen(assoc).map(|id| {
                let found = handlers::list(assoc).into_iter().find(|h| h.id == id);
                found.unwrap_or(Handler {
                    name: "An app that is gone".into(),
                    id,
                })
            });
            Kind {
                chosen,
                windows: defaults::default_app(assoc),
            }
        };
        self.kinds = TYPES.iter().map(|t| kind(t.0)).collect();
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut rows = Vec::new();
        for (t, ((assoc, title, glyph), k)) in TYPES.into_iter().zip(&self.kinds).enumerate() {
            let windows = k.windows.as_ref().map_or("No app", |w| &w.0);
            let sub = match &k.chosen {
                Some(h) if h.name != windows => {
                    format!("{} \u{B7} other programs use {windows}", h.name)
                }
                _ => windows.to_string(),
            };
            let icon = match &k.chosen {
                Some(h) => h.program().map(String::from),
                None => k.windows.as_ref().and_then(|w| w.1.clone()),
            };
            let open = self.open.as_ref().filter(|o| o.0 == t);
            let label = if open.is_some() { "Close" } else { "Change" };
            let title = match assoc.starts_with('.') {
                true => title.to_string(),
                false => format!("{title} ({assoc})"),
            };
            rows.push(
                Row::new(glyph, title, sub)
                    .icon(icon)
                    .with(vec![button(label, OPEN + t)]),
            );
            let Some((_, programs)) = open else { continue };
            let id = k.chosen.as_ref().map(|h| h.id.as_str());
            rows.extend(
                programs.iter().enumerate().map(|(p, h)| {
                    Row::pick(&h.name, id == Some(h.id.as_str()), PICK + 100 * t + p)
                }),
            );
            let text = format!("As Windows does ({windows})");
            rows.push(Row::pick(text, id.is_none(), PICK + 100 * t + WINDOWS));
        }
        let about = "What Files, the desktop and the launcher open things with. Other programs \
                     go by Windows' own defaults, which only Windows can change, in a window \
                     that needs Explorer.";
        vec![Group::new("", rows).about(about)]
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        if id < PICK {
            let t = id.checked_sub(OPEN)?;
            let assoc = TYPES.get(t)?.0;
            self.open = match &self.open {
                Some((o, _)) if *o == t => None,
                _ => Some((t, handlers::list(assoc))),
            };
            return None;
        }
        let (t, p) = ((id - PICK) / 100, (id - PICK) % 100);
        let assoc = TYPES.get(t)?.0;
        let (_, programs) = self.open.take()?;
        let id = programs.get(p).map(|h| h.id.as_str());
        let r = handlers::choose(assoc, id.filter(|_| p != WINDOWS));
        self.refresh();
        r.err().map(|e| (format!("Not changed: {e}"), true))
    }
}
