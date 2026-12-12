//! "Open with" (`--open-with [--always] <file>`): the programs that say they can open such a
//! file, those used for it before, and all others that are installed; or one that is looked
//! for. "Always" keeps the choice for what CrowShell opens (`crow_win32::handlers`); Windows'
//! own default is never changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Image, Rect};
use crow_theme::window::{CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, FAINT, MUTED, RED, TEXT};
use crow_ui::field::{Field, Typed};
use crow_ui::kit::{self, Cx, Kind as Look, Ui, button};
use crow_ui::view::{self, View};
use crow_win32::filesapp::{Pick, Picker};
use crow_win32::handlers::{self, Handler};
use crow_win32::msg::{VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_RETURN, VK_UP, WM_APP};
use crow_win32::shell::Bgra;
use crow_win32::{Msg, Win, defaults, files, openwith};

const CLASS: &str = "CrowShell.OpenWith";
const NEWS: u32 = WM_APP + 60;
const SIZE: (f32, f32) = (440.0, 620.0);
const M: f32 = 20.0;
const ROW: f32 = 46.0;
const HEAD: f32 = 34.0;
const ICON: f32 = 28.0;
/// Where the list begins, and how much is below it.
const TOP: f32 = 152.0;
const FOOT: f32 = 100.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Id {
    Search,
    Row(usize),
    Always,
    Forget,
    Browse,
    Open,
    Cancel,
}

enum News {
    /// The programs that say they can, and what Windows opens it with.
    Able(Vec<Handler>, Option<String>),
    Installed(Handler),
    Icon(String, Option<Bgra>),
    FileIcon(Option<Bgra>),
    /// One the user looked for.
    Found(Option<PathBuf>),
}

/// A line of the list.
enum Line {
    Head(&'static str),
    App(usize),
}

struct App {
    h: Handler,
    /// Says it can open this, or did before.
    able: bool,
    tag: &'static str,
}

struct OpenWith {
    file: PathBuf,
    /// ".txt"; empty for a file without one.
    assoc: String,
    /// The choice is for all such files, and nothing is opened.
    change: bool,
    apps: Vec<App>,
    icons: HashMap<String, Option<Image>>,
    icon: Option<Image>,
    /// What Windows opens it with.
    windows: Option<String>,
    /// What CrowShell does, when that was chosen.
    chosen: Option<String>,
    always: bool,
    search: Field,
    picked: Option<String>,
    lines: Vec<Line>,
    scroll: f32,
    note: Option<String>,
    win: Option<Win>,
    tx: Sender<News>,
    rx: Receiver<News>,
}

/// ".txt" of a file, or nothing.
pub fn assoc_of(p: &Path) -> String {
    p.extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

/// The program CrowShell opens such files with: the one chosen, or Windows' own.
pub fn app_for(assoc: &str) -> Option<String> {
    if let Some(id) = handlers::chosen(assoc) {
        let known = handlers::list(assoc).into_iter().find(|h| h.id == id);
        return Some(known.map_or_else(|| openwith::name_of(&id), |h| h.name));
    }
    defaults::default_app(assoc).map(|(name, _)| name)
}

impl OpenWith {
    fn new(file: PathBuf, change: bool) -> Self {
        let (tx, rx) = channel();
        let assoc = assoc_of(&file);
        Self {
            chosen: handlers::chosen(&assoc),
            change,
            always: change,
            apps: Vec::new(),
            icons: HashMap::new(),
            icon: None,
            windows: None,
            search: Field::default(),
            picked: None,
            lines: Vec::new(),
            scroll: 0.0,
            note: None,
            win: None,
            tx,
            rx,
            file,
            assoc,
        }
    }

    fn work(&self, f: impl FnOnce(&dyn Fn(News)) + Send + 'static) {
        let (tx, win) = (self.tx.clone(), self.win);
        let go = move || {
            f(&|n| {
                let _ = tx.send(n);
                if let Some(w) = win {
                    w.post(NEWS, 0, 0);
                }
            });
        };
        if win.is_none() {
            return go();
        }
        let spawned = std::thread::Builder::new()
            .name("open-with".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                go();
            });
        if let Err(e) = spawned {
            eprintln!("open with: {e}");
        }
    }

    fn load(&mut self, cx: &Cx<'_>) {
        let (assoc, file) = (self.assoc.clone(), self.file.clone());
        let (px, big) = (cx.px(ICON), cx.px(44.0));
        self.work(move |tell| {
            tell(News::FileIcon(files::icon(&file.to_string_lossy(), big)));
            let mut able = if assoc.is_empty() {
                Vec::new()
            } else {
                handlers::list(&assoc)
            };
            for id in openwith::recent(&assoc) {
                let known = able.iter().any(|h| h.id.eq_ignore_ascii_case(&id));
                if !known && Path::new(&id).is_file() {
                    let name = openwith::name_of(&id);
                    able.push(Handler {
                        id,
                        name,
                        app: None,
                    });
                }
            }
            let windows = defaults::default_app(&assoc).map(|(n, _)| n);
            // A Store app's icon is looked up by its app's id.
            let ids: Vec<_> = able.iter().map(|h| (h.id.clone(), h.icon_path())).collect();
            tell(News::Able(able, windows));
            for (id, at) in ids {
                tell(News::Icon(id, files::icon(&at, px)));
            }
            let mut all = Vec::new();
            let _ = openwith::installed(|h| {
                all.push((h.id.clone(), h.icon_path()));
                tell(News::Installed(h));
            });
            for (id, at) in all {
                tell(News::Icon(id, files::icon(&at, px)));
            }
        });
    }

    fn hear(&mut self, cx: &Cx<'_>) {
        while let Ok(n) = self.rx.try_recv() {
            match n {
                News::FileIcon(b) => self.icon = b.and_then(|b| kit::picture(cx.r, b)),
                News::Icon(id, b) => {
                    let image = b.and_then(|b| kit::picture(cx.r, b));
                    self.icons.insert(id, image);
                }
                News::Able(able, windows) => {
                    for h in able {
                        let tag = if self.chosen.as_ref() == Some(&h.id) {
                            "always"
                        } else if self.chosen.is_none() && windows.as_ref() == Some(&h.name) {
                            "default"
                        } else {
                            ""
                        };
                        self.add(h, true, tag);
                    }
                    self.windows = windows;
                }
                News::Installed(h) => self.add(h, false, ""),
                News::Found(Some(p)) => {
                    let id = p.to_string_lossy().into_owned();
                    let name = openwith::name_of(&id);
                    self.icons.insert(
                        id.clone(),
                        files::icon(&id, cx.px(ICON)).and_then(|b| kit::picture(cx.r, b)),
                    );
                    self.add(
                        Handler {
                            id: id.clone(),
                            name,
                            app: None,
                        },
                        true,
                        "",
                    );
                    self.search.set("");
                    self.picked = Some(id);
                    self.scroll = 0.0;
                }
                News::Found(None) => {}
            }
        }
        self.arrange();
    }

    fn add(&mut self, h: Handler, able: bool, tag: &'static str) {
        let same = |a: &App| a.h.id.eq_ignore_ascii_case(&h.id);
        // The same program by another path is one too many.
        let twin = |a: &App| !able && a.h.name.eq_ignore_ascii_case(&h.name);
        if self.apps.iter().any(|a| same(a) || twin(a)) {
            return;
        }
        if able && self.picked.is_none() {
            self.picked = Some(h.id.clone());
        }
        self.apps.push(App { h, able, tag });
    }

    /// What the list shows.
    fn arrange(&mut self) {
        let q = self.search.text.trim().to_lowercase();
        let fits = |a: &App| q.is_empty() || a.h.name.to_lowercase().contains(&q);
        let mut lines = Vec::new();
        for (able, head) in [(true, "For this file"), (false, "Other programs")] {
            let mut some: Vec<usize> = (0..self.apps.len())
                .filter(|&i| self.apps[i].able == able && fits(&self.apps[i]))
                .collect();
            if !able {
                some.sort_by_key(|&i| self.apps[i].h.name.to_lowercase());
            }
            if !some.is_empty() {
                lines.push(Line::Head(head));
                lines.extend(some.into_iter().map(Line::App));
            }
        }
        self.lines = lines;
    }

    fn shown(&self) -> impl Iterator<Item = usize> + '_ {
        self.lines.iter().filter_map(|l| match l {
            Line::App(i) => Some(*i),
            Line::Head(_) => None,
        })
    }

    fn step(&mut self, by: isize, cx: &Cx<'_>) {
        let all: Vec<usize> = self.shown().collect();
        if all.is_empty() {
            return;
        }
        let now = all
            .iter()
            .position(|&i| Some(&self.apps[i].h.id) == self.picked.as_ref());
        let next = match now {
            Some(k) => (k as isize + by).clamp(0, all.len() as isize - 1) as usize,
            None => 0,
        };
        self.picked = Some(self.apps[all[next]].h.id.clone());
        // Into view.
        let mut y = 0.0;
        for l in &self.lines {
            match l {
                Line::App(i) if *i == all[next] => break,
                Line::App(_) => y += ROW,
                Line::Head(_) => y += HEAD,
            }
        }
        let page = cx.size.1 - TOP - FOOT;
        self.scroll = self.scroll.clamp((y + ROW - page).max(0.0), y.max(0.0));
    }

    fn content(&self) -> f32 {
        let h = |l: &Line| match l {
            Line::App(_) => ROW,
            Line::Head(_) => HEAD,
        };
        self.lines.iter().map(h).sum::<f32>() + 8.0
    }

    fn open(&mut self, cx: &Cx<'_>) {
        let Some(id) = self.picked.clone() else {
            return;
        };
        if self.always
            && !self.assoc.is_empty()
            && let Err(e) = handlers::choose(&self.assoc, Some(&id))
        {
            self.note = Some(format!("Can't keep the choice: {e}"));
            return;
        }
        openwith::used(&self.assoc, &id);
        if !self.change
            && let Err(e) = open(&self.file, &id)
        {
            self.note = Some(format!("It didn't open: {}", e.message()));
            return;
        }
        if let Some(w) = cx.win {
            w.close();
        }
    }

    fn browse(&mut self, cx: &Cx<'_>) {
        let start = std::env::var_os("ProgramFiles").map(PathBuf::from);
        let p = Picker {
            what: Pick::File,
            title: "Choose a program".into(),
            start,
            filters: vec![("Programs".into(), "*.exe;*.com;*.bat;*.cmd".into())],
            ..Default::default()
        };
        if cx.win.is_some() {
            self.work(move |tell| {
                let found = crow_win32::filesapp::pick(&p).unwrap_or_default();
                tell(News::Found(found.into_iter().next()));
            });
        }
    }
}

/// Opens a file with the program (or packaged app) that has this id.
pub(crate) fn open(file: &Path, id: &str) -> crow_win32::Result<()> {
    let target = file.to_string_lossy();
    handlers::open(&target, id).or_else(|e| match Path::new(id).is_file() {
        true => crow_win32::shell::run(id, &format!("\"{target}\"")),
        false => Err(e),
    })
}

impl View for OpenWith {
    type Id = Id;

    fn start(&mut self, cx: &Cx<'_>) {
        self.win = cx.win;
        self.load(cx);
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_, Id>) {
        let (w, h) = ui.size();
        let right = w - M;
        ui.text(
            "Open with",
            &ui.st.small,
            Rect::new(M, 0.0, 200.0, 40.0),
            MUTED,
        );
        let pic = Rect::new(M, 50.0, 44.0, 44.0);
        match &self.icon {
            Some(i) => kit::fit(ui.c, i, pic),
            None => ui.glyph('\u{E7C3}', &ui.st.glyph_big, pic, MUTED),
        }
        let x = pic.right() + 14.0;
        let name = crate::fileops::file_name(&self.file);
        let head = match (self.change, self.assoc.as_str()) {
            (true, a) if !a.is_empty() => format!("What opens {a} files?"),
            _ => format!("What opens \u{201C}{name}\u{201D}?"),
        };
        ui.text(
            &head,
            &ui.st.heading,
            Rect::new(x, 50.0, right - x, 24.0),
            TEXT,
        );
        let now = match (&self.chosen, &self.windows) {
            (Some(id), _) => {
                let known = self.apps.iter().find(|a| &a.h.id == id);
                let n = known.map_or_else(|| openwith::name_of(id), |a| a.h.name.clone());
                format!("Now it is always {n}.  ")
            }
            (None, Some(n)) => format!("Now it is {n}."),
            (None, None) => "Nothing does so far.".into(),
        };
        let at = Rect::new(x, 74.0, right - x, 20.0);
        ui.text(&now, &ui.st.small, at, MUTED);
        if self.chosen.is_some() {
            let nx = x + ui.width(&now, &ui.st.small);
            ui.link(nx, 74.0, 20.0, "Leave it to Windows", Id::Forget);
        }
        let at = Rect::new(M, 108.0, right - M, 34.0);
        self.search
            .draw(ui, at, Id::Search, true, Some('\u{E721}'), "Search");

        let page = Rect::new(0.0, TOP, w, h - TOP - FOOT);
        self.scroll = self.scroll.clamp(0.0, (self.content() - page.h).max(0.0));
        let mut y = page.y + 4.0 - self.scroll;
        ui.clip(page, |ui| {
            for l in &self.lines {
                let i = match l {
                    Line::Head(t) => {
                        let at = Rect::new(M + 2.0, y + 8.0, right - M, 22.0);
                        ui.text(t, &ui.st.small, at, FAINT);
                        y += HEAD;
                        continue;
                    }
                    Line::App(i) => *i,
                };
                let a = &self.apps[i];
                let r = Rect::new(M - 6.0, y + 1.0, right - M + 12.0, ROW - 2.0);
                let id = Id::Row(i);
                if self.picked.as_ref() == Some(&a.h.id) {
                    ui.c.fill_round_rect(r, 10.0, SELECTED);
                } else if ui.hot(id) {
                    ui.c.fill_round_rect(r, 10.0, CARD_HOVER);
                }
                ui.hit(r, id);
                let pic = Rect::new(r.x + 10.0, r.y + (r.h - ICON) / 2.0, ICON, ICON);
                match self.icons.get(&a.h.id) {
                    Some(Some(img)) => kit::fit(ui.c, img, pic),
                    _ => ui.glyph('\u{E8A5}', &ui.st.glyph, pic, MUTED),
                }
                let tag_w = if a.tag.is_empty() { 0.0 } else { 70.0 };
                let tx = pic.right() + 12.0;
                let at = Rect::new(tx, r.y, r.right() - tx - tag_w - 12.0, r.h);
                ui.text(&a.h.name, &ui.st.body, at, TEXT);
                if !a.tag.is_empty() {
                    let at = Rect::new(r.right() - 82.0, r.y, 70.0, r.h);
                    ui.text(a.tag, &ui.st.small_r, at, ACCENT);
                }
                y += ROW;
            }
        });
        if self.lines.is_empty() {
            let t = match self.search.text.is_empty() {
                true => "Looking for programs…",
                false => "No program is called that.",
            };
            ui.text(t, &ui.st.body_c, page, MUTED);
        }
        ui.scrollbar(page, self.scroll, self.content());

        let y = h - FOOT + 10.0;
        if let Some(n) = &self.note {
            ui.text(n, &ui.st.small, Rect::new(M, y, right - M, 26.0), RED);
        } else if !self.assoc.is_empty() && !self.change {
            let t = format!("Always, for {} files opened from CrowShell", self.assoc);
            ui.check(M, y, &t, Some(self.always), true, Id::Always);
        } else if self.change {
            let t = "For files opened from CrowShell; Windows' own default stays.";
            ui.text(t, &ui.st.small, Rect::new(M, y, right - M, 26.0), FAINT);
        }
        let y = h - 48.0;
        let look = match self.picked {
            Some(_) => Look::Primary,
            None => Look::Off,
        };
        let open = if self.change { "Use it" } else { "Open" };
        ui.buttons_right(
            right,
            y,
            32.0,
            &[
                button(None, open, Id::Open, look),
                button(None, "Cancel", Id::Cancel, Look::Normal),
            ],
        );
        let b = button(Some('\u{E838}'), "Look for one…", Id::Browse, Look::Normal);
        ui.buttons_left(M, y, 32.0, &[b]);
    }

    fn press(&mut self, id: Option<Id>, double: bool, cx: &Cx<'_>) {
        match id {
            Some(Id::Search) => self.search.press(cx, double),
            Some(Id::Row(i)) => {
                self.picked = self.apps.get(i).map(|a| a.h.id.clone());
                if double {
                    self.open(cx);
                }
            }
            _ => {}
        }
    }

    fn click(&mut self, id: Id, cx: &Cx<'_>) {
        match id {
            Id::Search | Id::Row(_) => {}
            Id::Always => self.always = !self.always,
            Id::Forget => match handlers::choose(&self.assoc, None) {
                Ok(()) => {
                    self.chosen = None;
                    for a in &mut self.apps {
                        a.tag = match self.windows.as_ref() == Some(&a.h.name) {
                            true => "default",
                            false => "",
                        };
                    }
                }
                Err(e) => self.note = Some(format!("Can't change it: {e}")),
            },
            Id::Browse => self.browse(cx),
            Id::Open => self.open(cx),
            Id::Cancel => {
                if let Some(w) = cx.win {
                    w.close();
                }
            }
        }
    }

    fn wheel(&mut self, notches: f32, cx: &Cx<'_>) {
        self.scroll -= crow_win32::wheel::by(notches, ROW * 2.0, cx.size.1 - TOP - FOOT);
    }

    fn key(&mut self, vk: u16, ctrl: bool, shift: bool, cx: &Cx<'_>) -> bool {
        match vk {
            k if k == VK_ESCAPE.0 => {
                if let Some(w) = cx.win {
                    w.close();
                }
            }
            k if k == VK_RETURN.0 => self.open(cx),
            k if k == VK_DOWN.0 => self.step(1, cx),
            k if k == VK_UP.0 => self.step(-1, cx),
            k if k == VK_HOME.0 && ctrl => self.step(isize::MIN / 2, cx),
            k if k == VK_END.0 && ctrl => self.step(isize::MAX / 2, cx),
            _ => return self.typed(|f| f.key(vk, ctrl, shift)),
        }
        true
    }

    fn char(&mut self, c: char, cx: &Cx<'_>) {
        if c != '\r' && c != '\t' && c != '\u{1b}' {
            self.typed(|f| f.char(c, cx.win));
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

    /// The list is one place for Tab: the arrows go through it.
    fn stops(&self, id: Id) -> bool {
        !matches!(id, Id::Row(_))
    }

    fn tabbed(&mut self, id: Id, _cx: &Cx<'_>) -> bool {
        id == Id::Search
    }
}

impl OpenWith {
    /// Something was typed into the search.
    fn typed(&mut self, f: impl FnOnce(&mut Field) -> Typed) -> bool {
        let t = f(&mut self.search);
        if t == Typed::Changed {
            self.arrange();
            self.scroll = 0.0;
            let first = self.shown().next();
            self.picked = first.map(|i| self.apps[i].h.id.clone());
        }
        t != Typed::No
    }
}

fn parse(args: &[String]) -> Option<OpenWith> {
    let (change, file) = match args {
        [a, f, ..] if a == "--always" => (true, f),
        [f, ..] => (false, f),
        [] => return None,
    };
    let file = std::path::absolute(file).ok()?;
    Some(OpenWith::new(file, change))
}

/// `--open-with [--always] <file>`.
pub fn run(args: &[String]) -> crow_win32::Result<()> {
    let Some(v) = parse(args) else {
        eprintln!("usage: crowshell-files --open-with [--always] <file>");
        return Ok(());
    };
    view::run(CLASS, "Open with", SIZE, v)
}

/// `--snapshot-open-with out.png [--always] <file>`.
pub fn snapshot(args: &[String]) -> crow_win32::Result<()> {
    let Some((out, Some(mut v))) = args.split_first().map(|(o, rest)| (o, parse(rest))) else {
        eprintln!("usage: crowshell-files --snapshot-open-with out.png <file>");
        return Ok(());
    };
    let r = crow_render::Renderer::new()?;
    let st = kit::Styles::new(&r)?;
    let cx = Cx {
        win: None,
        r: &r,
        st: &st,
        at: (0.0, 0.0),
        size: SIZE,
    };
    v.load(&cx);
    v.hear(&cx);
    view::snapshot(out, SIZE, v)
}
