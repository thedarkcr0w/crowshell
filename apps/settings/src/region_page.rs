//! Settings > Language & region: how dates, times and numbers are written, the keyboards, and
//! the language Windows shows itself in.

use crow_win32::keyboards::{self, Keyboard};
use crow_win32::region::{self, Format};
use crow_win32::{Win, clock};

use crate::page::{Armed, Group, Note, Row, Source, TextBox, button, choice};

const ADD: usize = 1;
const REGION: usize = 2;
/// Keyboard `i`: its buttons, or the choice of it.
const DEFAULT: usize = 100;
const REMOVE: usize = 200;
const PICK: usize = 1000;
/// Picture row `r` (of [`PICTURES`]) is `OPEN + r`; its choice `c` is `PICTURE + 100 * r + c`.
const OPEN: usize = 10;
const PICTURE: usize = 5000;
/// Choice `c` of line `l` (of [`CHOICES`]) is `CHOICE + 20 * l + c`.
const CHOICE: usize = 20;

const PICTURES: [(Format, char, &str); 4] = [
    (Format::ShortDate, '\u{E787}', "Short date"),
    (Format::LongDate, '\u{E787}', "Long date"),
    (Format::ShortTime, '\u{E823}', "Short time"),
    (Format::LongTime, '\u{E823}', "Long time"),
];

type Choices = [(&'static str, &'static str)];

const CHOICES: [(Format, char, &str, &Choices); 3] = [
    (
        Format::FirstDay,
        '\u{E8BF}',
        "A week starts on",
        &[("5", "Saturday"), ("6", "Sunday"), ("0", "Monday")],
    ),
    (
        Format::Measure,
        '\u{ED5E}',
        "Measured in",
        &[("0", "Metric"), ("1", "US")],
    ),
    (
        Format::Decimal,
        '\u{E8EF}',
        "A decimal point is",
        &[(".", "1.5"), (",", "1,5")],
    ),
];

#[derive(PartialEq)]
enum Open {
    Nothing,
    Pictures(usize),
    Keyboards,
}

pub struct RegionPage {
    mine: Vec<Keyboard>,
    all: Vec<Keyboard>,
    open: Open,
    search: TextBox,
    armed: Armed,
}

impl RegionPage {
    pub fn new() -> Self {
        Self {
            mine: keyboards::list(),
            all: Vec::new(),
            open: Open::Nothing,
            search: TextBox::default(),
            armed: Armed::default(),
        }
    }

    fn toggle(&mut self, what: Open) {
        self.open = if self.open == what {
            Open::Nothing
        } else {
            what
        };
        self.search = TextBox::default();
    }

    fn format_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (r, (f, glyph, title)) in PICTURES.into_iter().enumerate() {
            let now = region::get(f).unwrap_or_default();
            let open = self.open == Open::Pictures(r);
            let label = if open { "Close" } else { "Change" };
            rows.push(
                Row::new(glyph, title, region::example(f, &now))
                    .with(vec![button(label, OPEN + r)]),
            );
            if open {
                let choices = region::pictures(f).into_iter().enumerate();
                rows.extend(choices.map(|(c, p)| {
                    let text = format!("{}   \u{B7}   {p}", region::example(f, &p));
                    Row::pick(text, p == now, PICTURE + 100 * r + c)
                }));
            }
        }
        for (l, (f, glyph, title, choices)) in CHOICES.into_iter().enumerate() {
            let now = region::get(f).unwrap_or_default();
            let sub = match f {
                Format::Decimal => "In numbers; the thousands are set apart by the other one",
                _ => "",
            };
            let buttons = choices
                .iter()
                .enumerate()
                .map(|(c, (v, label))| choice(*label, *v == now, CHOICE + 20 * l + c))
                .collect();
            rows.push(Row::new(glyph, title, sub).with(buttons));
        }
        rows
    }

    fn keyboard_rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = self
            .mine
            .iter()
            .enumerate()
            .map(|(i, k)| {
                let mut buttons = Vec::new();
                if !k.default {
                    buttons.push(button("Make default", DEFAULT + i));
                }
                if self.mine.len() > 1 {
                    buttons.push(self.armed.button("Remove", REMOVE + i));
                }
                let sub = if k.default {
                    format!("{} \u{B7} what new windows start with", k.name)
                } else {
                    k.name.clone()
                };
                Row::new('\u{E765}', &k.language, sub).with(buttons)
            })
            .collect();
        let open = self.open == Open::Keyboards;
        let sub = match (open, self.search.0.as_str()) {
            (false, _) => "Alt+Shift changes between them".to_string(),
            (true, "") => "Type to search".into(),
            (true, q) => format!("\u{201C}{q}\u{201D}"),
        };
        let label = if open { "Close" } else { "Add" };
        rows.push(Row::new('\u{E710}', "Add a keyboard", sub).with(vec![button(label, ADD)]));
        if open {
            let q = self.search.0.to_lowercase();
            let all = self.all.iter().enumerate();
            rows.extend(
                all.filter(|(_, k)| !self.mine.iter().any(|m| m.id.eq_ignore_ascii_case(&k.id)))
                    .map(|(i, k)| (i, format!("{}   \u{B7}   {}", k.language, k.name)))
                    .filter(|(_, t)| t.to_lowercase().contains(&q))
                    .map(|(i, t)| Row::pick(t, false, PICK + i)),
            );
        }
        rows
    }
}

impl Source for RegionPage {
    fn refresh(&mut self) {
        self.mine = keyboards::list();
    }

    fn groups(&mut self) -> Vec<Group> {
        let now = clock::now();
        let formats = format!(
            "{}. Now is {}, {}.",
            region::name(),
            String::from_utf16_lossy(&now.date_short()),
            String::from_utf16_lossy(&now.time_short())
        );
        let shown: Vec<String> = region::display_languages()
            .iter()
            .map(|l| region::language_name(l))
            .collect();
        let display = Row::new('\u{F2B7}', "Windows is shown in", shown.join(", "))
            .detail("Another one comes with Windows' own Settings, which needs Explorer");
        let more = Row::new(
            '\u{E775}',
            "Windows' Region window",
            "Another region, currency and number formats",
        );
        vec![
            Group::new("Dates, times and numbers", self.format_rows()).about(formats),
            Group::new("Keyboards", self.keyboard_rows()),
            Group::new(
                "More",
                vec![display, more.with(vec![button("Open", REGION)])],
            ),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let failed = |what: &str, e: crow_win32::Error| (format!("{what}: {}", e.message()), true);
        match id {
            ADD => {
                if self.all.is_empty() {
                    self.all = keyboards::available();
                }
                self.toggle(Open::Keyboards);
                None
            }
            REGION => crow_win32::shell::control_panel("intl.cpl")
                .err()
                .map(|e| failed("Can't open it", e)),
            id if id >= PICTURE => {
                let (r, c) = ((id - PICTURE) / 100, (id - PICTURE) % 100);
                let f = PICTURES.get(r)?.0;
                let p = region::pictures(f).into_iter().nth(c)?;
                self.open = Open::Nothing;
                region::set(f, &p).err().map(|e| failed("Not changed", e))
            }
            id if id >= PICK => {
                let k = self.all.get(id - PICK)?.clone();
                self.toggle(Open::Nothing);
                let r = keyboards::add(&k.id);
                self.refresh();
                Some(match r {
                    Ok(()) => (format!("{} ({}) was added", k.language, k.name), false),
                    Err(e) => failed("It was not added", e),
                })
            }
            id if id >= REMOVE => {
                let k = self.mine.get(id - REMOVE)?.clone();
                if !self.armed.click(id, win) {
                    return None;
                }
                let r = keyboards::remove(&k.id);
                self.refresh();
                r.err().map(|e| failed("It was not removed", e))
            }
            id if id >= DEFAULT => {
                let k = self.mine.get(id - DEFAULT)?.clone();
                let r = keyboards::set_default(&k.id);
                self.refresh();
                r.err().map(|e| failed("Not changed", e))
            }
            id if id >= CHOICE => {
                let (l, c) = ((id - CHOICE) / 20, (id - CHOICE) % 20);
                let (f, _, _, choices) = CHOICES.get(l)?;
                let v = choices.get(c)?.0;
                let mut r = region::set(*f, v);
                if *f == Format::Decimal && r.is_ok() {
                    let other = if v == "." { "," } else { "." };
                    r = region::set(Format::Thousands, other);
                }
                r.err().map(|e| failed("Not changed", e))
            }
            id => {
                self.toggle(Open::Pictures(id.checked_sub(OPEN)?));
                None
            }
        }
    }

    fn typed(&mut self, c: char, _: Win) -> Option<Note> {
        if self.open != Open::Keyboards {
            return None;
        }
        if c == '\u{1b}' {
            self.toggle(Open::Nothing);
            return Some(None);
        }
        self.search.type_char(c).then_some(None)
    }

    fn pasted(&mut self, text: &str) {
        if self.open == Open::Keyboards {
            self.search.paste(text);
        }
    }
}
