//! Events: what Event Viewer and the Reliability Monitor show. How the last two weeks went,
//! day by day; then the logs, by level, time, source and text.

use crow_render::{Color, Rect, Renderer};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, FAINT, GREEN, MUTED, PURPLE, RED, TEXT};
use crow_ui::table::{self, Col, Key, Row, Table};
use crow_win32::Win;
use crow_win32::clock;
use crow_win32::events::{self, Event, Incident, Level, Query, Trouble};
use crow_win32::msg::{VK_DOWN, VK_ESCAPE, VK_NEXT, VK_PRIOR, VK_UP};

use crate::kit::{self, Cx, Field, GAP, Id, Kind, Note, PANE_W, Pane, Typed, Ui, Worker, button};
use crate::{Page, Tool};

const CTL: u16 = 10;
const C_SEARCH: usize = 0;
const C_SOURCE: usize = 1;
const C_ONLY: usize = 2;
const C_COPY: usize = 3;
const C_OLD: usize = 4;
const C_MORE: usize = 5;
const C_ONLINE: usize = 6;
const LOG: u16 = 11;
const LEVEL: u16 = 12;
const RANGE: u16 = 13;
const DAY: u16 = 14;

const DAYS: usize = 14;
/// A day in `FILETIME`'s unit.
const DAY_LONG: u64 = 864_000_000_000;
const STRIP_H: f32 = 104.0;
const FIRST: usize = 1000;

/// Title and name of a log; the first is the list of what went wrong.
const LOGS: [(&str, &str); 5] = [
    ("Reliability", ""),
    ("System", "System"),
    ("Apps", "Application"),
    ("Security", "Security"),
    ("Setup", "Setup"),
];
/// Title and length in days.
const RANGES: [(&str, u64); 4] = [("24 hours", 1), ("7 days", 7), ("30 days", 30), ("All", 0)];

enum Reply {
    /// The answer to question number `.0`.
    Events(u64, Result<Vec<Event>, (String, bool)>),
    Incidents(Result<Vec<Incident>, String>),
}

pub struct Events {
    worker: Worker<Reply>,
    log: usize,
    levels: Vec<Level>,
    range: usize,
    /// Only this day: how many days ago.
    day: Option<usize>,
    source: Option<String>,
    search: Field,
    table: Table,
    area: Rect,
    list: Vec<Event>,
    max: usize,
    /// Number of the question whose answer is awaited.
    asked: u64,
    loading: bool,
    error: Option<(String, bool)>,
    incidents: Option<Result<Vec<Incident>, String>>,
    pane: Pane,
    note: Option<Note>,
}

fn trouble_words(t: Trouble) -> (&'static str, &'static str, Color) {
    match t {
        Trouble::BugCheck => ("blue screen", "blue screens", PURPLE),
        Trouble::PowerLoss => ("sudden shutdown", "sudden shutdowns", RED),
        Trouble::Hardware => ("hardware error", "hardware errors", RED),
        Trouble::DriverReset => ("graphics reset", "graphics resets", AMBER),
        Trouble::Crash => ("app crash", "app crashes", AMBER),
        Trouble::Hang => (
            "app that hung",
            "apps that hung",
            Color::rgba(255, 214, 102, 1.0),
        ),
    }
}

fn incident_title(i: &Incident) -> String {
    match i.what {
        Trouble::BugCheck => "Windows stopped (blue screen)".into(),
        Trouble::PowerLoss => "The PC shut down unexpectedly".into(),
        Trouble::Hardware => "The hardware reported an error".into(),
        Trouble::DriverReset => "The graphics driver was restarted".into(),
        Trouble::Crash => format!("{} crashed", i.app),
        Trouble::Hang => format!("{} hung", i.app),
    }
}

fn level_color(l: Level) -> Color {
    match l {
        Level::Critical => PURPLE,
        Level::Error => RED,
        Level::Warning => AMBER,
        Level::Information => ACCENT,
    }
}

/// Midnight of today, as a `FILETIME`.
fn midnight() -> u64 {
    let n = clock::now();
    let into = n.hour() as u64 * 3600 + n.minute() as u64 * 60 + n.second() as u64;
    let now = kit::now_file_time();
    now - into * 10_000_000 - now % 10_000_000
}

/// How many days ago a time was: 0 is today.
fn days_ago(midnight: u64, t: u64) -> usize {
    if t >= midnight {
        0
    } else {
        ((midnight - t - 1) / DAY_LONG) as usize + 1
    }
}

impl Events {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        let col = |title, width, desc_first| Col {
            title,
            width,
            right: false,
            desc_first,
        };
        let cols = vec![
            col("What happened", 0.0, false),
            col("When", 128.0, true),
            col("Source", 150.0, false),
            col("Event", 58.0, false),
        ];
        let mut table = Table::new(r, cols, 1, true)?;
        table.own_pane = true;
        Ok(Self {
            worker: Worker::new(),
            log: 0,
            levels: vec![Level::Critical, Level::Error, Level::Warning],
            range: 1,
            day: None,
            source: None,
            search: Field::default(),
            table,
            area: Rect::default(),
            list: Vec::new(),
            max: FIRST,
            asked: 0,
            loading: false,
            error: None,
            incidents: None,
            pane: Pane::default(),
            note: None,
        })
    }

    /// From when, and up to when.
    fn span(&self) -> (Option<u64>, Option<u64>) {
        if let Some(d) = self.day {
            let start = midnight() - d as u64 * DAY_LONG;
            return (Some(start), Some(start + DAY_LONG));
        }
        match RANGES[self.range].1 {
            0 => (None, None),
            days => (Some(kit::now_file_time() - days * DAY_LONG), None),
        }
    }

    /// Reads the log again: after a change of anything but the text.
    fn ask(&mut self, win: Option<Win>) {
        self.table.selected = None;
        self.show_selected();
        self.error = None;
        if self.log == 0 {
            self.loading = false;
            self.fill();
            return;
        }
        let (since, until) = self.span();
        let q = Query {
            log: LOGS[self.log].1.into(),
            // The Security log says success and failure, not levels.
            levels: if self.log == 3 {
                Vec::new()
            } else {
                self.levels.clone()
            },
            source: self.source.clone(),
            since,
            until,
        };
        let max = self.max;
        self.asked += 1;
        self.loading = true;
        self.list.clear();
        self.fill();
        let n = self.asked;
        self.worker.run(win, move |send| {
            let r = events::read(&q, max).map_err(|e| {
                (
                    e.message().trim_end().to_string(),
                    crow_win32::elevation::denied(&e),
                )
            });
            send(Reply::Events(n, r));
        });
    }

    /// Fills the table with what was read.
    fn fill(&mut self) {
        let first_line = |m: &str| -> String {
            let l = m.lines().next().unwrap_or("");
            l.chars().take(220).collect()
        };
        let row = |key: String, title: String, e: &Event, color| Row {
            key,
            cells: vec![
                title.clone(),
                kit::when(e.time),
                short_source(&e.source).into(),
                e.id.to_string(),
            ],
            sort: vec![
                Key::Text(title.to_lowercase()),
                Key::Num(e.time as i64),
                Key::Text(e.source.to_lowercase()),
                Key::Num(e.id.into()),
            ],
            dot: Some(color),
            search: format!("{title} {} {} {}", e.message, e.source, e.id).to_lowercase(),
            icon: None,
        };
        let rows = if self.log == 0 {
            let (since, until) = self.span();
            self.shown_incidents(since, until)
                .map(|(i, x)| {
                    let title = incident_title(x);
                    let title = if x.what == Trouble::Crash && !x.why.is_empty() {
                        format!("{title}: {}", x.why)
                    } else {
                        title
                    };
                    row(i.to_string(), title, &x.event, trouble_words(x.what).2)
                })
                .collect()
        } else {
            self.list
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    row(
                        i.to_string(),
                        first_line(&e.message),
                        e,
                        level_color(e.level),
                    )
                })
                .collect()
        };
        self.table.set_rows(rows);
        self.table.set_query(&self.search.text);
    }

    fn all_incidents(&self) -> &[Incident] {
        match &self.incidents {
            Some(Ok(v)) => v,
            _ => &[],
        }
    }

    fn shown_incidents(
        &self,
        since: Option<u64>,
        until: Option<u64>,
    ) -> impl Iterator<Item = (usize, &Incident)> {
        self.all_incidents()
            .iter()
            .enumerate()
            .filter(move |(_, i)| {
                since.is_none_or(|s| i.time >= s) && until.is_none_or(|u| i.time < u)
            })
    }

    fn selected(&self) -> Option<&Event> {
        let i: usize = self.table.selected.as_ref()?.parse().ok()?;
        if self.log == 0 {
            self.all_incidents().get(i).map(|i| &i.event)
        } else {
            self.list.get(i)
        }
    }

    fn show_selected(&mut self) {
        let Some(e) = self.selected().cloned() else {
            self.pane = Pane::default();
            return;
        };
        let sub = format!("Event {}, {}", e.id, kit::when(e.time));
        let mut p = Pane::new(e.source.clone(), sub);
        p.status = Some((level_color(e.level), e.level.label().into()));
        if self.log == 0
            && let Some(i) = self.table.selected.as_ref().and_then(|s| s.parse().ok())
            && let Some(x) = self.all_incidents().get::<usize>(i)
        {
            let mut t = incident_title(x);
            if !x.why.is_empty() {
                t.push_str(&format!(": {}", x.why));
            }
            t.push('.');
            p.status = Some((trouble_words(x.what).2, t));
        }
        p.body = tidy(&e.message);
        p.fact("User", e.user.clone().unwrap_or_default());
        if e.process > 0 {
            p.fact("Process", e.process.to_string());
        }
        p.fact("Computer", e.computer.clone());
        if e.record > 0 {
            p.fact("Number in the log", e.record.to_string());
        }
        if self.log != 0 && self.source.is_none() {
            p.buttons.push(button(
                Some('\u{E71C}'),
                "Only this source",
                Id::Ctl(CTL, C_ONLY),
                Kind::Normal,
            ));
        }
        p.buttons.push(button(
            Some('\u{E8C8}'),
            "Copy",
            Id::Ctl(CTL, C_COPY),
            Kind::Normal,
        ));
        p.buttons.push(button(
            Some('\u{E721}'),
            "Search online",
            Id::Ctl(CTL, C_ONLINE),
            Kind::Normal,
        ));
        p.buttons.push(button(
            Some('\u{E8A7}'),
            "Event Viewer",
            Id::Ctl(CTL, C_OLD),
            Kind::Normal,
        ));
        self.pane.show(p);
    }

    /// "3 app crashes, 1 sudden shutdown" of some incidents.
    fn tally<'i>(list: impl Iterator<Item = &'i Incident> + Clone) -> String {
        let parts: Vec<String> = Trouble::ALL
            .iter()
            .filter_map(|t| {
                let n = list.clone().filter(|i| i.what == *t).count();
                let (one, many, _) = trouble_words(*t);
                (n > 0).then(|| kit::count(n, one, many))
            })
            .collect();
        parts.join(", ")
    }

    /// The reliability card: a sentence, and a column for each day.
    fn draw_strip(&self, ui: &mut Ui<'_, '_>, r: Rect) {
        ui.c.fill_round_rect(r, 12.0, CARD);
        let st = ui.st;
        let midnight = midnight();
        let all = self.all_incidents();
        let of_day = |d: usize| all.iter().filter(move |i| days_ago(midnight, i.time) == d);
        let recent = all.iter().filter(|i| days_ago(midnight, i.time) < DAYS);
        let hot = match ui.hover {
            Some(Id::Ctl(DAY, d)) => Some(d),
            _ => None,
        };
        // The last day something happened, if none of it was today.
        let calm = all.iter().map(|i| days_ago(midnight, i.time)).min();
        let (head, sub) = match (&self.incidents, hot.or(self.day)) {
            (None, _) => ("Reading…".to_string(), String::new()),
            (Some(Err(e)), _) => ("The logs could not be read".to_string(), e.clone()),
            (_, Some(d)) => {
                let t = Self::tally(of_day(d));
                let name = match d {
                    0 => "Today".to_string(),
                    1 => "Yesterday".to_string(),
                    _ => day_name(midnight, d, "dddd, MMMM d"),
                };
                (
                    name,
                    if t.is_empty() {
                        "Nothing went wrong".into()
                    } else {
                        t
                    },
                )
            }
            _ => {
                let t = Self::tally(recent.clone());
                let head = match calm {
                    Some(0) => "Trouble today".to_string(),
                    Some(1) => "No trouble today".to_string(),
                    Some(d) if d < DAYS => format!("No trouble for {d} days"),
                    _ => "Two weeks without trouble".to_string(),
                };
                let sub = if t.is_empty() {
                    "No crashes, blue screens or sudden shutdowns".to_string()
                } else {
                    format!("Last 14 days: {t}")
                };
                (head, sub)
            }
        };
        let cols_w = DAYS as f32 * 34.0;
        let left = Rect::new(r.x + 18.0, r.y, r.w - cols_w - 50.0, r.h);
        let dot = match calm {
            Some(0) => RED,
            Some(1..=2) => AMBER,
            _ => GREEN,
        };
        if matches!(self.incidents, Some(Ok(_))) && hot.or(self.day).is_none() {
            ui.c.fill_ellipse(left.x + 5.0, r.y + 37.0, 5.0, 5.0, dot);
            let at = Rect::new(left.x + 20.0, r.y + 22.0, left.w - 20.0, 30.0);
            ui.text(&head, &st.big, at, TEXT);
        } else {
            let at = Rect::new(left.x, r.y + 22.0, left.w, 30.0);
            ui.text(&head, &st.big, at, TEXT);
        }
        let h = ui.r.measure_height(&kit::utf16(&sub), &st.wrap, left.w);
        let at = Rect::new(left.x, r.y + 56.0, left.w, h.min(34.0));
        ui.text(&sub, &st.wrap, at, MUTED);

        let x0 = r.right() - 16.0 - cols_w;
        for d in 0..DAYS {
            let x = x0 + (DAYS - 1 - d) as f32 * 34.0;
            let cell = Rect::new(x, r.y + 8.0, 32.0, r.h - 16.0);
            let id = Id::Ctl(DAY, d);
            if self.day == Some(d) {
                ui.c.fill_round_rect(cell, 8.0, ACCENT.with_alpha(0.28));
            } else if ui.hot(id) {
                ui.c.fill_round_rect(cell, 8.0, CARD_HOVER);
            }
            ui.hit(cell, id);
            // One block for each, the worst at the bottom; the last one fades when more.
            let base = cell.bottom() - 22.0;
            let blocks: Vec<Color> = Trouble::ALL
                .iter()
                .flat_map(|t| of_day(d).filter(move |i| i.what == *t))
                .map(|i| trouble_words(i.what).2)
                .collect();
            if blocks.is_empty() {
                let bar = Rect::new(x + 8.0, base - 3.0, 16.0, 3.0);
                ui.c.fill_round_rect(bar, 1.5, GREEN.with_alpha(0.55));
            }
            for (i, color) in blocks
                .iter()
                .take(if blocks.len() > 8 { 7 } else { 8 })
                .enumerate()
            {
                let bar = Rect::new(x + 8.0, base - 6.0 - i as f32 * 7.5, 16.0, 6.0);
                ui.c.fill_round_rect(bar, 2.0, *color);
            }
            if blocks.len() > 8 {
                let at = Rect::new(x, base - 67.0, 32.0, 13.0);
                ui.text(&blocks.len().to_string(), &st.small_c, at, MUTED);
            }
            let label = day_name(midnight, d, "ddd");
            let label: String = label.chars().take(2).collect();
            let at = Rect::new(x, cell.bottom() - 18.0, 32.0, 16.0);
            let color = if d == 0 { TEXT } else { FAINT };
            ui.text(&label, &st.small_c, at, color);
        }
    }
}

/// A message without the tabs that lay it out for a wide window.
fn tidy(message: &str) -> String {
    let line = |l: &str| {
        let words: Vec<_> = l.split_whitespace().collect();
        let indent = if l.starts_with(char::is_whitespace) {
            "   "
        } else {
            ""
        };
        format!("{indent}{}", words.join(" "))
    };
    let lines: Vec<String> = message.lines().map(line).collect();
    lines.join(
        "
",
    )
}

/// A source without what they all start with.
fn short_source(s: &str) -> &str {
    s.strip_prefix("Microsoft-Windows-").unwrap_or(s)
}

/// The day `d` days ago in a date picture such as "dddd".
fn day_name(midnight: u64, d: usize, picture: &str) -> String {
    // Noon, so that a change to or from summer time makes no other day of it.
    let t = midnight + DAY_LONG / 2 - d as u64 * DAY_LONG;
    clock::from_file_time(t)
        .map(|l| String::from_utf16_lossy(&l.date_picture(picture)))
        .unwrap_or_default()
}

impl Tool for Events {
    fn refresh(&mut self, win: Option<Win>) {
        self.worker.run(win, move |send| {
            // Today and the 30 days before, for the list's longest range.
            let since = midnight() - 30 * DAY_LONG;
            send(Reply::Incidents(
                events::incidents(since).map_err(|e| e.message()),
            ));
        });
        self.ask(win);
    }

    fn poll(&mut self, _win: Option<Win>) {
        for r in self.worker.poll() {
            match r {
                Reply::Incidents(r) => {
                    self.incidents = Some(r);
                    if self.log == 0 {
                        self.fill();
                    }
                }
                Reply::Events(n, _) if n != self.asked => {} // an older question's
                Reply::Events(_, Ok(list)) => {
                    self.loading = false;
                    self.list = list;
                    self.fill();
                }
                Reply::Events(_, Err(e)) => {
                    self.loading = false;
                    self.error = Some(e);
                }
            }
        }
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>, page: Page) {
        let bar = page.bar;
        let w = 220.0_f32.min(bar.w);
        let field = Rect::new(bar.right() - w, bar.y, w, bar.h);
        if self.log != 0 && self.log != 3 {
            let buttons: Vec<_> = Level::ALL
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    let on = self.levels.contains(l);
                    button(None, l.label(), Id::Ctl(LEVEL, i), Kind::Toggle(on))
                })
                .collect();
            ui.buttons_right(field.x - 8.0, bar.y, bar.h, &buttons);
        }
        let id = Id::Ctl(CTL, C_SEARCH);
        self.search.draw(
            ui,
            field,
            id,
            true,
            Some('\u{E721}'),
            "Search in what is shown",
        );

        let b = page.body;
        self.draw_strip(ui, Rect::new(b.x, b.y, b.w, STRIP_H));

        // The logs, and the time.
        let y = b.y + STRIP_H + GAP;
        let logs: Vec<_> = LOGS
            .iter()
            .enumerate()
            .map(|(i, (title, _))| {
                let kind = Kind::Toggle(i == self.log);
                button(None, *title, Id::Ctl(LOG, i), kind)
            })
            .collect();
        ui.buttons_left(b.x, y, 32.0, &logs);
        let mut right: Vec<_> = Vec::new();
        if let Some(s) = &self.source {
            let id = Id::Ctl(CTL, C_SOURCE);
            right.push(button(Some('\u{E711}'), s.clone(), id, Kind::Toggle(true)));
        }
        for (i, (title, _)) in RANGES.iter().enumerate() {
            // Incidents are read for 30 days.
            if self.log == 0 && i == 3 {
                continue;
            }
            let on = self.day.is_none() && i == self.range;
            right.push(button(None, *title, Id::Ctl(RANGE, i), Kind::Toggle(on)));
        }
        ui.buttons_right(b.right(), y, 32.0, &right);

        let y = y + 32.0 + GAP;
        let list = Rect::new(b.x, y, b.w - PANE_W - GAP, b.bottom() - y);
        let pane = Rect::new(list.right() + GAP, y, PANE_W, list.h);
        self.area = list;
        match &self.error {
            Some((_, true)) => {
                let t = "Only administrators may read this log.";
                ui.empty(list, t);
                self.area = Rect::default();
                if !crow_win32::elevation::elevated() && self.note.is_none() {
                    self.note = Some(Note::Admin(t.into()));
                }
            }
            Some((e, _)) => {
                ui.empty(list, &format!("Windows does not read this log: {e}"));
                self.area = Rect::default();
            }
            None if self.loading || (self.log == 0 && self.incidents.is_none()) => {
                ui.empty(list, "Reading the log…");
            }
            None if self.log == 0 && self.table.total() == 0 => {
                ui.empty(list, "Nothing went wrong in this time.");
                self.area = Rect::default();
            }
            None => ui.table(&mut self.table, list),
        }
        if self.selected().is_some() {
            self.pane.draw(ui, pane);
        } else {
            Pane::draw_empty(ui, pane, "Select an event to read it.");
        }
        if self.list.len() >= self.max && self.log != 0 && !self.loading {
            let b = button(None, "Read more", Id::Ctl(CTL, C_MORE), Kind::Normal);
            let at = Rect::new(list.right() - 104.0, b_foot(page), 104.0, 28.0);
            ui.button(at, &b);
        }
    }

    fn table_hit(&self, x: f32, y: f32) -> Option<table::Hit> {
        if self.area.w <= 0.0 {
            return None;
        }
        self.table.hit(self.area, None, x, y)
    }

    fn click(&mut self, id: Id, cx: &Cx<'_>) {
        match id {
            Id::Table(h) => {
                self.table.click(h);
                self.show_selected();
            }
            Id::Ctl(CTL, C_SEARCH) => self.search.click(cx),
            Id::Ctl(CTL, C_SOURCE) => {
                self.source = None;
                self.ask(cx.win);
            }
            Id::Ctl(CTL, C_ONLY) => {
                self.source = self.selected().map(|e| e.source.clone());
                self.ask(cx.win);
            }
            Id::Ctl(CTL, C_COPY) => self.note = self.pane.copy(cx),
            Id::Ctl(CTL, C_OLD) => {
                if let Err(e) = crow_win32::shell::open("eventvwr.msc") {
                    self.note = Some(Note::failed("Can't open Event Viewer", &e));
                }
            }
            Id::Ctl(CTL, C_ONLINE) => {
                if let Some(e) = self.selected() {
                    let url = format!(
                        "https://www.bing.com/search?q=windows+event+{}+{}",
                        e.id,
                        e.source.replace(|c: char| !c.is_alphanumeric(), "+")
                    );
                    if let Err(e) = crow_win32::shell::open(&url) {
                        self.note = Some(Note::failed("Can't open the browser", &e));
                    }
                }
            }
            Id::Ctl(CTL, C_MORE) => {
                self.max *= 4;
                self.ask(cx.win);
            }
            Id::Ctl(LOG, i) if i < LOGS.len() => {
                self.log = i;
                self.max = FIRST;
                self.source = None;
                if i == 0 && self.range == 3 {
                    self.range = 2;
                }
                self.ask(cx.win);
            }
            Id::Ctl(LEVEL, i) if i < Level::ALL.len() => {
                let l = Level::ALL[i];
                if self.levels.contains(&l) {
                    if self.levels.len() > 1 {
                        self.levels.retain(|x| *x != l);
                    }
                } else {
                    self.levels.push(l);
                }
                self.ask(cx.win);
            }
            Id::Ctl(RANGE, i) if i < RANGES.len() => {
                self.range = i;
                self.day = None;
                self.ask(cx.win);
            }
            Id::Ctl(DAY, d) => {
                self.day = (self.day != Some(d)).then_some(d);
                self.ask(cx.win);
            }
            _ => {}
        }
    }

    fn key(&mut self, vk: u16, _ctrl: bool, shift: bool, _cx: &Cx<'_>) -> bool {
        let step = match vk {
            k if k == VK_DOWN.0 => 1,
            k if k == VK_UP.0 => -1,
            k if k == VK_NEXT.0 => 12,
            k if k == VK_PRIOR.0 => -12,
            _ => 0,
        };
        if step != 0 {
            self.table.step(step, self.area);
            self.show_selected();
            return true;
        }
        if vk == VK_ESCAPE.0 {
            self.search.set("");
            self.table.set_query("");
            return true;
        }
        self.search.key(vk, shift) != Typed::No
    }

    fn char(&mut self, c: char, cx: &Cx<'_>) -> bool {
        let t = self.search.char(c, cx.win);
        if t == Typed::Changed {
            self.table.set_query(&self.search.text);
        }
        t != Typed::No
    }

    fn wheel(&mut self, notches: f32, x: f32, y: f32) {
        if !self.pane.wheel(notches, x, y) {
            self.table.wheel(notches, self.area);
        }
    }

    fn footer(&self) -> String {
        if self.loading || self.error.is_some() {
            return String::new();
        }
        let n = self.table.total();
        if self.log == 0 {
            return kit::count(n, "incident", "incidents");
        }
        if self.list.len() >= self.max {
            format!("The newest {n} events; there are more")
        } else {
            kit::count(n, "event", "events")
        }
    }

    fn note(&mut self) -> &mut Option<Note> {
        &mut self.note
    }

    fn pane_text(&self, line: Option<usize>) -> Option<String> {
        match line {
            Some(i) => self.pane.facts.get(i).map(|f| f.1.clone()),
            None => Some(self.pane.as_text()),
        }
    }

    fn demo(&mut self) {
        if let Ok(log) = std::env::var("CROWSHELL_SNAPSHOT_LOG") {
            self.log = log.parse().unwrap_or(0).min(LOGS.len() - 1);
            self.ask(None);
        }
        self.table.selected = Some("0".into());
        self.show_selected();
    }

    fn settle(&mut self) {
        self.table.selected = Some("0".into());
        self.show_selected();
    }
}

/// Where a button beside the footer's words goes.
fn b_foot(page: Page) -> f32 {
    page.body.bottom() + 8.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_days_back() {
        let m = 100 * DAY_LONG;
        assert_eq!(days_ago(m, m + 5), 0);
        assert_eq!(days_ago(m, m), 0);
        assert_eq!(days_ago(m, m - 1), 1);
        assert_eq!(days_ago(m, m - DAY_LONG), 1);
        assert_eq!(days_ago(m, m - DAY_LONG - 1), 2);
    }

    #[test]
    fn midnight_is_todays() {
        let m = midnight();
        let now = kit::now_file_time();
        assert!(m <= now && now - m < DAY_LONG + DAY_LONG / 12);
    }
}
