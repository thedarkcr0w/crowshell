//! The window of file operations: for each, how far it is (with a graph of its speed), or what
//! it asks.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crow_render::{Color, Image, Rect};
use crow_theme::window::{BORDER, CARD};
use crow_theme::{ACCENT, AMBER, FAINT, GREEN, MUTED, TEXT};
use crow_ui::field::{Field, Typed};
use crow_ui::kit::{self, Button, Cx, Kind as Look, Ui, button};
use crow_ui::view::{self, Host, View};
use crow_win32::msg::{VK_ESCAPE, VK_RETURN};
use crow_win32::shell::Bgra;
use crow_win32::taskbarlist::{Progress as Done, Reporter};
use crow_win32::{Msg, Win, Window, WindowClass, WindowOptions, copying, files};

use super::engine::{Answer, Choice, Clash, Item, Phase, Progress, Question, Trouble, Why};
use super::{HUB, Op, QUESTION, Sample, UPDATE, What};
use crate::listing;

const CLASS: &str = "CrowShell.Transfer";
const W: f32 = 560.0;
const M: f32 = 20.0;
const BAR: f32 = 40.0;
const GAP: f32 = 12.0;
const MAX_H: f32 = 760.0;
const GRAPH_H: f32 = 76.0;
/// How long after an answer nothing is one: of two clicks (or a key that is held) the second
/// is not meant for the question that comes next.
const TWICE: Duration = Duration::from_millis(350);

/// What a place is: the operation's number, and what of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Id(u64, Part);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Pause,
    Stop,
    Choose(Choice),
    /// The same for the other files.
    All,
    Yes,
    Skip,
    SkipAll,
    Admin,
    /// Where a password is typed, and where that is done.
    Field,
    Unlock,
}

/// What is shown of an operation.
struct Card {
    id: u64,
    what: What,
    label: String,
    dest: Option<PathBuf>,
    progress: Progress,
    speed: f64,
    samples: Vec<Sample>,
    paused: bool,
    stopping: bool,
    question: Option<Arc<Question>>,
}

impl Card {
    fn of(o: &Op) -> Self {
        Self {
            id: o.id,
            what: o.what,
            label: o.label.clone(),
            dest: o.dest.clone(),
            progress: o.progress.clone(),
            speed: o.speed.now,
            samples: o.speed.samples.clone(),
            paused: o.paused,
            stopping: o.stop,
            question: o.question.clone(),
        }
    }
}

/// How far the user is with a question.
#[derive(Default)]
struct Answering {
    /// The question, to notice when it is another one.
    about: Option<Arc<Question>>,
    choices: Vec<Choice>,
    all: bool,
    /// The programs that have the file open, once they are known.
    users: Option<Vec<String>>,
    /// The password.
    field: Field,
}

enum News {
    Picture(PathBuf, Option<Bgra>),
    Users(u64, Vec<String>),
}

struct Transfers {
    cards: Vec<Card>,
    answering: HashMap<u64, Answering>,
    /// Pictures of files there are questions about; `None` while they are being made.
    pictures: HashMap<PathBuf, Option<Image>>,
    tx: Sender<News>,
    rx: Receiver<News>,
    scroll: f32,
    content: f32,
    /// The height it was given.
    height: f32,
    /// It closes because there is nothing more to show.
    leaving: bool,
    /// How far it is, on the window's taskbar button.
    button: Option<Reporter>,
    /// The button was asked for, and perhaps not had.
    asked: bool,
    /// The questions that were drawn, by operation.
    seen: HashMap<u64, Arc<Question>>,
    /// What was answered last, and when.
    answered: Option<(u64, Instant)>,
}

impl Transfers {
    fn new() -> Self {
        let (tx, rx) = channel();
        Self {
            cards: Vec::new(),
            answering: HashMap::new(),
            pictures: HashMap::new(),
            tx,
            rx,
            scroll: 0.0,
            content: 0.0,
            height: 0.0,
            leaving: false,
            button: None,
            asked: false,
            seen: HashMap::new(),
            answered: None,
        }
    }

    /// Shows on the taskbar button how far the operations are.
    fn show_progress(&mut self, win: Win) {
        if !self.asked {
            self.asked = true;
            self.button = Reporter::new(win).ok();
        }
        if let Some(b) = &mut self.button {
            b.show(overall(&self.cards));
        }
    }

    /// Takes over what the hub knows.
    fn update(&mut self, cx: &Cx<'_>) {
        {
            let mut s = HUB.lock();
            s.told = false;
            self.cards = s.ops.iter().map(Card::of).collect();
        }
        while let Ok(n) = self.rx.try_recv() {
            match n {
                News::Picture(p, b) => {
                    let image = b.and_then(|b| kit::picture(cx.r, b));
                    self.pictures.insert(p, image);
                }
                News::Users(id, users) => {
                    if let Some(a) = self.answering.get_mut(&id) {
                        a.users = Some(users);
                    }
                }
            }
        }
        self.prepare(cx);
        let Some(win) = cx.win else { return };
        if self.cards.is_empty() {
            self.leaving = true;
            win.close();
            return;
        }
        let title = match self.cards.as_slice() {
            [one] => match percent(&one.progress) {
                Some(p) if one.question.is_none() => format!("{p} % – {}", heading(one)),
                _ => heading(one),
            },
            all => format!("{} operations", all.len()),
        };
        win.set_title(&title);
        self.show_progress(win);
        self.resize(win, cx);
        win.invalidate();
    }

    /// New questions: what is needed to show them.
    fn prepare(&mut self, cx: &Cx<'_>) {
        let there: Vec<u64> = self.cards.iter().map(|c| c.id).collect();
        self.answering.retain(|id, _| there.contains(id));
        let px = cx.px(64.0);
        for c in &self.cards {
            let Some(q) = &c.question else {
                self.answering.remove(&c.id);
                continue;
            };
            let a = self.answering.entry(c.id).or_default();
            let same = a.about.as_ref().is_some_and(|b| Arc::ptr_eq(b, q));
            if !same {
                *a = Answering {
                    about: Some(q.clone()),
                    field: Field::password(),
                    ..Default::default()
                };
                if let Question::Trouble(t) = &**q
                    && t.in_use
                {
                    let (tx, path, id) = (self.tx.clone(), t.path.clone(), c.id);
                    work(cx.win, move || {
                        let _ = tx.send(News::Users(id, users_of(&path)));
                    });
                }
            }
            // Pictures of what the question is about now.
            let about: Vec<PathBuf> = match &**q {
                Question::Clashes(list) => list
                    .get(a.choices.len())
                    .map(|c| vec![c.new.path.clone(), c.there.path.clone()])
                    .unwrap_or_default(),
                Question::Nuke(_, items) => items.iter().take(1).cloned().collect(),
                Question::Trouble(t) => vec![t.path.clone()],
                Question::Space(..) => Vec::new(),
                Question::Password(p, _) => vec![p.clone()],
            };
            for p in about {
                if self.pictures.contains_key(&p) {
                    continue;
                }
                self.pictures.insert(p.clone(), None);
                let tx = self.tx.clone();
                work(cx.win, move || {
                    let b = files::thumbnail(&p.to_string_lossy(), px);
                    let _ = tx.send(News::Picture(p, b));
                });
            }
        }
    }

    fn wanted_height(&self) -> f32 {
        let cards = self.cards.iter();
        let all: f32 = cards.map(|c| self.card_height(c) + GAP).sum();
        (BAR + all + 8.0).clamp(120.0, MAX_H)
    }

    /// Makes the window as high as what is in it.
    fn resize(&mut self, win: Win, cx: &Cx<'_>) {
        let want = self.wanted_height();
        if (want - self.height).abs() < 1.0 {
            return;
        }
        self.height = want;
        let Some(r) = win.hwnd().rect() else { return };
        let add = crow_win32::dpi::to_px(want - cx.size.1, win.dpi());
        win.set_rect_px(r.left, r.top, r.right, r.bottom + add);
    }

    fn question_of(&self, id: u64) -> Option<&Question> {
        let mut cards = self.cards.iter();
        cards.find(|c| c.id == id)?.question.as_deref()
    }

    /// Answers the question the user sees.
    fn answer(&mut self, id: u64, a: Answer) {
        if is_again(self.answered, id, Instant::now()) {
            return;
        }
        if let Some(q) = self.seen.get(&id) {
            self.answered = Some((id, Instant::now()));
            HUB.answer(id, q, a);
        }
    }

    fn act(&mut self, Id(id, part): Id, cx: &Cx<'_>) {
        match part {
            Part::Pause => HUB.pause(id),
            Part::Stop => HUB.stop(Some(id)),
            Part::Yes => self.answer(id, Answer::Yes),
            Part::Skip => self.answer(id, Answer::Skip),
            Part::SkipAll => self.answer(id, Answer::SkipAll),
            Part::Admin => self.answer(id, Answer::Admin),
            Part::Field => {}
            Part::Unlock => {
                let typed = self.answering.get(&id).map(|a| a.field.text.clone());
                if let Some(p) = typed.filter(|p| !p.is_empty()) {
                    self.answer(id, Answer::Password(p));
                }
            }
            Part::All => {
                if let Some(a) = self.answering.get_mut(&id) {
                    a.all = !a.all;
                }
            }
            Part::Choose(c) => self.choose(id, c, cx),
        }
    }

    fn choose(&mut self, id: u64, c: Choice, cx: &Cx<'_>) {
        let Some(Question::Clashes(list)) = self.question_of(id) else {
            return;
        };
        let list = list.clone();
        let Some(a) = self.answering.get_mut(&id) else {
            return;
        };
        choose(&mut a.choices, &list, c, a.all);
        if a.choices.len() == list.len() {
            let choices = std::mem::take(&mut a.choices);
            self.answer(id, Answer::Choices(choices));
        } else {
            self.prepare(cx);
            if let Some(w) = cx.win {
                self.resize(w, cx);
            }
        }
    }

    // --- drawing ----------------------------------------------------------------------------

    fn card_height(&self, c: &Card) -> f32 {
        let left = self.answering.get(&c.id).map_or(0, |a| a.choices.len());
        match c.question.as_deref() {
            Some(Question::Clashes(l)) if l.len() - left.min(l.len()) > 1 => 288.0,
            Some(Question::Clashes(_)) => 254.0,
            Some(Question::Trouble(_)) => 162.0,
            Some(Question::Nuke(..)) => 126.0,
            Some(Question::Space(..)) => 122.0,
            Some(Question::Password(..)) => 170.0,
            None if has_graph(c) => 226.0,
            None => 90.0,
        }
    }

    /// The operation whose password is being typed.
    fn locked(&self) -> Option<u64> {
        let mut cards = self.cards.iter();
        let locked = |c: &&Card| matches!(c.question.as_deref(), Some(Question::Password(..)));
        cards.find(locked).map(|c| c.id)
    }

    fn draw_password(
        &mut self,
        ui: &mut Ui<'_, '_, Id>,
        r: Rect,
        id: u64,
        file: &Path,
        wrong: bool,
    ) {
        let pic = Rect::new(r.x, r.y + 2.0, 44.0, 44.0);
        self.draw_picture(ui, pic, file);
        let (x, w) = (r.x + 58.0, r.w - 58.0);
        let name = crate::fileops::file_name(file);
        let head = format!("\u{201C}{name}\u{201D} has a password");
        ui.text(&head, &ui.st.heading, Rect::new(x, r.y, w, 24.0), TEXT);
        let (sub, color) = match wrong {
            true => ("That wasn't it. Try another one.", AMBER),
            false => ("It is needed to open what is in it.", MUTED),
        };
        ui.text(sub, &ui.st.body, Rect::new(x, r.y + 26.0, w, 20.0), color);
        let Some(a) = self.answering.get_mut(&id) else {
            return;
        };
        let at = Rect::new(x, r.y + 56.0, w, 34.0);
        let hint = "Password";
        a.field
            .draw(ui, at, Id(id, Part::Field), true, Some('\u{E72E}'), hint);
        let look = match a.field.text.is_empty() {
            true => Look::Off,
            false => Look::Primary,
        };
        let mut all = [
            button(None, "Open", Id(0, Part::Unlock), look),
            button(None, "Cancel", Id(0, Part::Stop), Look::Normal),
        ];
        own(&mut all, id);
        ui.buttons_right(r.right(), r.bottom() - 32.0, 32.0, &all);
    }

    fn draw_card(&self, ui: &mut Ui<'_, '_, Id>, r: Rect, c: &Card) {
        ui.card(r);
        let inner = Rect::new(r.x + 16.0, r.y + 14.0, r.w - 32.0, r.h - 28.0);
        match c.question.as_deref() {
            Some(Question::Clashes(list)) => self.draw_clash(ui, inner, c, list),
            Some(Question::Trouble(t)) => self.draw_trouble(ui, inner, c, t),
            Some(Question::Nuke(why, items)) => self.draw_nuke(ui, inner, c, *why, items),
            Some(Question::Space(need, dir)) => draw_space(ui, inner, c, *need, dir),
            // Drawn by `draw_password`.
            Some(Question::Password(..)) => {}
            None => draw_progress(ui, inner, c),
        }
    }

    fn draw_picture(&self, ui: &mut Ui<'_, '_, Id>, r: Rect, p: &Path) {
        match self.pictures.get(p) {
            Some(Some(img)) => kit::fit(ui.c, img, r),
            Some(None) => {}
            None => ui.glyph('\u{E7C3}', &ui.st.glyph_big, r, FAINT),
        }
    }

    fn draw_clash(&self, ui: &mut Ui<'_, '_, Id>, r: Rect, c: &Card, list: &[Clash]) {
        let none = Answering::default();
        let a = self.answering.get(&c.id).unwrap_or(&none);
        let Some(clash) = list.get(a.choices.len()) else {
            return;
        };
        let name = crate::fileops::file_name(&clash.there.path);
        let kind = if clash.there.is_dir { "folder" } else { "file" };
        let t = format!("There is a {kind} called \u{201C}{name}\u{201D} already");
        let h = ui.wrapped(&t, &ui.st.wrap_heading, r, TEXT).min(40.0);
        let dir = clash.there.path.parent().unwrap_or(&clash.there.path);
        let mut sub = format!("in {}", dir.display());
        if list.len() > 1 {
            sub = format!("{} of {}, {sub}", a.choices.len() + 1, list.len());
        }
        let at = Rect::new(r.x, r.y + h + 2.0, r.w, 20.0);
        ui.text(&sub, &ui.st.small, at, MUTED);
        let y = r.y + h + 32.0;
        let w = (r.w - 12.0) / 2.0;
        let sides = [
            ("The new one", &clash.new, &clash.there),
            ("The one there", &clash.there, &clash.new),
        ];
        for (i, (title, item, other)) in sides.into_iter().enumerate() {
            let side = Rect::new(r.x + i as f32 * (w + 12.0), y, w, 120.0);
            self.draw_side(ui, side, title, item, other);
        }
        let y = y + 134.0;
        let can = |yes, look| if yes { look } else { Look::Off };
        let replace = match c.what {
            What::Move | What::Copy | What::Unpack | What::Add | What::Restore => {
                can(clash.can_replace(), Look::Primary)
            }
            _ => Look::Off,
        };
        let id = |c| Id(0, Part::Choose(c));
        let mut buttons = [
            button(None, "Replace it", id(Choice::Replace), replace),
            button(None, "Skip", id(Choice::Skip), Look::Normal),
            button(None, "Keep both", id(Choice::Both), Look::Normal),
        ];
        own(&mut buttons, c.id);
        ui.buttons_left(r.x, y, 32.0, &buttons);
        let mut stop = [button(None, "Stop", Id(0, Part::Stop), Look::Quiet)];
        own(&mut stop, c.id);
        ui.buttons_right(r.right(), y, 32.0, &stop);
        let left = list.len() - a.choices.len() - 1;
        if left > 0 {
            let t = match left {
                1 => "The same for the other one".to_string(),
                n => format!("The same for the other {n}"),
            };
            ui.check(r.x, y + 38.0, &t, Some(a.all), true, Id(c.id, Part::All));
        }
    }

    /// One of two files of a name.
    fn draw_side(&self, ui: &mut Ui<'_, '_, Id>, r: Rect, title: &str, item: &Item, other: &Item) {
        ui.c.fill_round_rect(r, 10.0, CARD);
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        let at = Rect::new(r.x + 12.0, r.y + 8.0, r.w - 24.0, 18.0);
        ui.text(title, &ui.st.small, at, MUTED);
        let pic = Rect::new(r.x + 12.0, r.y + 34.0, 64.0, 72.0);
        self.draw_picture(ui, pic, &item.path);
        let x = pic.right() + 12.0;
        let w = r.right() - x - 8.0;
        let mut y = r.y + 36.0;
        let mut line = |ui: &mut Ui<'_, '_, Id>, t: &str, tag: Option<&str>| {
            ui.text(t, &ui.st.body, Rect::new(x, y, w, 18.0), TEXT);
            if let Some(tag) = tag {
                ui.text(tag, &ui.st.small, Rect::new(x, y + 17.0, w, 16.0), GREEN);
            }
            y += if tag.is_some() { 38.0 } else { 24.0 };
        };
        if item.is_dir {
            return line(ui, "A folder", None);
        }
        let bigger = (item.size > other.size && !other.is_dir).then_some("bigger");
        line(ui, &listing::size_text(item.size), bigger);
        let newer = (item.changed > other.changed && !other.is_dir).then_some("newer");
        line(ui, &date(item.changed), newer);
    }

    fn draw_trouble(&self, ui: &mut Ui<'_, '_, Id>, r: Rect, c: &Card, t: &Trouble) {
        let pic = Rect::new(r.x, r.y + 2.0, 44.0, 44.0);
        self.draw_picture(ui, pic, &t.path);
        let x = r.x + 58.0;
        let w = r.w - 58.0;
        let name = crate::fileops::file_name(&t.path);
        let verb = match t.verb {
            "copy" => "copied",
            "move" => "moved",
            "extract" => "extracted",
            "compress" => "compressed",
            "change" => "changed",
            "restore" => "restored",
            _ => "deleted",
        };
        let head = format!("\u{201C}{name}\u{201D} can't be {verb}");
        let at = Rect::new(x, r.y, w, 24.0);
        ui.text(&head, &ui.st.heading, at, TEXT);
        let users = self.answering.get(&c.id).and_then(|a| a.users.as_ref());
        let why = match users {
            _ if !t.in_use => t.reason.clone(),
            Some(u) if !u.is_empty() => format!("It is open in {}.", u.join(", ")),
            _ => "Another program has it open.".into(),
        };
        let at = Rect::new(x, r.y + 28.0, w, 40.0);
        ui.clip(at, |ui| {
            ui.wrapped(&why, &ui.st.wrap, at, AMBER);
        });
        let dir = t.path.parent().unwrap_or(&t.path).display().to_string();
        let at = Rect::new(x, r.y + 64.0, w, 18.0);
        ui.text(&dir, &ui.st.small, at, FAINT);
        let y = r.bottom() - 32.0;
        let mut all = vec![
            button(None, "Try again", Id(0, Part::Yes), Look::Primary),
            button(None, "Skip", Id(0, Part::Skip), Look::Normal),
            button(None, "Skip all", Id(0, Part::SkipAll), Look::Normal),
        ];
        if t.admin {
            let b = button(
                Some('\u{EA18}'),
                "As administrator",
                Id(0, Part::Admin),
                Look::Normal,
            );
            all.insert(1, b);
        }
        own(&mut all, c.id);
        ui.buttons_left(r.x, y, 32.0, &all);
        let mut stop = [button(None, "Stop", Id(0, Part::Stop), Look::Quiet)];
        own(&mut stop, c.id);
        ui.buttons_right(r.right(), y, 32.0, &stop);
    }

    fn draw_nuke(&self, ui: &mut Ui<'_, '_, Id>, r: Rect, c: &Card, why: Why, items: &[PathBuf]) {
        let pic = Rect::new(r.x, r.y + 2.0, 48.0, 48.0);
        match items.first() {
            Some(p) if items.len() == 1 => self.draw_picture(ui, pic, p),
            _ => ui.glyph('\u{E74D}', &ui.st.glyph_big, pic, MUTED),
        }
        let x = r.x + 62.0;
        let w = r.w - 62.0;
        let what = nuked(why, items, &c.label);
        let (head, sub) = match why {
            Why::All => (
                "Empty the Recycle Bin?".to_string(),
                "Everything in it is deleted for good.".to_string(),
            ),
            Why::Asked => (
                format!("Delete {what} for good?"),
                "This can't be undone.".into(),
            ),
            Why::NoBin => (
                format!("Delete {what} for good?"),
                "The Recycle Bin can't take this: it is too big, or its drive has none.".into(),
            ),
        };
        ui.text(&head, &ui.st.heading, Rect::new(x, r.y, w, 24.0), TEXT);
        let at = Rect::new(x, r.y + 26.0, w, 40.0);
        ui.wrapped(&sub, &ui.st.wrap, at, MUTED);
        let label = if why == Why::All { "Empty" } else { "Delete" };
        let mut all = [
            button(None, label, Id(0, Part::Yes), Look::Danger),
            button(None, "Cancel", Id(0, Part::Stop), Look::Normal),
        ];
        own(&mut all, c.id);
        ui.buttons_right(r.right(), r.bottom() - 32.0, 32.0, &all);
    }
}

/// Runs something slow, then has the window look again.
fn work(win: Option<Win>, f: impl FnOnce() + Send + 'static) {
    let Some(win) = win else {
        return f();
    };
    let spawned = std::thread::Builder::new()
        .name("transfer-look".into())
        .spawn(move || {
            let _com = crow_win32::com::init_sta();
            f();
            win.post(UPDATE, 0, 0);
        });
    if let Err(e) = spawned {
        eprintln!("transfer: {e}");
    }
}

/// Whether an answer comes so soon after the last one that it is not meant ([`TWICE`]).
fn is_again(last: Option<(u64, Instant)>, id: u64, now: Instant) -> bool {
    last.is_some_and(|(of, when)| of == id && now.saturating_duration_since(when) < TWICE)
}

/// What is to be deleted for good, in words.
fn nuked(why: Why, items: &[PathBuf], label: &str) -> String {
    match items {
        // It may be one of several.
        [one] if why == Why::NoBin => {
            format!("\u{201C}{}\u{201D}", crate::fileops::file_name(one))
        }
        [] | [_] => format!("\u{201C}{label}\u{201D}"),
        all => format!("{} items", all.len()),
    }
}

/// The buttons of one operation.
fn own(buttons: &mut [Button<Id>], id: u64) {
    for b in buttons {
        b.id.0 = id;
    }
}

/// The programs that have a file, or something in a folder, open.
fn users_of(p: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut todo = vec![p.to_path_buf()];
    while let Some(p) = todo.pop() {
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_symlink() => {}
            Ok(m) if m.is_dir() => {
                let dir = std::fs::read_dir(&p).into_iter().flatten().flatten();
                todo.extend(dir.map(|e| e.path()));
            }
            _ => files.push(p),
        }
        // Looking for all of a big folder's would take too long.
        if files.len() >= 500 {
            break;
        }
    }
    let mut names: Vec<String> = copying::users_of(&files)
        .into_iter()
        .map(|u| u.name)
        .filter(|n| !n.is_empty())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// A choice for the file asked about, and for `all` the others it can be for. (Pure; unit
/// tested.)
fn choose(choices: &mut Vec<Choice>, list: &[Clash], c: Choice, all: bool) {
    loop {
        let Some(clash) = list.get(choices.len()) else {
            return;
        };
        if c == Choice::Replace && !clash.can_replace() {
            return;
        }
        choices.push(c);
        if !all {
            return;
        }
    }
}

fn heading(c: &Card) -> String {
    let verb = match c.what {
        What::Copy => "Copying",
        What::Move => "Moving",
        What::Recycle => "Moving to the Recycle Bin:",
        What::Delete | What::Purge => "Deleting",
        What::Empty => return "Emptying the Recycle Bin".into(),
        What::Unpack => "Extracting",
        What::Pack | What::Add => "Compressing",
        What::TakeOut => "Deleting",
        What::RenameIn => "Renaming",
        What::Restore => "Restoring",
    };
    format!("{verb} {}", c.label)
}

fn percent(p: &Progress) -> Option<u32> {
    if p.phase != Phase::Working {
        return None;
    }
    // Bytes where there are any: items are no measure of how long it takes.
    let (done, all) = if p.bytes > 0 && p.bytes_done <= p.bytes {
        (p.bytes_done, p.bytes)
    } else {
        (p.items_done, p.items)
    };
    (all > 0).then(|| ((done as f64 / all as f64) * 100.0).min(100.0) as u32)
}

/// How far all of them are together: what waits for the user before what goes on.
fn overall(cards: &[Card]) -> Done {
    let known: Vec<f32> = cards
        .iter()
        .filter_map(|c| Some(percent(&c.progress)? as f32 / 100.0))
        .collect();
    if cards.is_empty() {
        return Done::None;
    }
    let asks = cards.iter().any(|c| c.question.is_some());
    let at = match known.len() {
        0 if asks => 1.0,
        0 => return Done::Unknown,
        n => known.iter().sum::<f32>() / n as f32,
    };
    if asks {
        Done::Error(at)
    } else if cards.iter().all(|c| c.paused) {
        Done::Paused(at)
    } else {
        Done::Normal(at)
    }
}

fn has_graph(c: &Card) -> bool {
    matches!(
        c.what,
        What::Copy | What::Move | What::Unpack | What::Pack | What::Add
    ) && c.progress.phase == Phase::Working
        && c.progress.bytes > 0
}

/// "About 2 minutes". (Pure; unit tested.)
fn time_left(seconds: f64) -> String {
    let s = seconds.max(0.0);
    let many = |n: f64, one: &str, all: &str| {
        let n = n.round().max(1.0) as u64;
        format!("{n} {}", if n == 1 { one } else { all })
    };
    match s {
        s if s < 4.0 => "A moment".into(),
        s if s < 60.0 => format!("About {} seconds", ((s / 5.0).ceil() * 5.0) as u64),
        s if s < 3570.0 => format!("About {}", many(s / 60.0, "minute", "minutes")),
        s if s < 86_400.0 => {
            let m = (s / 60.0).round() as u64;
            let (h, m) = (m / 60, m % 60 / 5 * 5);
            let hours = many(h as f64, "hour", "hours");
            match m {
                0 => format!("About {hours}"),
                m => format!("About {hours} {m} minutes"),
            }
        }
        _ => "More than a day".into(),
    }
}

/// "245 MB". (Pure; unit tested.)
fn size(b: f64) -> String {
    let units = ["bytes", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (b, 0);
    while v >= 1000.0 && i + 1 < units.len() {
        v /= 1024.0;
        i += 1;
    }
    let digits = usize::from(i > 1 && v < 100.0);
    format!("{v:.digits$} {}", units[i])
}

fn date(t: u64) -> String {
    let Some(t) = crow_win32::clock::from_file_time(t) else {
        return String::new();
    };
    format!(
        "{}  {}",
        String::from_utf16_lossy(&t.date_short()),
        String::from_utf16_lossy(&t.time_short())
    )
}

fn draw_space(ui: &mut Ui<'_, '_, Id>, r: Rect, c: &Card, need: u64, dir: &Path) {
    let root = copying::volume_of(dir).unwrap_or_default().to_uppercase();
    let head = format!("There isn't enough room on {root}");
    let at = Rect::new(r.x, r.y, r.w, 24.0);
    ui.text(&head, &ui.st.heading, at, TEXT);
    let t = format!("It takes {} more than there is.", size(need as f64));
    let at = Rect::new(r.x, r.y + 26.0, r.w, 20.0);
    ui.text(&t, &ui.st.body, at, MUTED);
    let mut all = [
        button(None, "Try again", Id(0, Part::Yes), Look::Primary),
        button(None, "Go on anyway", Id(0, Part::Skip), Look::Normal),
        button(None, "Stop", Id(0, Part::Stop), Look::Normal),
    ];
    own(&mut all, c.id);
    ui.buttons_right(r.right(), r.bottom() - 32.0, 32.0, &all);
}

fn draw_progress(ui: &mut Ui<'_, '_, Id>, r: Rect, c: &Card) {
    let p = &c.progress;
    // Pause and Stop.
    let mut x = r.right() - 30.0;
    let stop = button(Some('\u{E711}'), "", Id(c.id, Part::Stop), Look::Quiet);
    ui.button(Rect::new(x, r.y - 4.0, 30.0, 30.0), &stop);
    if p.phase != Phase::Waiting {
        x -= 34.0;
        let g = if c.paused { '\u{E768}' } else { '\u{E769}' };
        let pause = button(Some(g), "", Id(c.id, Part::Pause), Look::Quiet);
        ui.button(Rect::new(x, r.y - 4.0, 30.0, 30.0), &pause);
    }
    let at = Rect::new(r.x, r.y, x - r.x - 10.0, 22.0);
    ui.text(&heading(c), &ui.st.heading, at, TEXT);
    let mut sub = match (&c.dest, p.phase) {
        _ if c.stopping => "Stopping…".to_string(),
        (_, Phase::Waiting) => "Windows is at it…".into(),
        (_, Phase::Counting) => format!(
            "Looking at what there is: {} items, {}",
            listing::group(p.items),
            size(p.bytes as f64)
        ),
        (Some(d), _) => format!("to {}", d.display()),
        (None, _) => format!(
            "{} of {} items",
            listing::group(p.items_done),
            listing::group(p.items)
        ),
    };
    if c.paused {
        sub = format!("Paused; {sub}");
    }
    let at = Rect::new(r.x, r.y + 24.0, r.w - 60.0, 18.0);
    ui.text(&sub, &ui.st.small, at, MUTED);
    let color = if c.paused { AMBER } else { ACCENT };
    let done = percent(p);
    if let Some(n) = done {
        let at = Rect::new(r.right() - 60.0, r.y + 26.0, 60.0, 18.0);
        ui.text(&format!("{n} %"), &ui.st.body_r, at, TEXT);
    }
    if !has_graph(c) {
        let bar = Rect::new(r.x, r.y + 52.0, r.w, 6.0);
        match done {
            Some(n) => ui.bar(bar, n as f32 / 100.0, color),
            None => ui.bar(bar, 0.0, color),
        }
        return;
    }
    let g = Rect::new(r.x, r.y + 52.0, r.w, GRAPH_H);
    draw_graph(ui, g, c, color);
    let y = g.bottom() + 10.0;
    let now = crate::fileops::file_name(&p.now);
    let left = p.bytes.saturating_sub(p.bytes_done);
    let time = match c.speed {
        _ if c.paused => "Paused".to_string(),
        s if s > 1.0 && c.samples.len() > 3 => time_left(left as f64 / s),
        _ => "Working it out…".into(),
    };
    let items = format!(
        "{} ({})",
        listing::group(p.items.saturating_sub(p.items_done)),
        size(left as f64)
    );
    for (i, (label, value)) in [("Now", &now), ("Time left", &time), ("Items left", &items)]
        .into_iter()
        .enumerate()
    {
        let y = y + i as f32 * 20.0;
        ui.text(label, &ui.st.small, Rect::new(r.x, y, 70.0, 18.0), FAINT);
        let at = Rect::new(r.x + 74.0, y, r.w - 74.0, 18.0);
        ui.text(value, &ui.st.small, at, MUTED);
    }
}

/// How fast it went, over how far it is.
fn draw_graph(ui: &mut Ui<'_, '_, Id>, g: Rect, c: &Card, color: Color) {
    let p = &c.progress;
    ui.c.fill_round_rect(g, 8.0, Color::rgba(0, 0, 0, 0.22));
    let part = (p.bytes_done as f64 / p.bytes.max(1) as f64).clamp(0.0, 1.0) as f32;
    let top = c
        .samples
        .iter()
        .fold(c.speed, |m, s| m.max(s.speed))
        .max(1.0)
        * 1.15;
    let at = |part: f32, speed: f64| {
        (
            g.x + g.w * part.clamp(0.0, 1.0),
            g.bottom() - (g.h - 4.0) * (speed / top) as f32,
        )
    };
    let edge = at(part, 0.0).0;
    ui.clip(g, |ui| {
        // What is done.
        let done = Rect::new(g.x, g.y, edge - g.x, g.h);
        ui.c.fill_rect(done, color.with_alpha(0.14));
        for k in 1..4 {
            let y = g.y + g.h * k as f32 / 4.0;
            let line = Rect::new(g.x, y, g.w, 1.0);
            ui.c.fill_rect(line, Color::rgba(255, 255, 255, 0.05));
        }
        if let Some(first) = c.samples.first() {
            let mut line: Vec<(f32, f32)> = vec![at(0.0, first.speed)];
            line.extend(c.samples.iter().map(|s| at(s.at, s.speed)));
            let last = c.samples[c.samples.len() - 1];
            line.push(at(part.max(last.at), last.speed));
            let end = line[line.len() - 1].0;
            let mut area = line.clone();
            area.push((end, g.bottom()));
            area.push((g.x, g.bottom()));
            ui.c.fill_polygon(&area, color.with_alpha(0.40));
            ui.c.polyline(&line, color, 1.6);
            // How fast it is now.
            let y = at(0.0, c.speed).1;
            let now = Rect::new(g.x, y, g.w, 1.0);
            ui.c.fill_rect(now, Color::rgba(255, 255, 255, 0.35));
            let t = if c.paused {
                "Paused".to_string()
            } else {
                format!("{}/s", size(c.speed))
            };
            // Above the line, or below it where there is no room.
            let ty = if y - 20.0 > g.y { y - 20.0 } else { y + 3.0 };
            let at = Rect::new(g.x + 8.0, ty, g.w - 16.0, 18.0);
            ui.text(&t, &ui.st.small_r, at, TEXT);
        }
    });
    ui.c.stroke_round_rect(g.inset(0.5, 0.5), 7.5, BORDER, 1.0);
}

impl View for Transfers {
    type Id = Id;

    fn bar(&self) -> f32 {
        BAR
    }

    fn start(&mut self, cx: &Cx<'_>) {
        HUB.lock().window = cx.win;
        self.update(cx);
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_, Id>) {
        let (w, h) = ui.size();
        let asking = self.cards.iter();
        let asking = asking.filter_map(|c| Some((c.id, c.question.clone()?)));
        self.seen = asking.collect();
        let t = match self.cards.as_slice() {
            [one] => match percent(&one.progress).filter(|_| one.question.is_none()) {
                Some(p) => format!("{p} % done"),
                None => "Files".into(),
            },
            all => format!("{} operations", all.len()),
        };
        let at = Rect::new(M, 0.0, w - 180.0, BAR);
        ui.text(&t, &ui.st.small, at, MUTED);
        let page = Rect::new(0.0, BAR, w, h - BAR);
        self.scroll = self.scroll.clamp(0.0, (self.content - page.h).max(0.0));
        let mut y = page.y - self.scroll;
        let top = y;
        ui.clip(page, |ui| {
            let mut asks = None;
            for c in &self.cards {
                let r = Rect::new(M - 8.0, y, w - 2.0 * M + 16.0, self.card_height(c));
                self.draw_card(ui, r, c);
                y += r.h + GAP;
                if let (None, Some(Question::Password(p, wrong))) = (&asks, c.question.as_deref()) {
                    let inner = Rect::new(r.x + 16.0, r.y + 14.0, r.w - 32.0, r.h - 28.0);
                    asks = Some((inner, c.id, p.clone(), *wrong));
                }
            }
            if let Some((r, id, p, wrong)) = asks {
                self.draw_password(ui, r, id, &p, wrong);
            }
        });
        self.content = y - top;
        ui.scrollbar(page, self.scroll, self.content);
    }

    fn click(&mut self, id: Id, cx: &Cx<'_>) {
        self.act(id, cx);
    }

    fn wheel(&mut self, notches: f32, cx: &Cx<'_>) {
        self.scroll -= crow_win32::wheel::by(notches, 60.0, cx.size.1 - BAR);
    }

    fn press(&mut self, id: Option<Id>, double: bool, cx: &Cx<'_>) {
        if let Some(Id(id, Part::Field)) = id
            && let Some(a) = self.answering.get_mut(&id)
        {
            a.field.press(cx, double);
        }
    }

    fn char(&mut self, c: char, cx: &Cx<'_>) {
        if let Some(a) = self.locked().and_then(|id| self.answering.get_mut(&id)) {
            a.field.char(c, cx.win);
        }
    }

    fn key(&mut self, vk: u16, ctrl: bool, shift: bool, cx: &Cx<'_>) -> bool {
        if let Some(id) = self.locked()
            && let Some(a) = self.answering.get_mut(&id)
            && vk != VK_RETURN.0
            && vk != VK_ESCAPE.0
        {
            return a.field.key(vk, ctrl, shift) != Typed::No;
        }
        // For the first operation that asks something.
        let Some(c) = self.cards.iter().find(|c| c.question.is_some()) else {
            return false;
        };
        let id = c.id;
        let is_clash = matches!(c.question.as_deref(), Some(Question::Clashes(_)));
        match vk {
            k if k == VK_ESCAPE.0 => self.act(Id(id, Part::Stop), cx),
            k if k == VK_RETURN.0 && self.locked() == Some(id) => {
                self.act(Id(id, Part::Unlock), cx);
            }
            k if k == VK_RETURN.0 && !is_clash => self.act(Id(id, Part::Yes), cx),
            // R, S and K.
            0x52 if is_clash => self.act(Id(id, Part::Choose(Choice::Replace)), cx),
            0x53 if is_clash => self.act(Id(id, Part::Choose(Choice::Skip)), cx),
            0x4B if is_clash => self.act(Id(id, Part::Choose(Choice::Both)), cx),
            _ => return false,
        }
        true
    }

    fn stops(&self, _id: Id) -> bool {
        true
    }

    /// The password's line takes the keys; it is always where they go while it is asked.
    fn tabbed(&mut self, id: Id, _cx: &Cx<'_>) -> bool {
        id.1 == Part::Field
    }

    fn message(&mut self, m: &Msg, cx: &Cx<'_>) -> Option<isize> {
        match m.id {
            UPDATE => self.update(cx),
            QUESTION => {
                self.update(cx);
                if let Some(w) = cx.win
                    && !self.cards.is_empty()
                    && !cfg!(test)
                    && crow_win32::monitor::test_area().is_ok_and(|a| a.is_none())
                {
                    w.show_and_activate();
                }
            }
            _ => return None,
        }
        Some(0)
    }

    /// Closing the window stops what is in it.
    fn close(&mut self, _cx: &Cx<'_>) -> bool {
        let busy = {
            let mut s = HUB.lock();
            if s.ops.is_empty() {
                s.window = None;
            }
            !s.ops.is_empty()
        };
        // Something may have begun since there was nothing more to show.
        let leaving = std::mem::take(&mut self.leaving);
        if busy && !leaving {
            HUB.stop(None);
        }
        !busy
    }
}

/// Shows the window until there is nothing more to show.
pub(super) fn run() -> crow_win32::Result<()> {
    let view = Transfers::new();
    let asks = {
        let s = HUB.lock();
        if s.ops.is_empty() {
            return Ok(());
        }
        s.ops.iter().any(|o| o.question.is_some())
    };
    let test_area = match crow_win32::monitor::test_area() {
        Ok(a) => a,
        Err(e) => return Err(crow_win32::Error::new(crow_win32::Error::empty().code(), e)),
    };
    let class = WindowClass::register_with(CLASS, true)?;
    let opts = WindowOptions {
        title: "Files".into(),
        kind: Default::default(),
        width_dips: W,
        height_dips: 300.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(Host::new(view)?))?;
    // Where the mouse is, without taking the focus from what the user does meanwhile;
    // questions do take it.
    let here = crow_win32::monitor::cursor()
        .and_then(|(x, y)| crow_win32::monitor::containing(x, y))
        .map(|m| m.work);
    match test_area.or(here) {
        // Tests don't show it.
        _ if cfg!(test) => {}
        Some(area) => window.show_inactive_in(area),
        None => window.show(),
    }
    if asks && test_area.is_none() && !cfg!(test) {
        window.win().show_and_activate();
    }
    crow_win32::msg::run_message_loop();
    drop(window);
    Ok(())
}

/// Draws the window with made-up operations: `progress`, `clash`, `trouble`, `delete`.
pub fn snapshot(path: &str, what: &str, files: &[PathBuf]) -> crow_win32::Result<()> {
    let mut v = Transfers::new();
    let file = |i: usize| {
        files
            .get(i)
            .cloned()
            .unwrap_or_else(|| r"C:\file.txt".into())
    };
    let item = |p: PathBuf, size, changed| Item {
        path: p,
        is_dir: false,
        size,
        changed,
    };
    let dest = file(0).parent().map(Path::to_path_buf);
    let card = |id, what, label: &str, question| Card {
        id,
        what,
        label: label.into(),
        dest: dest.clone(),
        progress: Progress {
            phase: Phase::Working,
            items: 3480,
            items_done: 1220,
            bytes: 8_000_000_000,
            bytes_done: 4_500_000_000,
            now: file(0),
        },
        speed: 412e6,
        samples: (0..70)
            .map(|i| Sample {
                at: i as f32 / 70.0 * 0.5625,
                speed: 4e8 + 1e8 * ((i as f64) / 5.0).sin() + (i % 7) as f64 * 1.2e7,
            })
            .collect(),
        paused: false,
        stopping: false,
        question: question_of(question),
    };
    fn question_of(q: Option<Question>) -> Option<Arc<Question>> {
        q.map(Arc::new)
    }
    v.cards = match what {
        "clash" => {
            let c = Clash {
                new: item(file(0), 2_400_000, 134_103_936_000_000_000),
                there: item(file(1), 1_900_000, 133_103_936_000_000_000),
            };
            let q = Question::Clashes(vec![c.clone(), c.clone(), c]);
            vec![card(1, What::Copy, "3 items", Some(q))]
        }
        "trouble" => {
            let q = Question::Trouble(Trouble {
                verb: "move",
                path: file(0),
                reason: String::new(),
                in_use: true,
                admin: true,
            });
            vec![card(1, What::Move, "3 items", Some(q))]
        }
        "password" => {
            let q = Question::Password(file(0), false);
            vec![card(1, What::Unpack, "Holiday.zip", Some(q))]
        }
        "delete" => {
            let name = crate::fileops::file_name(&file(0));
            let one = Question::Nuke(Why::Asked, vec![file(0)]);
            let all = Question::Nuke(Why::All, Vec::new());
            let space = Question::Space(3_400_000_000, file(0));
            vec![
                card(1, What::Delete, &name, Some(one)),
                card(2, What::Empty, "", Some(all)),
                card(3, What::Copy, "3 items", Some(space)),
            ]
        }
        _ => {
            let mut paused = card(2, What::Move, "Beach.jpg", None);
            paused.paused = true;
            let mut counting = card(3, What::Copy, "Music", None);
            counting.progress.phase = Phase::Counting;
            vec![card(1, What::Copy, "3,480 items", None), paused, counting]
        }
    };
    let r = crow_render::Renderer::new()?;
    let st = kit::Styles::new(&r)?;
    let cx = Cx {
        win: None,
        r: &r,
        st: &st,
        at: (0.0, 0.0),
        size: (W, 300.0),
    };
    // Twice: what the first one sets to work is there at the second.
    for _ in 0..2 {
        v.prepare(&cx);
        while let Ok(n) = v.rx.try_recv() {
            match n {
                News::Picture(p, b) => {
                    let image = b.and_then(|b| kit::picture(&r, b));
                    v.pictures.insert(p, image);
                }
                News::Users(id, _) => {
                    if let Some(a) = v.answering.get_mut(&id) {
                        a.users = Some(vec!["Adobe Photoshop 2026".into()]);
                    }
                }
            }
        }
    }
    let h = v.wanted_height();
    view::snapshot(path, (W, h), v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_in_words() {
        assert_eq!(time_left(1.0), "A moment");
        assert_eq!(time_left(41.0), "About 45 seconds");
        assert_eq!(time_left(61.0), "About 1 minute");
        assert_eq!(time_left(1800.0), "About 30 minutes");
        assert_eq!(time_left(3600.0), "About 1 hour");
        assert_eq!(time_left(8000.0), "About 2 hours 10 minutes");
        assert_eq!(size(245e6), "234 MB");
        assert_eq!(size(512.0), "512 bytes");
        assert_eq!(size(2.5e9), "2.3 GB");
    }

    #[test]
    fn the_second_of_two_clicks_is_no_answer() {
        let t = Instant::now();
        assert!(!is_again(None, 1, t));
        assert!(is_again(Some((1, t)), 1, t + TWICE / 2));
        assert!(!is_again(Some((1, t)), 2, t + TWICE / 2));
        assert!(!is_again(Some((1, t)), 1, t + TWICE));
        assert_eq!(
            nuked(Why::NoBin, &[r"C:\a\b.iso".into()], "3 items"),
            "\u{201C}b.iso\u{201D}"
        );
        assert_eq!(
            nuked(Why::Asked, &["$R1".into()], "b.iso"),
            "\u{201C}b.iso\u{201D}"
        );
        assert_eq!(
            nuked(Why::Asked, &["a".into(), "b".into()], "2 items"),
            "2 items"
        );
    }

    #[test]
    fn choices_for_one_and_for_all() {
        let file = |is_dir| Clash {
            new: Item::default(),
            there: Item {
                is_dir,
                ..Default::default()
            },
        };
        let list = [file(false), file(false), file(true), file(false)];
        let mut c = Vec::new();
        choose(&mut c, &list, Choice::Skip, false);
        assert_eq!(c, [Choice::Skip]);
        // A folder is in the way: that is asked about on its own.
        choose(&mut c, &list, Choice::Replace, true);
        assert_eq!(c.len(), 2);
        choose(&mut c, &list, Choice::Replace, false);
        assert_eq!(c.len(), 2);
        choose(&mut c, &list, Choice::Both, true);
        assert_eq!(c.len(), 4);
    }
}
