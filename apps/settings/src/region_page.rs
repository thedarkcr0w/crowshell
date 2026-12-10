//! Settings > Language & region: how dates, times, numbers and money are written, the keyboards,
//! the country, and the language Windows shows itself in. What Windows' Region window set.

use crow_win32::keyboards::{self, Keyboard};
use crow_win32::region::{self, Answer, Format};
use crow_win32::{Win, clock, elevated};

use crate::page::{
    Armed, Form, Group, Note, Row, Source, TextBox, Typed, Worker, as_administrator, button,
    choice, primary,
};

const ADD: usize = 1;
const COUNTRY: usize = 2;
const LOCALE: usize = 3;
const LANGUAGE: usize = 4;
const OLD: usize = 5;
const COPY: usize = 6;
const MONEY: usize = 7;
const PACK: usize = 8;
const OWN: usize = 9;
/// The box to write a picture in, and the others' texts ([`TEXTS`]).
const BOX: usize = 300;
const SET_TEXT: usize = 320;
/// Choice `c` of line `l` (of [`NUMBERS`]) is `NUMBER + 20 * l + c`.
const NUMBER: usize = 2000;
/// Line `i` of what is open: a country, a way to write, a language, negative money.
const LINE: usize = 100_000;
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

/// `$` in a label stands for the currency.
const NUMBERS: [(Format, char, &str, &Choices); 9] = [
    (
        Format::Digits,
        '\u{E8EF}',
        "After the decimal point",
        &[
            ("0", "1"),
            ("1", "1.2"),
            ("2", "1.23"),
            ("3", "1.235"),
            ("4", "1.2346"),
        ],
    ),
    (
        Format::Grouping,
        '\u{E8EF}',
        "Digits stand together",
        &[
            ("3;0", "123 456 789"),
            ("3;2;0", "12 34 56 789"),
            ("0", "123456789"),
        ],
    ),
    (
        Format::Negative,
        '\u{E949}',
        "Negative numbers",
        &[
            ("1", "-1.1"),
            ("2", "- 1.1"),
            ("0", "(1.1)"),
            ("3", "1.1-"),
            ("4", "1.1 -"),
        ],
    ),
    (
        Format::LeadingZero,
        '\u{E8EF}',
        "Less than one",
        &[("1", "0.7"), ("0", ".7")],
    ),
    (
        Format::List,
        '\u{E8FD}',
        "Between the items of a list",
        &[(",", ","), (";", ";")],
    ),
    (
        Format::Money,
        '\u{E8C7}',
        "Money",
        &[("0", "$1.1"), ("1", "1.1$"), ("2", "$ 1.1"), ("3", "1.1 $")],
    ),
    (
        Format::MoneyDigits,
        '\u{E8C7}',
        "Money after the decimal point",
        &[("0", "1"), ("2", "1.23"), ("3", "1.235")],
    ),
    (
        Format::Paper,
        '\u{E8A5}',
        "Paper",
        &[("9", "A4"), ("8", "A3"), ("1", "Letter"), ("5", "Legal")],
    ),
    (
        Format::FirstWeek,
        '\u{E8BF}',
        "The first week of a year",
        &[
            ("0", "Has January 1"),
            ("2", "Has 4 of its days"),
            ("1", "Is all its own"),
        ],
    ),
];

/// What is written in a box.
const TEXTS: [(Format, char, &str, &str); 3] = [
    (
        Format::Currency,
        '\u{E8C7}',
        "The currency",
        "Its sign, as $ or \u{20AC}",
    ),
    (Format::Am, '\u{E823}', "Before noon", "As AM"),
    (Format::Pm, '\u{E823}', "After noon", "As PM"),
];
/// The picture's box, after those.
const PICTURE_BOX: usize = TEXTS.len();

#[derive(PartialEq, Clone, Copy)]
enum Open {
    Nothing,
    Pictures(usize),
    Keyboards,
    Countries,
    Locales,
    Languages,
    OldPrograms,
    NegativeMoney,
}

impl Open {
    /// Its lines are looked through by typing.
    fn searches(self) -> bool {
        use Open::*;
        matches!(self, Keyboards | Countries | Locales | OldPrograms)
    }
}

pub struct RegionPage {
    mine: Vec<Keyboard>,
    all: Vec<Keyboard>,
    open: Open,
    search: TextBox,
    armed: Armed,
    /// The lines of what is open: a code and a name.
    lines: Vec<(String, String)>,
    text: Form<4>,
    worker: Worker<Note>,
    /// The languages the user likes, by name; Windows takes a moment to say.
    liked: Vec<String>,
    reader: Worker<Vec<String>>,
}

impl RegionPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            lines: Vec::new(),
            text: Self::texts(),
            worker: Worker::new(win),
            liked: Vec::new(),
            reader: Worker::new(win),
            mine: keyboards::list(),
            all: Vec::new(),
            open: Open::Nothing,
            search: TextBox::default(),
            armed: Armed::default(),
        };
        p.read_liked();
        p
    }

    fn read_liked(&mut self) {
        self.reader.run(|r| {
            let all = region::liked_languages();
            r.send(all.iter().map(|l| region::language_name(l)).collect());
        });
    }

    fn toggle(&mut self, what: Open) {
        self.open = if self.open == what {
            Open::Nothing
        } else {
            what
        };
        self.search = TextBox::default();
        self.text.focus = None;
        self.lines = match self.open {
            Open::Countries => region::countries(),
            Open::Locales | Open::OldPrograms => region::locales(),
            Open::Languages => {
                let all = region::installed_languages().into_iter();
                all.map(|c| (c.clone(), region::language_name(&c)))
                    .collect()
            }
            Open::NegativeMoney => {
                let sign = region::get(Format::Currency).unwrap_or_default();
                let all = region::NEGATIVE_MONEY.iter().enumerate();
                all.map(|(i, p)| (i.to_string(), p.replace('$', &sign)))
                    .collect()
            }
            Open::Pictures(r) => {
                let now = PICTURES.get(r).and_then(|p| region::get(p.0));
                self.text.text[PICTURE_BOX].0 = now.unwrap_or_default();
                Vec::new()
            }
            _ => Vec::new(),
        };
    }

    /// The boxes, with what is set.
    fn texts() -> Form<4> {
        let mut f = Form::default();
        for (i, (format, ..)) in TEXTS.into_iter().enumerate() {
            f.text[i].0 = region::get(format).unwrap_or_default();
        }
        f
    }

    /// A row that opens a list, and the list.
    fn list_rows(&self, what: Open, id: usize, row: Row, now: &str) -> Vec<Row> {
        let open = self.open == what;
        let mut row = row.with(vec![button(if open { "Close" } else { "Change" }, id)]);
        if !open {
            return vec![row];
        }
        if what.searches() {
            row.sub = match self.search.0.as_str() {
                "" => "Type to search".into(),
                q => format!("\u{201C}{q}\u{201D}"),
            };
        }
        let q = self.search.0.to_lowercase();
        let mut rows = vec![row];
        let all = self.lines.iter().enumerate();
        rows.extend(
            all.filter(|(_, (_, name))| name.to_lowercase().contains(&q))
                .map(|(i, (code, name))| Row::pick(name, code == now, LINE + i)),
        );
        rows
    }

    fn number_rows(&self) -> Vec<Row> {
        let sign = region::get(Format::Currency).unwrap_or_default();
        let mut rows = vec![Row::new(
            '\u{E8EF}',
            "Now",
            format!(
                "{} and {}; {} and {}",
                region::number("123456.789"),
                region::number("-123456.789"),
                region::money("1234.5"),
                region::money("-1234.5")
            ),
        )];
        for (l, (f, glyph, title, choices)) in NUMBERS.into_iter().enumerate() {
            let now = region::get(f).unwrap_or_default();
            let buttons = choices
                .iter()
                .enumerate()
                .map(|(c, (v, label))| {
                    let label = label.replace('$', &sign);
                    choice(label, *v == now, NUMBER + 20 * l + c)
                })
                .collect();
            rows.push(Row::new(glyph, title, "").with(buttons));
            if f == Format::Money {
                let now = region::get(Format::NegativeMoney).unwrap_or_default();
                let row = Row::new('\u{E949}', "Negative money", region::money("-1.1"));
                rows.extend(self.list_rows(Open::NegativeMoney, MONEY, row, &now));
            }
        }
        for (i, (_, glyph, title, sub)) in TEXTS.into_iter().enumerate() {
            rows.push(
                Row::new(glyph, title, sub)
                    .field(self.text.field(i, "", BOX + i, 90.0))
                    .with(vec![button("Set", SET_TEXT + i)]),
            );
        }
        rows
    }

    fn country_rows(&self) -> Vec<Row> {
        let code = region::country().unwrap_or_default();
        let name = region::country_name(&code).unwrap_or_else(|| "Windows doesn't say".into());
        let row = Row::new('\u{E909}', "You are in", name)
            .detail("What apps show from around you: news, prices, the weather");
        let mut rows = self.list_rows(Open::Countries, COUNTRY, row, &code);
        let row = Row::new('\u{E775}', "Write as they do in", region::name())
            .detail("Dates, numbers and money all at once; what was changed above is given up");
        rows.extend(self.list_rows(Open::Locales, LOCALE, row, &region::locale()));
        rows
    }

    fn language_rows(&self) -> Vec<Row> {
        let shown = region::display_languages();
        let names: Vec<String> = shown.iter().map(|l| region::language_name(l)).collect();
        let row = Row::new('\u{F2B7}', "Windows is shown in", names.join(", "));
        let mut rows = match region::installed_languages().len() {
            0 | 1 => vec![
                row.detail("The only one on this PC")
                    .with(vec![button("Add one from a file", PACK)]),
            ],
            _ => {
                let now = shown.first().cloned().unwrap_or_default();
                let mut rows = self.list_rows(Open::Languages, LANGUAGE, row, &now);
                if let Some(first) = rows.first_mut() {
                    first.buttons.insert(0, button("Add one from a file", PACK));
                }
                rows
            }
        };
        rows.push(
            Row::new(
                '\u{E8C1}',
                "Languages you like, the best first",
                self.liked.join(", "),
            )
            .detail("Apps and web pages go by it. Windows lets no program change the list"),
        );
        let (code, page) = region::old_programs();
        let row = Row::new(
            '\u{E756}',
            "Programs that know nothing of Unicode",
            format!("{} (code page {page})", region::language_name(&code)),
        );
        rows.extend(self.list_rows(Open::OldPrograms, OLD, row, &code));
        let sub = "What is set on this page, for them too. Asks for an administrator";
        rows.push(
            Row::new('\u{E8C8}', "The welcome screen and new accounts", sub)
                .with(vec![self.armed.button("Copy to them", COPY)]),
        );
        rows
    }

    /// Follows an answer file, as an administrator or not.
    fn answer(&mut self, a: Answer, good: &'static str) {
        self.worker.then(move |r| {
            let args = match &a {
                Answer::Copy => "copy \"\"".to_string(),
                Answer::OldPrograms(c) => format!("old {}", elevated::quoted(c)),
                a => {
                    return r.send(match region::answer(a) {
                        Ok(()) => Some((good.into(), false)),
                        Err(e) => Some((format!("It didn't work: {}", e.message()), true)),
                    });
                }
            };
            r.send(as_administrator(&format!("--region {args}"), good));
        });
    }

    /// A line of what is open was chosen.
    fn chosen(&mut self, i: usize) -> Note {
        let failed = |e: crow_win32::Error| (format!("Not changed: {}", e.message()), true);
        let (code, name) = self.lines.get(i)?.clone();
        let open = self.open;
        self.toggle(open);
        match open {
            Open::Countries => region::set_country(&code).err().map(failed),
            Open::NegativeMoney => region::set(Format::NegativeMoney, &code).err().map(failed),
            Open::Locales => {
                self.answer(
                    Answer::Locale(code),
                    "Open apps may need to start again for it",
                );
                None
            }
            Open::Languages => {
                let good = "Windows shows it after the next sign-in";
                self.answer(Answer::Language(code), good);
                None
            }
            Open::OldPrograms => {
                let good = "It counts after the PC starts again";
                self.answer(Answer::OldPrograms(code), good);
                Some((format!("{name}\u{2026}"), false))
            }
            _ => None,
        }
    }

    /// Sets what is written in box `i`.
    fn set_text(&mut self, i: usize) -> Note {
        let value = self.text.get(i).trim().to_string();
        let f = match (TEXTS.get(i), self.open) {
            (Some(t), _) => t.0,
            (None, Open::Pictures(r)) => PICTURES.get(r)?.0,
            _ => return None,
        };
        if value.is_empty() {
            return Some(("It can't be empty.".into(), true));
        }
        if i == PICTURE_BOX {
            self.toggle(self.open);
        }
        self.text.focus = None;
        let e = region::set(f, &value).err()?;
        Some((format!("Windows doesn't take that: {}", e.message()), true))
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
                let own = self.text.get(PICTURE_BOX);
                let letters = match f {
                    Format::ShortDate | Format::LongDate => {
                        "d day, M month, y year; more letters say more: ddd, MMMM"
                    }
                    _ => "h 12 hours, H 24 hours, m minutes, s seconds, tt AM or PM",
                };
                rows.push(
                    Row::new(glyph, "Your own", region::example(f, own))
                        .detail(letters)
                        .field(self.text.field(PICTURE_BOX, "", BOX + PICTURE_BOX, 220.0))
                        .with(vec![primary("Use", OWN)]),
                );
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
        self.read_liked();
        if self.text.focus.is_none() && !matches!(self.open, Open::Pictures(_)) {
            self.text = Self::texts();
        }
    }

    fn woke(&mut self) -> Note {
        if let Some(l) = self.reader.take().pop() {
            self.liked = l;
        }
        self.worker.take().pop()?
    }

    fn groups(&mut self) -> Vec<Group> {
        let now = clock::now();
        let formats = format!(
            "{}. Now is {}, {}.",
            region::name(),
            String::from_utf16_lossy(&now.date_short()),
            String::from_utf16_lossy(&now.time_short())
        );
        vec![
            Group::new("Dates, times and numbers", self.format_rows()).about(formats),
            Group::new("Keyboards", self.keyboard_rows()),
            Group::new("Numbers and money", self.number_rows()),
            Group::new("Country", self.country_rows()),
            Group::new("Language", self.language_rows()),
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
            COUNTRY => {
                self.toggle(Open::Countries);
                None
            }
            LOCALE => {
                self.toggle(Open::Locales);
                None
            }
            LANGUAGE => {
                self.toggle(Open::Languages);
                None
            }
            OLD => {
                self.toggle(Open::OldPrograms);
                None
            }
            MONEY => {
                self.toggle(Open::NegativeMoney);
                None
            }
            COPY => {
                if self.armed.click(id, win) {
                    self.answer(Answer::Copy, "They have it now");
                }
                None
            }
            PACK => crow_win32::shell::run(&elevated::system32("lpksetup.exe"), "")
                .err()
                .map(|e| failed("Can't start it", e)),
            OWN => self.set_text(PICTURE_BOX),
            id if id >= LINE => self.chosen(id - LINE),
            id if id >= PICTURE => {
                let (r, c) = ((id - PICTURE) / 100, (id - PICTURE) % 100);
                let f = PICTURES.get(r)?.0;
                let p = region::pictures(f).into_iter().nth(c)?;
                self.open = Open::Nothing;
                region::set(f, &p).err().map(|e| failed("Not changed", e))
            }
            id if id >= NUMBER => {
                let (l, c) = ((id - NUMBER) / 20, (id - NUMBER) % 20);
                let (f, _, _, choices) = NUMBERS.get(l)?;
                let v = choices.get(c)?.0;
                region::set(*f, v).err().map(|e| failed("Not changed", e))
            }
            id if (BOX..SET_TEXT).contains(&id) => {
                self.text.focus = Some(id - BOX);
                None
            }
            id if (SET_TEXT..SET_TEXT + TEXTS.len()).contains(&id) => self.set_text(id - SET_TEXT),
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

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.text.typed(c) {
            Typed::Nothing if self.text.focus.is_none() => {}
            Typed::Nothing => return None,
            Typed::Done => return Some(self.set_text(self.text.focus?)),
            Typed::Changed => return Some(None),
            Typed::Left => {
                let open = self.text.get(PICTURE_BOX).to_string();
                self.text = Self::texts();
                self.text.text[PICTURE_BOX].0 = open;
                return Some(None);
            }
        }
        if !self.open.searches() {
            return None;
        }
        if c == '\u{1b}' {
            self.toggle(self.open);
            return Some(None);
        }
        self.search.type_char(c).then_some(None)
    }

    fn pasted(&mut self, text: &str) {
        if self.text.focus.is_some() {
            self.text.pasted(text);
        } else if self.open.searches() {
            self.search.paste(text);
        }
    }
}

/// `--region WHAT LANGUAGE`, run elevated: the exit code.
pub fn command(what: &str, language: &str) -> u32 {
    let a = match what {
        "copy" => Answer::Copy,
        "old" => Answer::OldPrograms(language.into()),
        _ => return 87, // ERROR_INVALID_PARAMETER
    };
    elevated::code_of(&region::answer(&a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_what_is_clicked_do_not_overlap() {
        let most = NUMBERS.iter().map(|n| n.3.len()).max();
        assert!(most <= Some(20) && NUMBER + 20 * NUMBERS.len() <= PICTURE);
        assert!(PICTURE + 100 * PICTURES.len() <= LINE);
        assert_eq!(command("x", ""), 87);
    }
}
