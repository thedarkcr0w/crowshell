//! Properties (`--properties <paths…>`): what Windows' property sheet says about files,
//! folders, drives and shortcuts, in CrowShell's style. One window for what was selected.
//!
//! General (name, type, the app that opens it, size counted on a worker, dates, attributes,
//! where it came from; for a drive, how full it is), Tools (of a drive), Shortcut ([`link`]), Security
//! ([`safety`]), Details and Checksums ([`sums`]), a folder's icon ([`custom`]). "More" opens
//! Windows' own sheet, for the pages programs add.

mod custom;
mod general;
mod link;
mod safety;
mod sums;

pub use general::folder_size;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Image, Rect};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, GREEN, MUTED, RED, TEXT};
use crow_ui::field::{Field, Typed};
use crow_ui::kit::{self, Cx, Kind as Look, Ui, button};
use crow_ui::view::{self, View};
use crow_win32::fileinfo;
use crow_win32::msg::{VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB, WM_APP};
use crow_win32::shell::Bgra;
use crow_win32::{Msg, Win, copying, files};

const CLASS: &str = "CrowShell.Properties";
/// Posted to the window when a worker has something.
const NEWS: u32 = WM_APP + 60;
const SIZE: (f32, f32) = (480.0, 668.0);
/// Margin left and right, and the width of what stands before a value.
const M: f32 = 22.0;
const LABEL_W: f32 = 108.0;
const ICON: f32 = 48.0;

/// What the window is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Thing {
    File,
    Folder,
    Drive,
    Several,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    General,
    Shortcut,
    Tools,
    Security,
    Details,
    Checksums,
    Customize,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::General => "General",
            Tab::Shortcut => "Shortcut",
            Tab::Tools => "Tools",
            Tab::Security => "Security",
            Tab::Details => "Details",
            Tab::Checksums => "Checksums",
            Tab::Customize => "Customize",
        }
    }
}

/// What a place in the window is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Id {
    Tab(usize),
    Ok,
    Cancel,
    Apply,
    More,
    Name,
    General(general::Id),
    Link(link::Id),
    Safety(safety::Id),
    Sums(sums::Id),
    Custom(custom::Id),
}

/// What workers report.
enum News {
    Icon(Option<Bgra>),
    Count(general::Count),
    /// The program that opens it.
    App(Option<String>),
    Details(Vec<fileinfo::Group>),
    Rules(Result<crow_win32::security::Security, String>),
    /// A rule was changed, or couldn't be.
    Ruled(Result<(), String>),
    /// Bytes that went into the checksums so far.
    Hashing(u64),
    Hashed(Result<Option<[String; 3]>, String>),
    /// The attributes were set, or some couldn't be.
    Applied(Result<(), String>),
    /// A file to take a folder's icon from was chosen, or none.
    IconFile(Option<String>),
    /// What a folder's `desktop.ini` says; how many icons a file has.
    Folder(Box<custom::Found>),
    Icons(String, u32),
}

/// Work on other threads, whose results come back to the window's.
struct Jobs {
    tx: Sender<News>,
    rx: Receiver<News>,
    win: Option<Win>,
    /// The window is gone: no need to go on.
    gone: Arc<AtomicBool>,
}

impl Jobs {
    fn new() -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            win: None,
            gone: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Runs `f` on a thread of its own, with COM; at once in a snapshot. What it passes on
    /// arrives in [`Props::hear`]; it ends early when that says false.
    fn run(&self, f: impl FnOnce(&dyn Fn(News) -> bool) + Send + 'static) {
        let (tx, win, gone) = (self.tx.clone(), self.win, self.gone.clone());
        let work = move || {
            f(&|n| {
                let heard = tx.send(n).is_ok() && !gone.load(Ordering::Relaxed);
                if let Some(w) = win {
                    w.post(NEWS, 0, 0);
                }
                heard
            });
        };
        if win.is_none() {
            return work();
        }
        let spawned = std::thread::Builder::new()
            .name("properties".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                work();
            });
        if let Err(e) = spawned {
            eprintln!("properties: {e}");
        }
    }
}

struct Props {
    items: Vec<PathBuf>,
    thing: Thing,
    tabs: Vec<Tab>,
    tab: usize,
    scroll: f32,
    /// How high the page is, and where it is, when it was last drawn.
    content: f32,
    page: Rect,
    focus: Option<Id>,
    name: Field,
    /// The name it has.
    named: String,
    icon: Option<Image>,
    general: general::General,
    link: Option<link::Link>,
    safety: safety::Safety,
    sums: sums::Sums,
    custom: custom::Custom,
    /// How many pixels an icon of 32 DIPs is.
    small_px: u32,
    jobs: Jobs,
    /// What happened, and whether that is bad.
    note: Option<(String, bool)>,
    /// Close when the changes are made.
    closing: bool,
}

/// The name of a file or folder as it is shown and changed.
fn name_of(p: &Path) -> String {
    crate::fileops::file_name(p)
}

fn title(items: &[PathBuf]) -> String {
    match items {
        [one] => format!("Properties of {}", name_of(one)),
        all => format!("Properties of {} items", all.len()),
    }
}

/// Which page a command line asks for (snapshots).
fn tab_named(tabs: &[Tab], name: &str) -> usize {
    let mut all = tabs.iter();
    all.position(|t| t.title().eq_ignore_ascii_case(name))
        .unwrap_or(0)
}

impl Props {
    fn new(items: Vec<PathBuf>) -> Self {
        let first = items.first().cloned().unwrap_or_default();
        let thing = match items.len() {
            0 | 1 if first.parent().is_none() => Thing::Drive,
            0 | 1 if first.is_dir() => Thing::Folder,
            0 | 1 => Thing::File,
            _ => Thing::Several,
        };
        let is_link = thing == Thing::File
            && first
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        let link = is_link
            .then(|| link::Link::read(&first))
            .and_then(Result::ok);
        let mut tabs: Vec<Tab> = match thing {
            Thing::Several => vec![Tab::General],
            Thing::Drive => vec![Tab::General, Tab::Security],
            Thing::Folder => vec![Tab::General, Tab::Security, Tab::Customize],
            Thing::File if link.is_some() => {
                vec![Tab::Shortcut, Tab::General, Tab::Security, Tab::Details]
            }
            Thing::File => vec![Tab::General, Tab::Security, Tab::Details, Tab::Checksums],
        };
        let general = general::General::read(&items, thing);
        if general.has_tools() {
            tabs.insert(1, Tab::Tools);
        }
        let named = match thing {
            Thing::Several => String::new(),
            Thing::Drive => general.label().to_string(),
            _ => name_of(&first),
        };
        Self {
            thing,
            tabs,
            tab: 0,
            scroll: 0.0,
            content: 0.0,
            page: Rect::default(),
            focus: None,
            name: Field::with(&named),
            named,
            icon: None,
            general,
            link,
            safety: Default::default(),
            sums: Default::default(),
            custom: Default::default(),
            small_px: 32,
            jobs: Jobs::new(),
            note: None,
            closing: false,
            items,
        }
    }

    fn first(&self) -> &Path {
        self.items
            .first()
            .map(PathBuf::as_path)
            .unwrap_or(Path::new(""))
    }

    /// Starts the workers the page shown needs.
    fn load(&mut self, icon_px: u32) {
        if self.icon.is_none() {
            self.load_icon(icon_px);
            self.general.start(&self.jobs, &self.items);
        }
    }

    fn load_icon(&self, icon_px: u32) {
        let path = self.first().to_string_lossy().into_owned();
        self.jobs.run(move |tell| {
            tell(News::Icon(files::icon(&path, icon_px)));
        });
    }

    /// A page is shown for the first time.
    fn show_tab(&mut self, i: usize) {
        self.tab = i;
        self.scroll = 0.0;
        self.focus = None;
        let path = self.first().to_path_buf();
        match self.tabs[i] {
            Tab::Security => self.safety.start(&self.jobs, &path),
            Tab::Details => self.sums.start(&self.jobs, &path),
            Tab::Customize => self.custom.start(&self.jobs, &path, self.small_px),
            _ => {}
        }
    }

    /// What the workers said.
    fn hear(&mut self, cx: &Cx<'_>) {
        while let Ok(n) = self.jobs.rx.try_recv() {
            match n {
                News::Icon(b) => self.icon = b.and_then(|b| kit::picture(cx.r, b)),
                News::Count(c) => self.general.count = c,
                News::App(a) => self.general.app = a,
                News::Details(d) => self.sums.details = Some(d),
                News::Rules(r) => self.safety.rules = Some(r),
                News::Ruled(r) => {
                    self.safety.busy = false;
                    self.safety.rules = None;
                    let path = self.first().to_path_buf();
                    self.safety.start(&self.jobs, &path);
                    self.note = Some(match r {
                        Ok(()) => ("The rules were changed".into(), false),
                        Err(e) => (e, true),
                    });
                }
                News::IconFile(f) => self.custom.chose_file(&self.jobs, f),
                News::Folder(f) => self.custom.found(*f),
                News::Icons(source, n) => self.custom.counted(source, n),
                News::Hashing(n) => self.sums.hashing(n),
                News::Hashed(r) => {
                    if let Err(e) = &r {
                        self.note = Some((e.clone(), true));
                    }
                    self.sums.hashed(r);
                }
                News::Applied(r) => {
                    self.general.applied(&self.items, self.thing);
                    match r {
                        Ok(()) if self.closing => {
                            if let Some(w) = cx.win {
                                w.close();
                            }
                        }
                        Ok(()) => self.note = Some(("Changed".into(), false)),
                        Err(e) => {
                            self.note = Some((e, true));
                            self.closing = false;
                        }
                    }
                }
            }
        }
    }

    fn renamed(&self) -> bool {
        self.name.text.trim() != self.named && self.can_rename()
    }

    fn can_rename(&self) -> bool {
        self.thing != Thing::Several
    }

    fn dirty(&self) -> bool {
        self.renamed()
            || self.general.dirty()
            || self.link.as_ref().is_some_and(link::Link::dirty)
            || self.custom.dirty()
    }

    fn rename(&mut self) -> Result<(), String> {
        let name = self.name.text.trim().to_string();
        let from = self.first().to_path_buf();
        if self.thing == Thing::Drive {
            let root = from.to_string_lossy().into_owned();
            return fileinfo::set_label(&root, &name)
                .map(|()| self.named = name)
                .map_err(|e| failed("Can't name the drive", &e));
        }
        if let Some(why) = crate::fileops::bad_name(&name) {
            return Err(why.into());
        }
        let name = name.trim_end_matches([' ', '.']).to_string();
        let to = from.with_file_name(&name);
        crate::fileops::rename(&from, &to).map_err(|e| match copying::exists(&e) {
            true => format!("\u{201C}{name}\u{201D} already exists in this folder"),
            false => failed("Can't rename it", &e),
        })?;
        self.named = name;
        self.items[0] = to.clone();
        if let Some(l) = &mut self.link {
            l.path = to;
        }
        Ok(())
    }

    /// Makes the changes; `close` the window afterwards.
    fn apply(&mut self, close: bool, cx: &Cx<'_>) {
        let mut go = || -> Result<(), String> {
            if let Some(l) = self.link.as_mut().filter(|l| l.dirty()) {
                l.save()?;
            }
            if self.custom.dirty() {
                let folder = self.first().to_path_buf();
                self.custom.save(&folder)?;
                self.load_icon(cx.px(ICON));
            }
            if self.renamed() {
                self.rename()?;
            }
            Ok(())
        };
        self.note = match go() {
            Ok(()) => None,
            Err(e) => Some((e, true)),
        };
        if self.note.is_some() {
            return;
        }
        self.closing = close;
        if self.general.dirty() {
            self.general.apply(&self.jobs, &self.items);
        } else if close && let Some(w) = cx.win {
            w.close();
        }
    }

    fn open_windows_own(&mut self, cx: &Cx<'_>) {
        if let Some(w) = cx.win
            && !files::properties(w, &self.first().to_string_lossy())
        {
            self.note = Some(("Windows has nothing more on this".into(), true));
        }
    }

    /// The text field with the keyboard focus.
    fn field(&mut self) -> Option<&mut Field> {
        match self.focus? {
            Id::Name => Some(&mut self.name),
            Id::Link(i) => self.link.as_mut()?.field(i),
            Id::Safety(safety::Id::Add) => Some(&mut self.safety.add),
            Id::Sums(sums::Id::Compare) => Some(&mut self.sums.compare),
            _ => None,
        }
    }

    /// The fields of the page shown, in their order.
    fn fields(&self) -> Vec<Id> {
        let mut v = Vec::new();
        if self.can_rename() {
            v.push(Id::Name);
        }
        match self.tabs[self.tab] {
            Tab::Shortcut => {
                let fields = self.link.iter().flat_map(|l| l.fields());
                v.extend(fields.map(|f| Id::Link(*f)));
            }
            Tab::Security => v.push(Id::Safety(safety::Id::Add)),
            Tab::Checksums => v.push(Id::Sums(sums::Id::Compare)),
            _ => {}
        }
        v
    }

    fn is_field(&self, id: Id) -> bool {
        self.fields().contains(&id)
    }

    fn draw_head(&mut self, ui: &mut Ui<'_, '_, Id>) {
        let (w, _) = ui.size();
        let what = match self.thing {
            Thing::Several => format!("{} items", self.items.len()),
            _ if self.named.is_empty() => self.first().display().to_string(),
            _ => self.named.clone(),
        };
        let at = Rect::new(M, 0.0, w - M - 150.0, 40.0);
        ui.text(&title(&self.items), &ui.st.small, at, MUTED);
        let pic = Rect::new(M, 52.0, ICON, ICON);
        match &self.icon {
            Some(i) => kit::fit(ui.c, i, pic),
            None => ui.glyph('\u{E7C3}', &ui.st.glyph_big, pic, MUTED),
        }
        let x = M + ICON + 14.0;
        let right = w - M;
        if self.can_rename() {
            let at = Rect::new(x, 50.0, right - x, 32.0);
            let hint = if self.thing == Thing::Drive {
                "No name"
            } else {
                ""
            };
            let focused = self.focus == Some(Id::Name);
            self.name.draw(ui, at, Id::Name, focused, None, hint);
        } else {
            let at = Rect::new(x, 50.0, right - x, 32.0);
            ui.text(&what, &ui.st.heading, at, TEXT);
        }
        let at = Rect::new(x + 2.0, 84.0, right - x, 20.0);
        ui.text(&self.general.kind, &ui.st.small, at, MUTED);
    }

    fn draw_tabs(&self, ui: &mut Ui<'_, '_, Id>) {
        let (w, _) = ui.size();
        let mut x = M - 6.0;
        let y = 114.0;
        for (i, t) in self.tabs.iter().enumerate() {
            let on = i == self.tab;
            let tw = ui.width(t.title(), &ui.st.button).ceil() + 24.0;
            let r = Rect::new(x, y, tw, 30.0);
            if on {
                ui.c.fill_round_rect(r, 8.0, CARD_HOVER);
                let line = Rect::new(r.x + 12.0, r.bottom() - 3.0, r.w - 24.0, 2.0);
                ui.c.fill_round_rect(line, 1.0, ACCENT);
            } else if ui.hot(Id::Tab(i)) {
                ui.c.fill_round_rect(r, 8.0, CARD);
            }
            ui.text(t.title(), &ui.st.button, r, if on { TEXT } else { MUTED });
            ui.hit(r, Id::Tab(i));
            x += tw + 4.0;
        }
        ui.c.fill_rect(Rect::new(M, y + 37.0, w - 2.0 * M, 1.0), BORDER);
    }

    fn draw_foot(&self, ui: &mut Ui<'_, '_, Id>) {
        let (w, h) = ui.size();
        let y = h - 48.0;
        if let Some((note, bad)) = &self.note {
            let color = if *bad { RED } else { GREEN };
            let at = Rect::new(M, y - 28.0, w - 2.0 * M, 20.0);
            ui.text(note, &ui.st.small, at, color);
        }
        let dirty = self.dirty();
        let on = |yes: bool, look: Look| if yes { look } else { Look::Off };
        ui.buttons_right(
            w - M,
            y,
            32.0,
            &[
                button(None, "OK", Id::Ok, Look::Primary),
                button(None, "Cancel", Id::Cancel, Look::Normal),
                button(None, "Apply", Id::Apply, on(dirty, Look::Normal)),
            ],
        );
        if self.thing != Thing::Several {
            let b = button(None, "Windows' own…", Id::More, Look::Quiet);
            ui.buttons_left(M - 12.0, y, 32.0, &[b]);
        }
    }
}

/// Why something failed, with a word about administrator rights when those are missing.
fn failed(what: &str, e: &crow_win32::Error) -> String {
    if crow_win32::elevation::denied(e) && !crow_win32::elevation::elevated() {
        format!("{what}: that needs administrator rights")
    } else {
        format!("{what}: {}", e.message().trim_end_matches(['.', ' ']))
    }
}

/// A line of a page: what it is, then the value, wrapped. Returns how high it is.
fn fact<I: Copy + PartialEq>(
    ui: &mut Ui<'_, '_, I>,
    y: f32,
    label: &str,
    value: &str,
    right: f32,
) -> f32 {
    let x = M + LABEL_W;
    let st = ui.st;
    let at = Rect::new(M, y, LABEL_W - 8.0, 40.0);
    ui.wrapped(label, &st.wrap, at, MUTED);
    let at = Rect::new(x, y, right - x, 400.0);
    ui.wrapped(value, &st.wrap, at, TEXT).max(17.0) + 11.0
}

/// A line between the parts of a page.
fn rule<I: Copy + PartialEq>(ui: &mut Ui<'_, '_, I>, y: f32) {
    let (w, _) = ui.size();
    let at = Rect::new(M, y, w - 2.0 * M, 1.0);
    ui.c.fill_rect(at, BORDER);
}

/// "1.21 MB (1,269,760 bytes)". (Pure; unit tested.)
fn bytes_text(n: u64) -> String {
    let plain = format!("{} bytes", crate::listing::group(n));
    if n < 1024 {
        return plain;
    }
    let units = ["KB", "MB", "GB", "TB", "PB"];
    let mut v = n as f64 / 1024.0;
    let mut i = 0;
    while v >= 1000.0 && i + 1 < units.len() {
        v /= 1024.0;
        i += 1;
    }
    let digits = match v {
        v if v >= 100.0 => 0,
        v if v >= 10.0 => 1,
        _ => 2,
    };
    format!("{v:.digits$} {} ({plain})", units[i])
}

impl View for Props {
    type Id = Id;

    fn start(&mut self, cx: &Cx<'_>) {
        self.jobs.win = cx.win;
        self.small_px = cx.px(32.0);
        self.load(cx.px(ICON));
        self.sums.offer(cx);
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_, Id>) {
        let (w, h) = ui.size();
        self.page = Rect::new(0.0, 152.0, w, h - 152.0 - 78.0);
        let page = self.page;
        self.scroll = self.scroll.clamp(0.0, (self.content - page.h).max(0.0));
        let top = page.y + 14.0 - self.scroll;
        let mut end = top;
        ui.clip(page, |ui| {
            end = match self.tabs[self.tab] {
                Tab::General => self.draw_general(ui, top),
                Tab::Shortcut => self.draw_link(ui, top),
                Tab::Tools => self.draw_tools(ui, top),
                Tab::Security => self.draw_safety(ui, top),
                Tab::Details => self.draw_details(ui, top),
                Tab::Checksums => self.draw_sums(ui, top),
                Tab::Customize => self.draw_custom(ui, top),
            };
        });
        self.content = end - top + 24.0;
        ui.scrollbar(page, self.scroll, self.content);
        self.draw_head(ui);
        self.draw_tabs(ui);
        self.draw_foot(ui);
    }

    fn press(&mut self, id: Option<Id>, double: bool, cx: &Cx<'_>) {
        self.focus = id.filter(|id| self.is_field(*id));
        if let Some(f) = self.field() {
            f.press(cx, double);
        }
    }

    fn drag(&mut self, cx: &Cx<'_>) {
        if let Some(f) = self.field() {
            f.click(cx, true);
        }
    }

    fn click(&mut self, id: Id, cx: &Cx<'_>) {
        match id {
            Id::Tab(i) => self.show_tab(i),
            Id::Ok => self.apply(true, cx),
            Id::Apply => self.apply(false, cx),
            Id::Cancel => {
                if let Some(w) = cx.win {
                    w.close();
                }
            }
            Id::More => self.open_windows_own(cx),
            Id::Name => {}
            Id::General(i) => self.click_general(i, cx),
            Id::Link(i) => self.click_link(i, cx),
            Id::Safety(i) => self.click_safety(i),
            Id::Sums(i) => self.click_sums(i, cx),
            Id::Custom(i) => self.click_custom(i),
        }
    }

    fn wheel(&mut self, notches: f32, _cx: &Cx<'_>) {
        self.scroll -= crow_win32::wheel::by(notches, 60.0, self.page.h);
    }

    fn key(&mut self, vk: u16, ctrl: bool, shift: bool, cx: &Cx<'_>) -> bool {
        if let Some(Id::Link(link::Id::Key)) = self.focus
            && self.key_link(vk)
        {
            return true;
        }
        match vk {
            k if k == VK_ESCAPE.0 => {
                if let Some(w) = cx.win {
                    w.close();
                }
            }
            k if k == VK_RETURN.0 => match self.focus {
                Some(Id::Safety(safety::Id::Add)) => self.click_safety(safety::Id::AddNow),
                _ => self.apply(true, cx),
            },
            k if k == VK_TAB.0 && ctrl => {
                let n = self.tabs.len();
                let i = if shift {
                    self.tab + n - 1
                } else {
                    self.tab + 1
                };
                self.show_tab(i % n);
            }
            k if k == VK_TAB.0 => {
                let all = self.fields();
                let n = all.len().max(1);
                let now = all.iter().position(|f| Some(*f) == self.focus);
                let next = match (now, shift) {
                    (None, _) => 0,
                    (Some(i), false) => (i + 1) % n,
                    (Some(i), true) => (i + n - 1) % n,
                };
                self.focus = all.get(next).copied();
                if let Some(f) = self.field() {
                    f.select_all();
                }
            }
            _ => {
                let typed = self.field().map(|f| f.key(vk, ctrl, shift));
                return typed.is_some_and(|t| t != Typed::No);
            }
        }
        true
    }

    fn char(&mut self, c: char, cx: &Cx<'_>) {
        if c == '\t' || c == '\r' || self.focus == Some(Id::Link(link::Id::Key)) {
            return;
        }
        if let Some(f) = self.field() {
            f.char(c, cx.win);
        }
    }

    fn message(&mut self, m: &Msg, cx: &Cx<'_>) -> Option<isize> {
        if m.id != NEWS {
            return None;
        }
        self.hear(cx);
        if let Some(w) = cx.win {
            w.invalidate();
        }
        Some(0)
    }

    fn stops(&self, id: Id) -> bool {
        !Self::passed_by(id)
    }

    fn tabbed(&mut self, id: Id, _cx: &Cx<'_>) -> bool {
        // A line of text takes the keys, with what is in it chosen, as in Windows.
        self.focus = Some(id).filter(|id| self.is_field(*id));
        if let Some(f) = self.field() {
            f.select_all();
        }
        self.focus.is_some()
    }

    /// The keyboard is at the name (or else at what comes first), its text chosen, as in
    /// Windows' Properties.
    fn starts_keyed(&self) -> bool {
        true
    }
}

impl Props {
    /// What Tab passes by: the pictures to choose from and facts to copy, of which there
    /// are many.
    fn passed_by(id: Id) -> bool {
        matches!(
            id,
            Id::Link(link::Id::Icon(_))
                | Id::Custom(custom::Id::Icon(_))
                | Id::Sums(sums::Id::Fact(..))
        )
    }
}

impl Drop for Props {
    fn drop(&mut self) {
        self.jobs.gone.store(true, Ordering::Relaxed);
    }
}

/// Absolute paths, without a slash at the end (but for a drive's).
fn tidy(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths
        .into_iter()
        .filter_map(|p| {
            let p = std::path::absolute(p).ok()?;
            let s = p.to_string_lossy();
            let t = s.trim_end_matches('\\');
            Some(match t.len() {
                2 => PathBuf::from(format!("{t}\\")),
                _ => PathBuf::from(t),
            })
        })
        .filter(|p| std::fs::symlink_metadata(p).is_ok() || p.parent().is_none())
        .collect()
}

/// `--properties <paths…>`.
pub fn run(args: &[String]) -> crow_win32::Result<()> {
    let items = tidy(crow_win32::filesapp::paths_of(args));
    if items.is_empty() {
        eprintln!("usage: crowshell-files --properties <path>...");
        return Ok(());
    }
    view::run(CLASS, &title(&items), SIZE, Props::new(items))
}

/// Shows the properties of files (in a window of its own process).
pub fn open(paths: &[PathBuf]) -> Result<(), String> {
    crow_win32::filesapp::properties(paths).map_err(|e| format!("Can't show the properties: {e}"))
}

/// `--snapshot-properties out.png <page> <paths…>`.
pub fn snapshot(args: &[String]) -> crow_win32::Result<()> {
    let [out, page, paths @ ..] = args else {
        eprintln!("usage: crowshell-files --snapshot-properties out.png <page> <path>...");
        return Ok(());
    };
    let mut p = Props::new(tidy(paths.iter().map(PathBuf::from).collect()));
    let r = crow_render::Renderer::new()?;
    let st = kit::Styles::new(&r)?;
    let cx = Cx {
        win: None,
        r: &r,
        st: &st,
        at: (0.0, 0.0),
        size: SIZE,
    };
    p.small_px = cx.px(32.0);
    p.load(cx.px(ICON));
    p.show_tab(tab_named(&p.tabs, page));
    p.hear(&cx);
    p.demo(&cx);
    p.hear(&cx);
    view::snapshot(out, SIZE, p)
}

impl Props {
    /// Something to look at in a snapshot.
    fn demo(&mut self, cx: &Cx<'_>) {
        match self.tabs[self.tab] {
            Tab::Checksums => self.click_sums(sums::Id::Work, cx),
            Tab::Security => self.demo_safety(),
            Tab::Shortcut => self.focus = Some(Id::Link(link::Id::Dir)),
            _ => {}
        }
    }
}

/// Whether Shift, Ctrl and Alt are down.
fn held() -> (bool, bool, bool) {
    use crow_win32::msg::{VK_MENU, key_down};
    (key_down(VK_SHIFT), key_down(VK_CONTROL), key_down(VK_MENU))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_in_full() {
        assert_eq!(bytes_text(512), "512 bytes");
        assert_eq!(bytes_text(1536), "1.50 KB (1,536 bytes)");
        assert_eq!(bytes_text(1_269_760), "1.21 MB (1,269,760 bytes)");
        assert_eq!(bytes_text(1_073_741_824), "1.00 GB (1,073,741,824 bytes)");
    }

    #[test]
    fn paths_are_tidied() {
        assert_eq!(tidy(vec!["C:\\".into()]), [PathBuf::from("C:\\")]);
        assert_eq!(
            tidy(vec![r"C:\Windows\".into()]),
            [PathBuf::from(r"C:\Windows")]
        );
        assert!(tidy(vec![r"C:\no such thing at all".into()]).is_empty());
    }
}
