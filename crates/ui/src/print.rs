//! The print page: a window with a printer, copies, paper and margins at the left and the
//! pages themselves at the right. What is printed is a [`Document`], which draws its pages
//! the same way for the screen and for paper.
//!
//! The window is a process of its own (CrowShell Print, or Write with `--print`): printers'
//! drivers run in it, and not in the program one was working with.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Backend, Canvas, Color, Rect, Renderer};
use crow_theme::{AMBER, FAINT, MUTED, RED, TEXT};
use crow_win32::printers::{self, Printer, Prints};
use crow_win32::printing::{self, Choice, Setup, Sheet};
use crow_win32::{Win, msg::*};

use crate::app::field::Field;
use crate::app::{self, App, Button, Cx, Ev, Id, Kind, Ui};
use crate::menu::Entry;

/// What a document consists of: that decides what can be chosen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Text,
    Pictures,
    /// Text with a look of its own.
    Formatted,
}

/// The sheet and the part of it that is printed on, device-independent pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Area {
    pub w: f32,
    pub h: f32,
    pub inner: Rect,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    /// Text: points.
    pub size: f32,
    /// Pictures: so many on a page.
    pub per_page: usize,
    /// Pictures cover their place, though something is cut off.
    pub fill: bool,
    /// For paper, not for the screen.
    pub fine: bool,
}

/// Something that can be printed.
pub trait Document: Send + Sync + 'static {
    fn name(&self) -> String;
    fn sort(&self) -> Sort;
    /// Whether it lies, as it is wider than high.
    fn lies(&self) -> bool {
        false
    }
    /// Arranges it on sheets.
    fn lay_out(&self, r: &Renderer, area: Area, look: Look) -> crow_render::Result<Box<dyn Pages>>;
}

/// A document that is arranged on sheets.
pub trait Pages {
    fn count(&self) -> usize;
    /// Draws a page on white, in the sheet's coordinates.
    fn draw(&mut self, page: usize, c: &mut Canvas<'_>, r: &Renderer);
}

const SIZE: (f32, f32) = (960.0, 720.0);
const TITLE_H: f32 = 44.0;
const SIDE: f32 = 300.0;

const PRINT: Id = (1, 0);
const CANCEL: Id = (1, 1);
const PRINTER: Id = (2, 0);
const SETTINGS: Id = (2, 1);
const AGAIN: Id = (2, 2);
const LESS: Id = (3, 0);
const MORE: Id = (3, 1);
const WHICH: Id = (4, 0);
const PAPER: Id = (5, 0);
const TURN: u16 = 6;
const COLOR: u16 = 7;
const SIDES: u16 = 8;
const MARGIN: u16 = 9;
const SIZE_LESS: Id = (10, 0);
const SIZE_MORE: Id = (10, 1);
const PER: u16 = 11;
const FILL: u16 = 12;
const BACK: Id = (13, 0);
const ON: Id = (13, 1);

const M_PRINTER: usize = 1000;
const M_PAPER: usize = 5000;
const T_CLOSE: usize = 1;

/// Margins in DIPs, and what they are called.
const MARGINS: [(f32, &str); 3] = [(38.0, "Narrow"), (76.0, "Normal"), (114.0, "Wide")];
const PER_PAGE: [usize; 4] = [1, 2, 4, 9];

enum Told {
    /// Or whether Windows says no; else its print service is off.
    Printers(Result<Vec<Printer>, bool>),
    /// How a printer prints: for which question of ours.
    Asked(u32, Option<Prints>, Result<Sheet, String>),
    Sent(Result<(), String>),
}

enum Printers {
    Asking,
    /// Windows' print service is off, or (true) says no.
    Off(bool),
    There(Vec<Printer>),
}

struct Page {
    doc: Arc<dyn Document>,
    printers: Printers,
    printer: usize,
    prints: Option<Prints>,
    sheet: Sheet,
    trouble: Option<String>,
    asked: u32,
    landscape: bool,
    color: Option<bool>,
    sides: Option<bool>,
    copies: u16,
    which: Field,
    typing: bool,
    margin: usize,
    look: Look,
    pages: Option<Box<dyn Pages>>,
    page: usize,
    sending: bool,
    sent: Option<String>,
    channel: (Sender<Told>, Receiver<Told>),
}

impl Page {
    fn new(doc: Arc<dyn Document>) -> Self {
        let landscape = doc.lies();
        Self {
            doc,
            printers: Printers::Asking,
            printer: 0,
            prints: None,
            sheet: Sheet::a4(landscape),
            trouble: None,
            asked: 0,
            landscape,
            color: None,
            sides: None,
            copies: 1,
            which: Field::default(),
            typing: false,
            margin: 1,
            look: Look {
                size: 10.0,
                per_page: 1,
                fill: false,
                fine: false,
            },
            pages: None,
            page: 0,
            sending: false,
            sent: None,
            channel: channel(),
        }
    }

    fn area(&self) -> Area {
        area(&self.sheet, MARGINS[self.margin].0)
    }

    fn chosen(&self) -> Option<&Printer> {
        match &self.printers {
            Printers::There(v) => v.get(self.printer),
            _ => None,
        }
    }

    fn choice(&self) -> Option<Choice> {
        Some(Choice {
            printer: self.chosen()?.name.clone(),
            paper: self.prints.as_ref().map(|p| p.paper),
            landscape: self.landscape,
            color: self.color,
            both_sides: self.sides,
            copies: self.copies,
        })
    }

    fn look_for_printers(&mut self, cx: &Cx<'_>) {
        self.printers = Printers::Asking;
        cx.work(&self.channel.0, || {
            let v = printers::list().map_err(|e| printers::denied(&e));
            Some(Told::Printers(v))
        });
    }

    /// Asks the printer about itself (if it is another now) and its paper.
    fn ask(&mut self, cx: &Cx<'_>) {
        self.pages = None;
        let (Some(choice), Some(printer)) = (self.choice(), self.chosen().cloned()) else {
            // Nobody to ask.
            self.sheet = Sheet::a4(self.landscape);
            return;
        };
        if cx.win.is_none() {
            self.sheet = Sheet::a4(self.landscape);
            return;
        }
        self.asked += 1;
        let (n, new) = (self.asked, self.prints.is_none());
        cx.work(&self.channel.0, move || {
            let prints = if new {
                printers::prints(&printer).ok()
            } else {
                None
            };
            let sheet = Setup::new(&choice)
                .map(|s| s.sheet)
                .map_err(|e| e.message().trim().to_string());
            Some(Told::Asked(n, prints, sheet))
        });
    }

    fn told(&mut self, t: Told, cx: &Cx<'_>) {
        match t {
            Told::Printers(Err(e)) => self.printers = Printers::Off(e),
            Told::Printers(Ok(v)) => {
                self.printer = v.iter().position(|p| p.default).unwrap_or(0);
                self.printers = Printers::There(v);
                self.prints = None;
                self.ask(cx);
            }
            Told::Asked(n, prints, sheet) => {
                if let Some(p) = prints {
                    self.color = p.color;
                    self.sides = p.both_sides;
                    self.prints = Some(p);
                }
                if n == self.asked {
                    match sheet {
                        Ok(s) => (self.sheet, self.trouble) = (s, None),
                        Err(e) => self.trouble = Some(e),
                    }
                    self.pages = None;
                }
            }
            Told::Sent(r) => {
                self.sending = false;
                match r {
                    Ok(()) => {
                        let name = self.chosen().map_or("the printer", |p| &p.name);
                        self.sent = Some(format!("Sent to {name}"));
                        cx.timer(T_CLOSE, 4000);
                    }
                    Err(e) => self.trouble = Some(format!("Not printed: {e}")),
                }
            }
        }
    }

    fn count(&self) -> usize {
        self.pages.as_ref().map_or(0, |p| p.count())
    }

    /// Which pages are printed; `None`: what was typed means nothing.
    fn wanted(&self) -> Option<Vec<usize>> {
        printing::pages(&self.which.text, self.count())
    }

    fn print(&mut self, win: Option<Win>) {
        let Some(choice) = self.choice() else { return };
        let (Some(wanted), Some(win), false) = (self.wanted(), win, self.sending) else {
            return;
        };
        if self.sent.is_some() {
            return;
        }
        self.sending = true;
        self.trouble = None;
        let (doc, margin) = (self.doc.clone(), MARGINS[self.margin].0);
        let look = Look {
            fine: true,
            ..self.look
        };
        let tx = self.channel.0.clone();
        let spawned = std::thread::Builder::new().spawn(move || {
            let _com = crow_win32::com::init_mta();
            let r = print(&*doc, &choice, margin, look, &wanted);
            let _ = tx.send(Told::Sent(r.map_err(|e| e.message().trim().to_string())));
            win.post(app::READY, 0, 0);
            // Windows takes the pages from here while the thread is there.
            std::thread::sleep(std::time::Duration::from_secs(3));
        });
        if let Err(e) = spawned {
            self.sending = false;
            self.trouble = Some(e.to_string());
        }
    }

    // --- Drawing ---

    fn draw_side(&mut self, ui: &mut Ui<'_, '_>) {
        let (_, h) = ui.size();
        let st = ui.st;
        let (x, w) = (20.0, SIDE - 20.0);
        let mut y = TITLE_H + 4.0;
        let label = |ui: &mut Ui<'_, '_>, y: f32, s: &str| {
            ui.text(s, &st.small, Rect::new(x, y, w, 18.0), MUTED);
        };
        label(ui, y, "Printer");
        y += 20.0;
        let first = Rect::new(x, y, w, 36.0);
        match &self.printers {
            Printers::Asking => {
                ui.text("Looking for printers...", &st.body, first, FAINT);
                y += 44.0;
            }
            Printers::Off(_) | Printers::There(_) if self.chosen().is_none() => {
                let (title, text) = match &self.printers {
                    Printers::Off(true) => (
                        "Printers are not shown",
                        "Windows doesn't let this account print. An administrator can change that.",
                    ),
                    Printers::Off(false) => (
                        "Printing is off",
                        "Windows' print service doesn't run. You can turn it on in Settings.",
                    ),
                    _ => (
                        "No printer",
                        "There is none yet. You can add one in Settings.",
                    ),
                };
                let card = Rect::new(x, y, w, 128.0);
                ui.c.fill_round_rect(card, 10.0, Color::rgba(255, 179, 64, 0.1));
                let r = Rect::new(x + 14.0, y + 8.0, w - 28.0, 24.0);
                ui.text(title, &st.strong, r, AMBER);
                let r = Rect::new(x + 14.0, y + 34.0, w - 28.0, 40.0);
                ui.text(text, &st.wrap, r, MUTED);
                let r = Rect::new(x + 14.0, y + 84.0, 140.0, 32.0);
                ui.button(r, "Devices & printers", SETTINGS, Kind::Primary);
                let r = Rect::new(x + 162.0, y + 84.0, 90.0, 32.0);
                ui.button(r, "Look again", AGAIN, Kind::Normal);
                y += 140.0;
            }
            _ => {
                let name = self.chosen().map_or(String::new(), |p| p.name.clone());
                drop_down(ui, first, &name, PRINTER);
                y += 44.0;
            }
        }
        label(ui, y, "Copies");
        ui.text(
            "Pages",
            &st.small,
            Rect::new(x + 136.0, y, 100.0, 18.0),
            MUTED,
        );
        y += 20.0;
        stepper(
            ui,
            Rect::new(x, y, 116.0, 34.0),
            &self.copies.to_string(),
            LESS,
            MORE,
        );
        let f = Rect::new(x + 136.0, y, w - 136.0, 34.0);
        self.which.draw(ui, f, WHICH, self.typing, "All, or 1-3, 5");
        y += 46.0;
        label(ui, y, "Paper");
        y += 20.0;
        let paper = match &self.prints {
            Some(p) => p
                .papers
                .iter()
                .find(|x| x.0 == p.paper)
                .map_or("The printer's own".to_string(), |x| x.1.clone()),
            None => "A4".into(),
        };
        drop_down(ui, Rect::new(x, y, w, 36.0), &paper, PAPER);
        y += 44.0;
        let mut choose = |ui: &mut Ui<'_, '_>, what: &str, kind: u16, names: &[&str], at: usize| {
            label(ui, y, what);
            y += 20.0;
            let gap = 6.0;
            let bw = (w - gap * (names.len() - 1) as f32) / names.len() as f32;
            for (i, n) in names.iter().enumerate() {
                let r = Rect::new(x + i as f32 * (bw + gap), y, bw, 32.0);
                ui.button(r, n, (kind, i), Kind::Toggle(i == at));
            }
            y += 42.0;
        };
        let turn = usize::from(self.landscape);
        choose(
            ui,
            "Paper stands or lies",
            TURN,
            &["Upright", "Lying"],
            turn,
        );
        if let Some(on) = self.color {
            let names = ["Color", "Black and white"];
            choose(ui, "Colors", COLOR, &names, usize::from(!on));
        }
        if let Some(on) = self.sides {
            let names = ["One side", "Both sides"];
            choose(ui, "Print on", SIDES, &names, usize::from(on));
        }
        choose(ui, "Margins", MARGIN, &MARGINS.map(|m| m.1), self.margin);
        match self.doc.sort() {
            Sort::Text => {
                label(ui, y, "Text size");
                let size = format!("{:.0} pt", self.look.size);
                let r = Rect::new(x, y + 20.0, 130.0, 34.0);
                stepper(ui, r, &size, SIZE_LESS, SIZE_MORE);
            }
            Sort::Pictures => {
                let at = PER_PAGE.iter().position(|n| *n == self.look.per_page);
                let names = ["1", "2", "4", "9"];
                choose(ui, "Pictures on a page", PER, &names, at.unwrap_or(0));
                let fill = usize::from(self.look.fill);
                choose(ui, "Fit", FILL, &["Whole picture", "Fill"], fill);
            }
            Sort::Formatted => {}
        }
        // At the bottom.
        let y = h - 54.0;
        let can = self.chosen().is_some()
            && !self.sending
            && self.sent.is_none()
            && self.wanted().is_some();
        let (kind, label) = match (can, self.sending) {
            (_, true) => (Kind::Off, "Printing..."),
            (true, _) => (Kind::Primary, "Print"),
            _ => (Kind::Off, "Print"),
        };
        ui.button(Rect::new(x, y, 150.0, 38.0), label, PRINT, kind);
        let cancel = if self.sent.is_some() {
            "Close"
        } else {
            "Cancel"
        };
        let r = Rect::new(x + 158.0, y, w - 158.0, 38.0);
        ui.button(r, cancel, CANCEL, Kind::Normal);
        let r = Rect::new(x, y - 34.0, w, 30.0);
        match (&self.sent, &self.trouble) {
            (Some(s), _) => ui.text(s, &st.small, r, crow_theme::GREEN),
            (_, Some(t)) => ui.text(t, &st.small, r, RED),
            _ if self.count() > 0 && self.wanted().is_none() => {
                ui.text("There are no such pages", &st.small, r, AMBER);
            }
            _ => {}
        }
    }

    fn draw_preview(&mut self, ui: &mut Ui<'_, '_>) {
        let (w, h) = ui.size();
        let st = ui.st;
        let room = Rect::new(SIDE + 24.0, TITLE_H, w - SIDE - 40.0, h - TITLE_H - 16.0);
        ui.c.fill_round_rect(room, 12.0, Color::rgba(0, 0, 0, 0.25));
        if self.pages.is_none() {
            match self.doc.lay_out(ui.r, self.area(), self.look) {
                Ok(p) => self.pages = Some(p),
                Err(e) => self.trouble = Some(e.message()),
            }
        }
        let n = self.count();
        self.page = self.page.min(n.saturating_sub(1));
        let sheet = self.sheet;
        let inner = room.inset(24.0, 24.0);
        let inner = Rect::new(inner.x, inner.y, inner.w, inner.h - 36.0);
        // Never just as large: a canvas is scaled about a point.
        let k = (inner.w / sheet.w).min(inner.h / sheet.h).clamp(0.05, 0.98);
        let paper = Rect::new(
            inner.x + (inner.w - sheet.w * k) / 2.0,
            inner.y + (inner.h - sheet.h * k) / 2.0,
            sheet.w * k,
            sheet.h * k,
        );
        let shade = Color::rgba(0, 0, 0, 0.5);
        ui.c.shadow_around(paper, 2.0, 4.0, 18.0, shade);
        ui.c.fill_rect(paper, Color::rgba(255, 255, 255, 1.0));
        if let (Some(pages), true) = (&mut self.pages, n > 0) {
            let about = (paper.x / (1.0 - k), paper.y / (1.0 - k));
            let (r, page) = (ui.r, self.page);
            ui.c.clip(paper, |c| {
                c.scaled(about, (k, k), |c| pages.draw(page, c, r));
            });
        }
        // Which page it is.
        let y = room.bottom() - 46.0;
        let cx = room.x + room.w / 2.0;
        if n == 0 {
            let r = Rect::new(room.x, y, room.w, 32.0);
            ui.text("Nothing to print", &st.body_c, r, FAINT);
            return;
        }
        let text = format!("{} of {n}", self.page + 1);
        let r = Rect::new(cx - 60.0, y, 120.0, 32.0);
        ui.text(&text, &st.body_c, r, MUTED);
        for (at, g, id, can) in [
            (cx - 100.0, '\u{E76B}', BACK, self.page > 0),
            (cx + 66.0, '\u{E76C}', ON, self.page + 1 < n),
        ] {
            if can {
                ui.icon(Rect::new(at, y, 34.0, 32.0), g, id, Kind::Flat(false));
            }
        }
    }

    fn turn_to(&mut self, by: isize) {
        let n = self.count();
        self.page = self.page.saturating_add_signed(by).min(n.saturating_sub(1));
    }
}

fn print(
    doc: &dyn Document,
    choice: &Choice,
    margin: f32,
    look: Look,
    wanted: &[usize],
) -> crow_win32::Result<()> {
    let r = Renderer::new()?;
    let setup = Setup::new(choice)?;
    let mut pages = doc.lay_out(&r, area(&setup.sheet, margin), look)?;
    r.print(&setup, &doc.name(), wanted.len(), |i, c| {
        pages.draw(wanted[i], c, &r);
    })
}

/// What is printed on, within the margins and what the printer can reach.
fn area(s: &Sheet, margin: f32) -> Area {
    let (l, t) = (s.left.max(margin), s.top.max(margin));
    let (r, b) = (s.right.max(margin), s.bottom.max(margin));
    Area {
        w: s.w,
        h: s.h,
        inner: Rect::new(l, t, (s.w - l - r).max(40.0), (s.h - t - b).max(40.0)),
    }
}

fn drop_down(ui: &mut Ui<'_, '_>, r: Rect, text: &str, id: Id) {
    let st = ui.st;
    let color = ui.plate(r, 8.0, id, Kind::Normal);
    let t = Rect::new(r.x + 12.0, r.y, r.w - 44.0, r.h);
    ui.text(text, &st.body, t, color);
    let g = Rect::new(r.right() - 34.0, r.y, 26.0, r.h);
    ui.glyph('\u{E70D}', &st.glyph_small, g, MUTED);
}

fn stepper(ui: &mut Ui<'_, '_>, r: Rect, text: &str, less: Id, more: Id) {
    let st = ui.st;
    let (a, b) = (
        Rect::new(r.x, r.y, 34.0, r.h),
        Rect::new(r.right() - 34.0, r.y, 34.0, r.h),
    );
    ui.icon(a, '\u{E738}', less, Kind::Normal);
    ui.icon(b, '\u{E710}', more, Kind::Normal);
    ui.text(text, &st.body_c, r, TEXT);
}

impl App for Page {
    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let name = self.doc.name();
        ui.text("Print", &st.heading, Rect::new(20.0, 6.0, 60.0, 32.0), TEXT);
        let w = ui.size().0 - crate::caption::WIDTH - 90.0;
        ui.text(&name, &st.small, Rect::new(72.0, 7.0, w, 32.0), MUTED);
        // Before the side: that says how many pages there are.
        self.draw_preview(ui);
        self.draw_side(ui);
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Start => self.look_for_printers(cx),
            Ev::Ready => {
                while let Ok(t) = self.channel.1.try_recv() {
                    self.told(t, cx);
                }
            }
            Ev::Timer(T_CLOSE) => cx.close(),
            Ev::Down {
                x,
                id,
                button: Button::Left,
                clicks,
                ..
            } => {
                self.typing = id == Some(WHICH);
                if !self.typing {
                    cx.redraw();
                    return false;
                }
                self.which.press(x, clicks, cx);
            }
            Ev::Move { x, .. } => return self.which.moved(x, cx),
            Ev::Up { .. } => {
                self.which.release();
                return false;
            }
            Ev::Wheel { notches, .. } => self.turn_to(if notches > 0.0 { -1 } else { 1 }),
            Ev::Char(c) if self.typing => {
                self.which.char(c, cx.win);
            }
            Ev::Click(id) => return self.click(id, cx),
            Ev::Picked(i) if i >= M_PAPER => {
                if let Some(p) = &mut self.prints
                    && let Some(paper) = p.papers.get(i - M_PAPER)
                {
                    p.paper = paper.0;
                    self.ask(cx);
                }
            }
            Ev::Picked(i) if i >= M_PRINTER => {
                self.printer = i - M_PRINTER;
                self.prints = None;
                self.ask(cx);
            }
            Ev::Key(vk) => return self.key(vk, cx),
            _ => return false,
        }
        true
    }
}

impl Page {
    fn click(&mut self, id: Id, cx: &mut Cx<'_>) -> bool {
        match id {
            PRINT => self.print(cx.win),
            CANCEL => cx.close(),
            PRINTER => {
                if let Printers::There(v) = &self.printers {
                    let entries = v
                        .iter()
                        .enumerate()
                        .map(|(i, p)| entry(M_PRINTER + i, &p.name, i == self.printer))
                        .collect();
                    cx.menu(entries, (20.0, TITLE_H + 62.0));
                }
            }
            PAPER => {
                if let Some(p) = &self.prints {
                    let entries = p
                        .papers
                        .iter()
                        .take(40)
                        .enumerate()
                        .map(|(i, x)| entry(M_PAPER + i, &x.1, x.0 == p.paper))
                        .collect();
                    let at = cx.at;
                    cx.menu(entries, (20.0, at.1 + 16.0));
                }
            }
            SETTINGS => {
                let exe = std::env::current_exe()
                    .unwrap_or_default()
                    .with_file_name("crowshell-settings.exe");
                if let Err(e) = crow_win32::shell::run(&exe.to_string_lossy(), "printers") {
                    self.trouble = Some(e.message());
                }
            }
            AGAIN => self.look_for_printers(cx),
            LESS => self.copies = (self.copies - 1).max(1),
            MORE => self.copies = (self.copies + 1).min(99),
            (TURN, i) => {
                if self.landscape != (i == 1) {
                    self.landscape = i == 1;
                    self.ask(cx);
                }
            }
            (COLOR, i) => self.color = Some(i == 0),
            (SIDES, i) => self.sides = Some(i == 1),
            (MARGIN, i) => {
                self.margin = i;
                self.pages = None;
            }
            SIZE_LESS | SIZE_MORE => {
                let by = if id == SIZE_MORE { 1.0 } else { -1.0 };
                self.look.size = (self.look.size + by).clamp(5.0, 40.0);
                self.pages = None;
            }
            (PER, i) => {
                self.look.per_page = PER_PAGE[i];
                self.pages = None;
            }
            (FILL, i) => {
                self.look.fill = i == 1;
                self.pages = None;
            }
            BACK => self.turn_to(-1),
            ON => self.turn_to(1),
            _ => return false,
        }
        true
    }

    fn key(&mut self, vk: u16, cx: &mut Cx<'_>) -> bool {
        match vk {
            k if k == VK_ESCAPE.0 => cx.close(),
            k if k == VK_RETURN.0 || (k == 0x50 && cx.mods.ctrl) => self.print(cx.win),
            k if k == VK_PRIOR.0 => self.turn_to(-1),
            k if k == VK_NEXT.0 => self.turn_to(1),
            k if self.typing => return self.which.key(k, cx),
            k if k == VK_LEFT.0 || k == VK_UP.0 => self.turn_to(-1),
            k if k == VK_RIGHT.0 || k == VK_DOWN.0 => self.turn_to(1),
            k if k == VK_HOME.0 => self.page = 0,
            k if k == VK_END.0 => self.turn_to(isize::MAX),
            _ => return false,
        }
        true
    }
}

fn entry(id: usize, label: &str, checked: bool) -> Entry {
    Entry::Rich {
        id,
        glyph: if checked { '\u{E73E}' } else { ' ' },
        picture: None,
        label: label.into(),
        checked,
        enabled: true,
    }
}

// --- From other programs ---

/// A file to be printed and then to go, such as `crowshell-print-123.txt`.
pub fn temporary(ext: &str) -> std::path::PathBuf {
    let now = crow_win32::procs::uptime_ms();
    let name = format!("crowshell-print-{}-{now}.{ext}", std::process::id());
    std::env::temp_dir().join(name)
}

/// Starts one of CrowShell's programs beside this one.
pub fn start(exe: &str, args: &str) -> crow_win32::Result<()> {
    let exe = std::env::current_exe()
        .unwrap_or_default()
        .with_file_name(exe);
    crow_win32::shell::run(&exe.to_string_lossy(), args)
}

const EXE: &str = "crowshell-print.exe";

/// Opens the print page for text called `name`.
pub fn text(name: &str, text: &str) -> crow_win32::Result<()> {
    let path = temporary("txt");
    std::fs::write(&path, [b"\xEF\xBB\xBF", text.as_bytes()].concat())?;
    let name = name.replace('"', "'");
    let file = path.display();
    start(
        EXE,
        &format!("--text \"{file}\" --name \"{name}\" --delete"),
    )
}

/// Opens the print page for a picture that is in no file, called `name`.
pub fn picture(r: &Renderer, p: &crow_render::Pixels, name: &str) -> crow_win32::Result<()> {
    let path = temporary("png");
    r.save_picture(&path, p)?;
    let name = name.replace('"', "'");
    let file = path.display();
    start(EXE, &format!("\"{file}\" --name \"{name}\" --delete"))
}

/// Opens the print page for files.
pub fn files<P: AsRef<std::path::Path>>(files: &[P]) -> crow_win32::Result<()> {
    let list: Vec<String> = files
        .iter()
        .take(200)
        .map(|f| format!("\"{}\"", f.as_ref().display()))
        .collect();
    start(EXE, &list.join(" "))
}

/// Opens the print page for a document and stays until it is closed.
pub fn run(doc: Arc<dyn Document>, r: Renderer) -> crow_win32::Result<()> {
    let o = app::Options {
        class: "CrowShell.Print",
        title: format!("{} - Print", doc.name()),
        size: SIZE,
        min: (760.0, 660.0),
        caption: TITLE_H,
        backend: Backend::Software,
    };
    app::run(o, r, Page::new(doc))
}

/// Draws the print page into a PNG, with a made-up printer, or (`off`) while printing is off.
pub fn snapshot(
    doc: Arc<dyn Document>,
    r: &Renderer,
    out: &str,
    off: bool,
) -> crow_win32::Result<()> {
    let mut p = Page::new(doc);
    p.printers = if off {
        Printers::Off(false)
    } else {
        p.prints = Some(Prints {
            papers: vec![(9, "A4".into())],
            paper: 9,
            ..Prints::default()
        });
        (p.color, p.sides) = (Some(true), Some(false));
        Printers::There(vec![Printer {
            name: "Laser printer".into(),
            driver: String::new(),
            port: String::new(),
            jobs: 0,
            trouble: None,
            default: true,
            paused: false,
            shared: false,
            location: String::new(),
            comment: String::new(),
        }])
    };
    if let Ok(n) = std::env::var("CROWSHELL_SNAPSHOT_PER_PAGE") {
        p.look.per_page = n.parse().unwrap_or(1);
    }
    app::snapshot(out, SIZE, r, &mut p, |_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margins() {
        let s = Sheet {
            w: 800.0,
            h: 1000.0,
            left: 50.0,
            top: 5.0,
            right: 5.0,
            bottom: 5.0,
        };
        let a = area(&s, 38.0);
        // The printer reaches no further at the left.
        assert_eq!(a.inner, Rect::new(50.0, 38.0, 712.0, 924.0));
    }
}
