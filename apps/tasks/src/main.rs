//! CrowShell Tasks: what is running and how loaded the system is (spec §7, Task Manager
//! replacement, standalone for now).
//!
//! Laid out as Windows 11's Task Manager: the title bar holds the search box, a navigation
//! rail on the left (collapsible with the hamburger) switches pages, each page has a title and
//! a command bar. Pages:
//!
//! - **Processes**: apps, background processes and Windows processes, grouped by program;
//!   apps with several processes expand. Column headers show the totals; CPU, memory, disk and
//!   GPU cells are shaded by load. Status shows "Not responding" and Efficiency mode.
//! - **Performance**: CPU, memory, disks, network and GPU, each with a minute of history and
//!   its figures; the CPU graph can show every logical processor. NVIDIA GPUs add temperature,
//!   power, fan and clocks (NVML).
//! - **Sensors**: every sensor of the PC by device, with the lowest, highest and average
//!   (`sensors`), and latency and speed measured when asked (`sensors::latency`).
//! - **App history**: CPU time and disk totals per program since its processes started.
//!   Windows' own app history database has no public API, so it is not read.
//! - **Startup apps**: the Run keys and Startup folders (read-only; turning entries on or off
//!   is Windows Settings' job, its on/off state is stored in an undocumented format).
//! - **Users**: processes grouped by the account they run as.
//! - **Details**: one row per process, flat or as the process tree, with PID, user name,
//!   threads, handles and description.
//! - **Services**: every Win32 service (read-only).
//! - **Settings**: the start page and the update speed (`tasks.*` in settings.ini).
//!
//! Selecting a process opens a detail pane (priority, file location, End process tree), more
//! than Task Manager shows. Run new task opens a small flyout: Enter runs a program, folder,
//! document or address, Ctrl+Enter runs it as administrator (Windows' own UAC prompt). End task
//! needs a second click within 4 seconds. Processes that refuse a limited query show "denied",
//! never zero.
//!
//! Sampling runs at the chosen speed only while the window is visible: minimized or closed,
//! the app costs nothing (spec §2: on-demand tools, zero idle cost when closed).
//!
//! ```text
//! crowshell-tasks                    # open the window
//! crowshell-tasks --snapshot out.png # render the window offscreen to a PNG and exit
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
extern crate crow_win32;

mod away;
mod chrome;
mod columns;
mod list;
mod order;
mod pane_tabs;
mod perf_details;
mod perf_page;
mod sampler;
mod sensors;
mod settings_page;
mod sysviews;
mod view;

use std::collections::{HashMap, HashSet};
use std::process::ExitCode;
use std::time::Instant;

use crow_render::{
    Align, Backend, Canvas, Color, Frame, Image, Rect, Renderer, Surface, TextStyle,
};
use crow_theme::window::BASE_OPAQUE;
use crow_theme::{FONT, FONT_DISPLAY, FONT_ICONS};
use crow_ui::stops;
use crow_win32::dwm;
use crow_win32::msg::{self, *};
use crow_win32::{Hwnd, Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, console, dpi};

use crow_win32::procs;
use crow_win32::taskmanager;

use away::Away;
use sampler::Sampler;
use view::{Item, Line, Page, Sort};

const CLASS: &str = "CrowShell.Tasks";
/// The registered message that Tasks was started again, with a page and what it shows of.
const SHOW: &str = "CrowShell.Tasks.Show";
/// As many rows as there are.
const ALL: isize = 1 << 30;
const MENU_CLASS: &str = "CrowShell.Tasks.Menu";
const TIMER_SAMPLE: usize = 1;
const TIMER_DISARM: usize = 2;
/// The performance counters were read.
const MSG_METER: u32 = WM_APP + 1;
/// A service was started, stopped or changed, or not.
const MSG_SERVICE: u32 = WM_APP + 2;
/// Something came late ([`Late`]).
const MSG_LATE: u32 = WM_APP + 3;

// Layout, DIPs.
/// Title bar: app name, search box, caption buttons.
const TITLE_H: f32 = 48.0;
const CAP_W: f32 = 46.0;
const CAP_H: f32 = 36.0;
const NAV_OPEN: f32 = 220.0;
const NAV_CLOSED: f32 = 56.0;
const NAV_ITEM_H: f32 = 40.0;
/// Page title and command bar.
const HEAD_H: f32 = 64.0;
const PAD: f32 = 20.0;
/// Two-line column headers (total above the name).
const COLS_H: f32 = 50.0;
const ROW_H: f32 = 32.0;
const FOOT_H: f32 = 30.0;
/// Detail pane width, when a process or app is selected.
const PANE_W: f32 = 320.0;
/// The window is no smaller.
const LEAST: (f32, f32) = (760.0, 540.0);
/// In a window narrower than this, the navigation is closed at first.
const NARROW: f32 = 1072.0;
/// The list has at least so much beside the pane, or the pane doesn't show.
const LIST_MIN: f32 = 480.0;
const NAME_MIN: f32 = 220.0;
const ICON: f32 = 16.0;
const SNAPSHOT_SIZE: (f32, f32) = (1280.0, 800.0);

/// A command bar button.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cmd {
    Run,
    EndTask,
    Efficiency,
    Tree,
    Logical,
    Clocks,
    Copy,
    StartupSettings,
    OpenServices,
    Sensors(sensors::Cmd),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Minimize,
    Maximize,
    CloseWindow,
    Search,
    ClearSearch,
    Hamburger,
    Nav(Page),
    Cmd(Cmd),
    Column(Sort),
    Row(usize),
    Chevron(usize),
    OpenLocation,
    EndTree,
    Priority(procs::Priority),
    /// Services or Startup table.
    Table(crow_ui::table::Hit),
    Device(perf_page::Device),
    Setting(settings_page::Choice),
    Sensors(sensors::Hit),
    PaneTab(pane_tabs::Tab),
    /// The Run new task flyout.
    RunField,
    RunGo,
    RunAdmin,
}

struct Styles {
    app_title: TextStyle,
    search: TextStyle,
    glyph: TextStyle,
    glyph_small: TextStyle,
    glyph_nav: TextStyle,
    nav: TextStyle,
    page_title: TextStyle,
    command: TextStyle,
    col: TextStyle,
    col_r: TextStyle,
    total: TextStyle,
    section: TextStyle,
    cell: TextStyle,
    cell_r: TextStyle,
    small: TextStyle,
    small_r: TextStyle,
    footer: TextStyle,
    pane_title: TextStyle,
    button: TextStyle,
    small_button: TextStyle,
    big_title: TextStyle,
    device_name: TextStyle,
    stat_value: TextStyle,
    stat_small: TextStyle,
    device_title: TextStyle,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

struct Model {
    renderer: Renderer,
    st: Styles,
    sampler: Sampler,
    /// Icons by lowercase executable path.
    icons: HashMap<String, Option<Image>>,
    icon_px: u32,
    query: String,
    page: Page,
    sort: Sort,
    descending: bool,
    lines: Vec<Line>,
    /// Expanded app and user groups, by item key.
    expanded: HashSet<String>,
    /// Selected item key (stays selected across samples).
    selected: Option<String>,
    hover: Option<Hit>,
    scroll: f32,
    end_armed: Option<String>,
    /// When it was.
    end_at: Instant,
    /// Whether the armed end is for the whole process tree.
    end_tree: bool,
    tree: bool,
    nav_open: bool,
    /// The same of a window with little room.
    nav_open_narrow: bool,
    /// What Enter would click, and where it is, once Tab was pressed.
    spot: Option<(Hit, Rect)>,
    /// Owner of the selected process, read when the selection changes.
    selected_user: Option<(u32, Option<String>)>,
    status: Option<String>,
    /// "Run new task": the command being typed in the flyout.
    run: Option<String>,
    opaque: bool,
    maximized: bool,
    perf: perf_page::PerfState,
    meter: Option<perf_page::Meter>,
    services: Option<sysviews::ServicesView>,
    startup: Option<sysviews::StartupView>,
    settings: crow_config::Settings,
    sensors: sensors::State,
    extras: columns::State,
    pane: pane_tabs::State,
    /// The window, once there is one: workers post to it.
    win: Option<Win>,
    away: Away<Late>,
}

/// What comes when it comes ([`away`]).
enum Late {
    /// The icon of a file, by its key in [`Model::icons`], and how wide it is drawn.
    Icon(String, Option<crow_win32::shell::Bgra>, f32),
    /// What there is to know of a startup program.
    Program(String, sysviews::About),
    /// What came of a new task.
    Started(String),
}

impl Model {
    fn new() -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            app_title: r.text_style(FONT, 12.0, N, Align::Leading)?,
            search: r.text_style(FONT, 13.0, N, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 14.0, N, Align::Center)?,
            glyph_small: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
            glyph_nav: r.text_style(FONT_ICONS, 16.0, N, Align::Center)?,
            nav: r.text_style(FONT, 13.0, N, Align::Leading)?,
            page_title: r.text_style(FONT_DISPLAY, 20.0, S, Align::Leading)?,
            command: r.text_style(FONT, 13.0, N, Align::Leading)?,
            col: r.text_style(FONT, 12.0, N, Align::Leading)?,
            col_r: r.text_style(FONT, 12.0, N, Align::Trailing)?,
            total: r.text_style(FONT, 14.0, S, Align::Trailing)?,
            section: r.text_style(FONT, 13.0, S, Align::Leading)?,
            cell: r.text_style(FONT, 13.0, N, Align::Leading)?,
            cell_r: r.text_style(FONT, 13.0, N, Align::Trailing)?,
            small: r.text_style(FONT, 12.0, N, Align::Leading)?,
            small_r: r.text_style(FONT, 12.0, N, Align::Trailing)?,
            footer: r.text_style(FONT, 12.0, N, Align::Leading)?,
            pane_title: r.text_style(FONT, 15.0, S, Align::Leading)?,
            button: r.text_style(FONT, 13.0, N, Align::Center)?,
            small_button: r.text_style(FONT, 12.0, N, Align::Center)?,
            big_title: r.text_style(FONT_DISPLAY, 28.0, S, Align::Leading)?,
            device_name: r.text_style(FONT, 15.0, N, Align::Trailing)?,
            stat_value: r.text_style(FONT_DISPLAY, 20.0, N, Align::Leading)?,
            stat_small: r.text_style(FONT_DISPLAY, 15.0, N, Align::Leading)?,
            device_title: r.text_style(FONT, 14.0, S, Align::Leading)?,
        };
        let settings = crow_config::Settings::load();
        let page = Page::from_key(&settings.tasks_start_page).unwrap_or(Page::Processes);
        let sensors = sensors::State::new(&r)?;
        let mut m = Self {
            renderer: r,
            st,
            sampler: Sampler::new(),
            icons: HashMap::new(),
            icon_px: 0,
            query: String::new(),
            page: Page::Processes,
            sort: Sort::Cpu,
            descending: true,
            lines: Vec::new(),
            expanded: HashSet::new(),
            selected: None,
            hover: None,
            scroll: 0.0,
            end_armed: None,
            end_at: Instant::now(),
            end_tree: false,
            tree: false,
            nav_open: true,
            nav_open_narrow: false,
            spot: None,
            selected_user: None,
            status: None,
            run: None,
            opaque: false,
            maximized: false,
            perf: perf_page::PerfState::default(),
            meter: None,
            services: None,
            startup: None,
            settings,
            sensors,
            extras: Default::default(),
            pane: Default::default(),
            win: None,
            away: Away::new(),
        };
        m.open_page(page);
        Ok(m)
    }

    /// Has the performance counters read; [`MSG_METER`] follows. False when they cannot be
    /// (yet).
    fn ask_meter(&mut self) -> bool {
        let sensors = self.page == Page::Performance;
        self.meter.as_mut().is_some_and(|m| m.ask(sensors))
    }

    /// What the counters said, if they were read.
    fn take_meter(&mut self) {
        if let Some(r) = self.meter.as_mut().and_then(|m| m.take()) {
            self.sampler.gpu = self.perf.take(r);
        }
    }

    /// Takes what came late.
    fn take_late(&mut self) {
        for l in self.away.take() {
            self.late(l);
        }
    }

    fn late(&mut self, l: Late) {
        match l {
            Late::Icon(key, found, width) => {
                let img = found.and_then(|b| {
                    let scale = dpi::BASE_DPI as f32 * b.width as f32 / width;
                    let pixels = crow_render::Pixels {
                        width: b.width,
                        height: b.height,
                        data: b.data,
                    };
                    self.renderer.image_from_pixels(&pixels, scale).ok()
                });
                self.icons.insert(key, img);
            }
            Late::Program(path, about) => {
                if let Some(v) = &mut self.startup {
                    v.learn(path, about);
                }
            }
            Late::Started(said) => self.status = Some(said),
        }
    }

    /// Who is told when something came late.
    fn notify(&self) -> Option<(Win, u32)> {
        self.win.map(|w| (w, MSG_LATE))
    }

    fn sample(&mut self) {
        self.take_late();
        self.sampler.want_users = matches!(self.page, Page::Users | Page::Details);
        self.sampler.want_threads = self.page == Page::Details || self.selected.is_some();
        self.sampler.sample();
        self.perf.sample(&self.sampler);
        self.sensors_tick();
        self.sample_extras();
        if let Some(v) = &mut self.services {
            v.refresh();
        }
        self.refresh_view();
        if let Some(k) = &self.selected
            && !self
                .lines
                .iter()
                .any(|l| matches!(l, Line::Item(i) if &i.key == k))
        {
            self.selected = None;
        }
        self.refresh_pane(false);
    }

    fn refresh_view(&mut self) {
        self.lines = view::build(
            &self.sampler.rows,
            &view::Query {
                page: self.page,
                tree: self.tree,
                text: &self.query,
                sort: self.sort,
                descending: self.descending,
                expanded: &self.expanded,
            },
        );
        self.sort_by_extra();
        if let Some(v) = &mut self.services {
            v.table.set_query(&self.query);
        }
        if let Some(v) = &mut self.startup {
            v.table.set_query(&self.query);
        }
    }

    /// Switches to `page`, opening what it reads and closing what the old page read.
    fn open_page(&mut self, page: Page) -> Option<String> {
        self.page = page;
        self.status = None;
        self.services = None;
        self.startup = None;
        let opened = match page {
            Page::Services => {
                sysviews::ServicesView::open(&self.renderer).map(|v| self.services = Some(v))
            }
            Page::Startup => {
                sysviews::StartupView::open(&self.renderer).map(|v| self.startup = Some(v))
            }
            Page::Performance => {
                self.perf.open_static();
                Ok(())
            }
            _ => Ok(()),
        };
        let err = opened
            .err()
            .map(|e| format!("Can't show this page: {}", e.message()));
        self.status = err.clone();
        (self.sort, self.descending) = self.order_of(page);
        self.order_table();
        self.selected = None;
        self.end_armed = None;
        self.scroll = 0.0;
        let wanted = self.startup.iter().flat_map(|v| v.wanted());
        for path in wanted.collect::<Vec<_>>() {
            self.away.ask(self.notify(), move || {
                let about = sysviews::About::of(&path);
                Late::Program(path, about)
            });
        }
        self.refresh_view();
        err
    }

    /// The Services or Startup table (and its pane) on those pages.
    fn sys_table(&self) -> Option<(&crow_ui::table::Table, Option<crow_ui::table::Pane>)> {
        match self.page {
            Page::Services => self.services.as_ref().map(|v| {
                let names = |pid: u32| {
                    self.sampler
                        .rows
                        .iter()
                        .find(|r| r.pid == pid)
                        .map(|r| r.info.name.clone())
                };
                (&v.table, v.pane(&names))
            }),
            Page::Startup => self.startup.as_ref().map(|v| (&v.table, v.pane())),
            _ => None,
        }
    }

    fn sys_table_mut(&mut self) -> Option<&mut crow_ui::table::Table> {
        match self.page {
            Page::Services => self.services.as_mut().map(|v| &mut v.table),
            Page::Startup => self.startup.as_mut().map(|v| &mut v.table),
            _ => None,
        }
    }

    fn selected_item(&self) -> Option<&Item> {
        let k = self.selected.as_ref()?;
        self.lines.iter().find_map(|l| match l {
            Line::Item(i) if &i.key == k => Some(&**i),
            _ => None,
        })
    }

    /// The process an item stands for, when it is one process.
    fn single_pid(&self) -> Option<u32> {
        self.selected_item()
            .filter(|i| i.pids.len() == 1 && !i.key.starts_with("user:"))
            .map(|i| i.pids[0])
    }

    fn hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if let Some(h) = self.hit_flyout(size, x, y) {
            return Some(h);
        }
        if let Some(h) = self.hit_chrome(size, x, y) {
            return Some(h);
        }
        let body = self.body(size);
        match self.page {
            Page::Performance => self.hit_performance(body, x, y),
            Page::Settings => self.hit_settings(body, x, y),
            Page::Sensors => self.hit_sensors(body, x, y),
            Page::Startup | Page::Services => {
                let (t, pane) = self.sys_table()?;
                t.hit(body, pane.as_ref(), x, y).map(Hit::Table)
            }
            _ => self.hit_list(size, x, y),
        }
    }

    /// Loads icons for the rows about to be drawn.
    fn ensure_icons(&mut self, size: (f32, f32), d: u32) {
        let px = dpi::to_px(ICON, d).max(16) as u32;
        if px != self.icon_px {
            self.icons.clear();
            self.icon_px = px;
        }
        let mut paths: Vec<String> = Vec::new();
        if self.page.is_list() {
            paths = self.lines[self.visible_lines(size)]
                .iter()
                .filter_map(|l| match l {
                    Line::Item(i) => i.icon_path.clone(),
                    Line::Header(_) => None,
                })
                .collect();
            if let Some(p) = self.selected_item().and_then(|i| i.icon_path.clone()) {
                paths.push(p);
            }
        }
        let pane_px = dpi::to_px(32.0, d).max(32) as u32;
        for p in paths {
            self.want_icon(p.to_lowercase(), p, px, ICON);
        }
        // A larger icon for the detail pane.
        if let Some(p) = self.selected_item().and_then(|i| i.icon_path.clone()) {
            self.want_icon(format!("{}|large", p.to_lowercase()), p, pane_px, 32.0);
        }
        // Startup entries can be shortcuts and documents: use the shell's icon for those.
        let body = self.body(size);
        let shell: Vec<String> = self
            .sys_table()
            .map(|(t, _)| t.visible(body).filter_map(|r| r.icon.clone()).collect())
            .unwrap_or_default();
        for p in shell {
            let key = p.to_lowercase();
            if !self.icons.contains_key(&key) {
                // A shortcut may be of a program on another PC.
                match self.notify() {
                    Some(win) => {
                        self.icons.insert(key.clone(), None);
                        self.away.ask(Some(win), move || {
                            Late::Icon(key, crow_win32::files::icon(&p, px), ICON)
                        });
                    }
                    None => {
                        let found = crow_win32::files::icon(&p, px);
                        self.late(Late::Icon(key, found, ICON));
                    }
                }
            }
        }
    }

    /// Reads a program's icon, if it wasn't.
    fn want_icon(&mut self, key: String, path: String, px: u32, width: f32) {
        if self.icons.contains_key(&key) {
            return;
        }
        if away::slow(&path) {
            self.icons.insert(key.clone(), None);
            self.away.ask(self.notify(), move || {
                Late::Icon(key, crow_win32::files::icon(&path, px), width)
            });
            return;
        }
        let img = crow_win32::icon::file_icon_sized(&path, px)
            .and_then(|i| self.renderer.image_from_icon(&i).ok());
        self.icons.insert(key, img);
    }

    fn icon_for(&self, item: &Item) -> Option<&Image> {
        let p = item.icon_path.as_ref()?;
        self.icons.get(&p.to_lowercase())?.as_ref()
    }

    fn draw(&self, c: &mut Canvas<'_>) {
        let size = c.size();
        let (w, h) = size;
        c.clear(Color::TRANSPARENT);
        c.fill_rect(
            Rect::new(0.0, 0.0, w, h),
            if self.opaque {
                BASE_OPAQUE
            } else {
                crow_theme::window::base()
            },
        );
        crow_ui::glass::sheen(c);
        self.draw_chrome(c, size);
        let body = self.body(size);
        match self.page {
            Page::Performance => self.draw_performance(c, body),
            Page::Settings => self.draw_settings(c, body),
            Page::Sensors => self.draw_sensors(c, body),
            Page::Startup | Page::Services => {
                if let Some((t, pane)) = self.sys_table() {
                    let icon = |p: &str| self.icons.get(&p.to_lowercase()).and_then(|o| o.as_ref());
                    t.draw(c, &self.renderer, body, pane.as_ref(), &icon);
                }
            }
            _ => self.draw_list(c, size),
        }
        self.draw_footer(c, size);
        self.draw_flyout(c, size);
        if let Some((_, at)) = self.spot {
            stops::draw(c, at);
        }
    }

    /// Reads the owner of the selected process (once per selection; it never changes).
    fn refresh_selected_user(&mut self) {
        match self.single_pid() {
            Some(p) if self.selected_user.as_ref().map(|(q, _)| *q) != Some(p) => {
                self.selected_user = Some((p, self.sampler.user_of(p)));
            }
            Some(_) => {}
            None => self.selected_user = None,
        }
        self.refresh_pane(false);
    }

    /// Opens or closes an app or user group.
    fn toggle_expand(&mut self, key: &str) {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.to_string());
        }
        self.refresh_view();
    }
}

struct App {
    /// The first half of a character that comes in two (an emoji).
    halves: Halves,
    model: Model,
    surface: Option<Surface>,
    tracking: bool,
    /// The row context menu (crow-ui's glass menu, its own window; picks come back posted).
    menu: Option<(Window, WindowClass, crow_ui::menu::Mailbox)>,
}

/// Row menu commands.
mod menu_id {
    pub const TOGGLE: usize = 1;
    pub const END: usize = 2;
    pub const END_TREE: usize = 3;
    pub const EFFICIENCY: usize = 4;
    pub const LOCATION: usize = 5;
    pub const DETAILS: usize = 6;
    pub const SEARCH: usize = 7;
    pub const COPY: usize = 8;
    pub const PROPERTIES: usize = 9;
}

fn create_menu() -> crow_win32::Result<(Window, WindowClass, crow_ui::menu::Mailbox)> {
    use crow_win32::WindowKind;
    let class = WindowClass::register(MENU_CLASS)?;
    let mailbox: crow_ui::menu::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "Tasks menu".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(
        &class,
        &opts,
        Box::new(crow_ui::menu::Menu::new(mailbox.clone())?),
    )?;
    Ok((window, class, mailbox))
}

impl App {
    fn size(win: Win) -> (f32, f32) {
        let (w, h) = win.client_size_px();
        let d = win.dpi();
        (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d))
    }

    fn point(win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    fn paint(&mut self, win: Win) {
        let size = Self::size(win);
        self.model.maximized = win.hwnd().is_maximized();
        self.model.ensure_icons(size, win.dpi());
        let App { model, surface, .. } = self;
        let Some(surface) = surface.as_mut() else {
            win.paint(|| ());
            return;
        };
        let r = win.paint(|| surface.draw(&model.renderer, |c| model.draw(c)));
        match r {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("draw failed: {e}"),
        }
    }

    fn sample(&mut self, win: Win) {
        self.model.sample();
        let max = self.model.max_scroll(Self::size(win));
        self.model.scroll = self.model.scroll.min(max);
        // The sensors draw when they come, a moment later.
        if !self.model.sensors_shown() {
            win.invalidate();
        }
    }

    /// Starts sampling at the chosen speed (nothing while paused or minimized).
    fn arm_sampling(&self, win: Win) {
        win.kill_timer(TIMER_SAMPLE);
        let ms = self.model.settings.tasks_update_ms;
        if ms > 0 && (!win.hwnd().is_minimized() || self.model.sensors.logging()) {
            win.set_timer(TIMER_SAMPLE, ms);
        }
    }

    /// Tab, or Shift+Tab: on to the next thing that can be clicked. Rows are what the arrows
    /// go through, and what is typed goes to the search box by itself.
    fn tab(&mut self, win: Win, back: bool) {
        let size = Self::size(win);
        let m = &mut self.model;
        let run = m.run.is_some();
        let found = stops::find(Rect::new(0.0, 0.0, size.0, size.1), |x, y| {
            m.hit(size, x, y).filter(|h| match h {
                Hit::RunGo | Hit::RunAdmin => run,
                _ if run => false,
                Hit::Minimize | Hit::Maximize | Hit::CloseWindow | Hit::Search => false,
                Hit::Row(_) | Hit::Chevron(_) | Hit::RunField => false,
                Hit::Table(crow_ui::table::Hit::Row(_)) => false,
                Hit::Sensors(sensors::Hit::Row(_)) => false,
                _ => true,
            })
        });
        // The navigation, then the commands of the page, then the page.
        let nav = m.nav_w(size.0);
        let mut all: Vec<(Hit, Rect)> = found;
        all.sort_by_key(|(h, r)| match h {
            _ if r.x < nav => 0,
            Hit::Cmd(_) => 1,
            _ => 2,
        });
        m.spot = stops::next(&all, m.spot, back);
        win.invalidate();
    }

    /// Keeps the frame of the keyboard around what it was around, or lets go of it.
    fn find_spot(&mut self, win: Win) {
        let size = Self::size(win);
        let m = &mut self.model;
        if let Some((hit, _)) = m.spot {
            let all = Rect::new(0.0, 0.0, size.0, size.1);
            let now = stops::find(all, |x, y| m.hit(size, x, y).filter(|h| *h == hit));
            m.spot = now.into_iter().next();
        }
    }

    /// The page after this one, or before it (Ctrl+Tab), as in Task Manager.
    fn turn_page(&mut self, win: Win, back: bool) {
        let all: Vec<Page> = Page::NAV.into_iter().chain([Page::Settings]).collect();
        let at = all.iter().position(|p| *p == self.model.page).unwrap_or(0);
        let by = if back { all.len() - 1 } else { 1 };
        self.set_page(win, all[(at + by) % all.len()]);
        self.model.spot = None;
    }

    /// The keys that go from one thing to another; whether one was used.
    fn keyed(&mut self, win: Win, m: &Msg) -> bool {
        let (ctrl, shift) = (msg::key_down(VK_CONTROL), msg::key_down(VK_SHIFT));
        if m.id == WM_KEYDOWN {
            let k = m.vkey();
            if k == VK_TAB.0 && ctrl {
                self.turn_page(win, shift);
                return true;
            }
            let (up, down) = (k == VK_UP.0, k == VK_DOWN.0);
            let by = match k {
                _ if up => -1.0,
                _ if down => 1.0,
                _ if k == VK_PRIOR.0 => -12.0,
                _ if k == VK_NEXT.0 => 12.0,
                _ if k == VK_HOME.0 => -1e6,
                _ if k == VK_END.0 => 1e6,
                _ => return false,
            };
            let size = Self::size(win);
            let model = &mut self.model;
            match model.page {
                _ if model.run.is_some() => return false,
                Page::Performance if up || down => {
                    let all = perf_page::Device::ALL;
                    let at = all.iter().position(|d| *d == model.perf.device);
                    let at = at.unwrap_or(0);
                    let to = if up { at.saturating_sub(1) } else { at + 1 };
                    let to = all[to.min(all.len() - 1)];
                    self.click(win, Hit::Device(to));
                }
                Page::Sensors => {
                    let most = model.max_scroll(size);
                    model.scroll = (model.scroll + by * 2.0 * ROW_H).clamp(0.0, most);
                }
                p if p.is_list() && (k == VK_HOME.0 || k == VK_END.0) => {
                    self.select_step(win, by as isize);
                }
                Page::Services | Page::Startup if k == VK_HOME.0 || k == VK_END.0 => {
                    let body = model.body(size);
                    if let Some(t) = model.sys_table_mut() {
                        t.step(by as isize, body);
                    }
                }
                _ => return false,
            }
            win.invalidate();
            return true;
        }
        match char::from_u32(m.wparam as u32) {
            Some('\t') => {
                if !ctrl {
                    self.tab(win, shift);
                }
                true
            }
            Some('\r' | ' ') if self.model.spot.is_some() => {
                // Not held down: it would confirm what it asks.
                if let Some((hit, _)) = self.model.spot.filter(|_| !m.repeated()) {
                    self.click(win, hit);
                    self.find_spot(win);
                }
                true
            }
            Some('\u{1b}') if self.model.spot.is_some() => {
                self.model.spot = None;
                win.invalidate();
                true
            }
            _ => false,
        }
    }

    fn select_step(&mut self, win: Win, delta: isize) {
        let m = &mut self.model;
        let items: Vec<usize> = (0..m.lines.len())
            .filter(|&i| matches!(m.lines[i], Line::Item(_)))
            .collect();
        if items.is_empty() {
            return;
        }
        let cur = m.selected.as_ref().and_then(|k| {
            items
                .iter()
                .position(|&i| matches!(&m.lines[i], Line::Item(it) if &it.key == k))
        });
        let next = match cur {
            Some(c) => (c as isize + delta).clamp(0, items.len() as isize - 1) as usize,
            None if delta == ALL => items.len() - 1,
            None => 0,
        };
        let line = items[next];
        if let Line::Item(it) = &m.lines[line] {
            m.selected = Some(it.key.clone());
        }
        let t = m.rows_rect(Self::size(win));
        let top = line as f32 * ROW_H;
        if top < m.scroll {
            m.scroll = top;
        } else if top + ROW_H > m.scroll + t.h {
            m.scroll = top + ROW_H - t.h;
        }
        m.end_armed = None;
        m.status = None;
        m.refresh_selected_user();
        win.invalidate();
    }

    /// Whether a click on "End" that comes now is only the rest of the double click whose
    /// first one armed it.
    fn end_rest(&self, tree: bool) -> bool {
        self.model.end_armed.is_some()
            && self.model.end_tree == tree
            && crow_win32::inputprefs::rest_of_double_click(self.model.end_at)
    }

    fn end_task(&mut self, win: Win, tree: bool) {
        let Some(item) = self.model.selected_item().cloned() else {
            return;
        };
        if !item.ends() {
            return;
        }
        if self.model.end_armed.as_ref() != Some(&item.key) || self.model.end_tree != tree {
            self.model.end_armed = Some(item.key);
            self.model.end_tree = tree;
            self.model.end_at = Instant::now();
            win.set_timer(TIMER_DISARM, 4000);
            win.invalidate();
            return;
        }
        win.kill_timer(TIMER_DISARM);
        self.model.end_armed = None;
        let mut targets: Vec<u32> = item.pids.clone();
        if tree {
            for pid in &item.pids {
                for d in view::descendants(&self.model.sampler.rows, *pid) {
                    if !targets.contains(&d) {
                        targets.push(d);
                    }
                }
            }
            // Children first, so parents cannot restart them.
            targets.reverse();
        }
        let mut failed = Vec::new();
        for pid in &targets {
            if let Err(e) = crow_win32::procs::terminate(*pid) {
                failed.push(format!("PID {pid}: {}", e.message()));
            }
        }
        self.model.status = Some(if failed.is_empty() {
            format!("Ended {}", item.name)
        } else {
            format!(
                "Could not end {} of {}: {}",
                failed.len(),
                targets.len(),
                failed[0]
            )
        });
        self.model.sample();
        win.invalidate();
    }

    /// Task Manager's row menu for the selected item, at the cursor (screen pixels `at`).
    fn row_menu(&mut self, win: Win, at: (i32, i32)) {
        use crow_ui::menu::Entry;
        let Some(item) = self.model.selected_item().cloned() else {
            return;
        };
        if self.menu.is_none() {
            self.menu = create_menu().ok();
        }
        let Some((w, _, mailbox)) = &self.menu else {
            return;
        };
        let it = |id: usize, glyph: char, label: &str, danger: bool| Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger,
        };
        let user = item.key.starts_with("user:");
        let mut entries = vec![Entry::Header(item.name.clone())];
        if item.expandable {
            entries.push(if item.expanded {
                it(menu_id::TOGGLE, '\u{E70E}', "Collapse", false)
            } else {
                it(menu_id::TOGGLE, '\u{E70D}', "Expand", false)
            });
        }
        if !user {
            entries.push(it(menu_id::END, '\u{E711}', "End task", true));
            entries.push(it(menu_id::END_TREE, '\u{E8BB}', "End process tree", true));
            if item.efficiency.is_some() {
                entries.push(it(
                    menu_id::EFFICIENCY,
                    '\u{EC0A}',
                    if item.efficiency == Some(true) {
                        "Turn off efficiency mode"
                    } else {
                        "Efficiency mode"
                    },
                    false,
                ));
            }
            entries.push(Entry::Separator);
            if item.icon_path.is_some() {
                entries.push(it(
                    menu_id::LOCATION,
                    '\u{E838}',
                    "Open file location",
                    false,
                ));
            }
            if self.model.page != Page::Details {
                entries.push(it(menu_id::DETAILS, '\u{E8FD}', "Go to details", false));
            }
            entries.push(it(menu_id::SEARCH, '\u{E721}', "Search online", false));
            if item.icon_path.is_some() {
                entries.push(it(menu_id::PROPERTIES, '\u{E946}', "Properties", false));
            }
        }
        entries.push(it(menu_id::COPY, '\u{E8C8}', "Copy details", false));
        *mailbox.borrow_mut() = Some(crow_ui::menu::Request {
            entries,
            at,
            placement: crow_ui::menu::Placement::AtCursor,
            reply_to: win,
        });
        w.win().post(crow_ui::menu::SHOW, 0, 0);
    }

    /// The header's menu: which columns Details shows.
    fn column_menu(&mut self, win: Win, at: (i32, i32)) {
        if self.menu.is_none() {
            self.menu = create_menu().ok();
        }
        let Some((w, _, mailbox)) = &self.menu else {
            return;
        };
        *mailbox.borrow_mut() = Some(crow_ui::menu::Request {
            entries: self.model.column_menu(),
            at,
            placement: crow_ui::menu::Placement::AtCursor,
            reply_to: win,
        });
        w.win().post(crow_ui::menu::SHOW, 0, 0);
    }

    fn menu_pick(&mut self, win: Win, id: usize) {
        if id >= columns::MENU_FIRST {
            self.model.pick_column(id);
            win.invalidate();
            return;
        }
        let Some(item) = self.model.selected_item().cloned() else {
            return;
        };
        match id {
            menu_id::TOGGLE => self.model.toggle_expand(&item.key),
            // Picking from the menu is the confirmation.
            menu_id::END | menu_id::END_TREE => {
                let tree = id == menu_id::END_TREE;
                self.model.end_armed = Some(item.key.clone());
                self.model.end_tree = tree;
                self.end_task(win, tree);
            }
            menu_id::EFFICIENCY => self.toggle_efficiency(win),
            menu_id::LOCATION => self.click(win, Hit::OpenLocation),
            // The program's file, in Files' Properties: Windows' own needs Explorer.
            menu_id::PROPERTIES => {
                let file = item.icon_path.clone().map(std::path::PathBuf::from);
                if let Some(f) = file
                    && let Err(e) = crow_win32::filesapp::properties(&[f])
                {
                    self.model.status = Some(format!("Can't show its properties: {e}"));
                }
            }
            menu_id::DETAILS => {
                if let Some(pid) = item.pids.first() {
                    self.go_to_process(win, *pid);
                }
            }
            menu_id::SEARCH => {
                let q: String = item
                    .name
                    .chars()
                    .map(|c| {
                        if c.is_alphanumeric() || c == '.' {
                            c
                        } else {
                            '+'
                        }
                    })
                    .collect();
                if let Err(e) =
                    crow_win32::shell::open(&format!("https://www.bing.com/search?q={q}"))
                {
                    self.model.status = Some(format!("Can't open the browser: {}", e.message()));
                }
            }
            menu_id::COPY => {
                let mut t = format!("{}\n", item.name);
                if let Some(p) = &item.icon_path {
                    t.push_str(&format!("{p}\n"));
                }
                let pids: Vec<String> = item.pids.iter().map(|p| p.to_string()).collect();
                t.push_str(&format!("PID {}\n", pids.join(", ")));
                if let Some(p) = &item.publisher {
                    t.push_str(&format!("Publisher: {p}\n"));
                }
                self.model.status = Some(match crow_win32::clipboard::set_text(win, &t) {
                    Ok(()) => "Copied".into(),
                    Err(e) => format!("Can't copy: {}", e.message()),
                });
            }
            _ => {}
        }
        win.invalidate();
    }

    /// Turns Efficiency mode on (or off when it is on) for the selected app or process.
    fn toggle_efficiency(&mut self, win: Win) {
        let Some(item) = self.model.selected_item().cloned() else {
            return;
        };
        let on = item.efficiency != Some(true);
        let mut failed = Vec::new();
        for pid in &item.pids {
            if let Err(e) = procs::set_efficiency(*pid, on) {
                failed.push(format!("PID {pid}: {}", e.message()));
            }
        }
        self.model.status = Some(match (failed.is_empty(), on) {
            (true, true) => format!("Efficiency mode on for {}", item.name),
            (true, false) => format!("Efficiency mode off for {}", item.name),
            (false, _) => format!(
                "Efficiency mode not changed for {} of {}: {}",
                failed.len(),
                item.pids.len(),
                failed[0]
            ),
        });
        self.model.sample();
        win.invalidate();
    }

    /// Runs the "Run new task" command: an address, folder or document opens; otherwise the
    /// first word is the program and the rest its arguments. `admin` asks Windows to elevate.
    fn run_task(&mut self, win: Win, admin: bool) {
        let Some(cmd) = self.model.run.take() else {
            return;
        };
        let cmd = cmd.trim().to_string();
        win.invalidate();
        if cmd.is_empty() {
            return;
        }
        let expanded = crow_win32::startup::expand_env(&cmd);
        // Without a dock, whoever types this wants a desktop, not a folder.
        let explorer = ["explorer", "explorer.exe"]
            .iter()
            .any(|e| expanded.eq_ignore_ascii_case(e));
        if explorer && Hwnd::find_by_class("CrowShell.Dock").is_none() {
            // Beside CrowShell's desktop, Explorer would only show a folder.
            let desktop = || Hwnd::find_by_class("CrowShell.Desktop");
            if let Some(h) = desktop() {
                h.post(msg::WM_CLOSE, 0, 0);
                let since = std::time::Instant::now();
                while desktop().is_some() && since.elapsed().as_secs() < 3 {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
            self.model.status = Some(match crow_win32::shell::start_explorer() {
                Ok(()) => "Windows' desktop comes back".into(),
                Err(e) => format!("Windows' desktop can't be started: {}", e.message()),
            });
            return;
        }
        // It may be on another PC, and Windows may ask the user first.
        let doing = crow_ui::doing::Doing::begin();
        self.model.away.ask(self.model.notify(), move || {
            let _doing = doing;
            let is_target = expanded.contains("://") || std::path::Path::new(&expanded).exists();
            let r = match (is_target, admin) {
                (true, false) => crow_win32::shell::open(&expanded),
                (true, true) => crow_win32::shell::run_as(&expanded, ""),
                (false, _) => {
                    let (program, args) = crow_win32::installed::split_command(&expanded);
                    if admin {
                        crow_win32::shell::run_as(&program, &args)
                    } else {
                        crow_win32::shell::run(&program, &args)
                    }
                }
            };
            Late::Started(match r {
                Ok(()) => format!(
                    "Started \u{201C}{cmd}\u{201D}{}",
                    if admin { " as administrator" } else { "" }
                ),
                Err(e) => format!("Couldn't run \u{201C}{cmd}\u{201D}: {}", e.message()),
            })
        });
    }

    /// A button in the Services or Startup pane.
    fn sys_action(&mut self, win: Win, i: usize) {
        use sysviews::{ServiceAction, StartupAction};
        let services = self.model.services.as_mut();
        let svc = services.and_then(|v| v.action(i, win, MSG_SERVICE));
        let st = self.model.startup.as_ref().and_then(|v| v.action(i));
        let open = |what: &str, target: &str| {
            crow_win32::shell::open(target)
                .err()
                .map(|e| format!("Can't open {what}: {}", e.message()))
        };
        match (svc, st) {
            (Some(ServiceAction::GoToProcess(pid)), _) => self.go_to_process(win, pid),
            (Some(ServiceAction::Said(what)), _) => self.model.status = what,
            (_, Some(StartupAction::OpenLocation(dir))) => {
                self.model.status = open("the folder", &dir);
            }
            (_, Some(StartupAction::OpenSettings)) => {
                self.model.status = open("Startup apps", "ms-settings:startupapps");
            }
            (None, None) => {}
        }
        win.invalidate();
    }

    /// Shows `pid` selected on the Details page.
    fn go_to_process(&mut self, win: Win, pid: u32) {
        self.set_page(win, Page::Details);
        self.model.query.clear();
        self.model.tree = false;
        self.model.refresh_view();
        let key = format!("pid:{pid}");
        if let Some(k) = self
            .model
            .lines
            .iter()
            .position(|l| matches!(l, Line::Item(it) if it.key == key))
        {
            self.model.selected = Some(key);
            self.model.scroll = (k as f32 * ROW_H - 3.0 * ROW_H).max(0.0);
            self.model.refresh_selected_user();
        } else {
            self.model.status = Some(format!("PID {pid} is no longer running"));
        }
    }

    fn set_page(&mut self, win: Win, page: Page) {
        if self.model.page != page {
            self.model.open_page(page);
            // Owners are read only for the pages that show them: take a fresh sample.
            if matches!(
                page,
                Page::Users | Page::Details | Page::Performance | Page::Sensors
            ) {
                self.model.sample();
                self.model.ask_meter();
            }
            win.invalidate();
        }
    }

    fn command(&mut self, win: Win, cmd: Cmd) {
        match cmd {
            Cmd::Run => {
                self.model.run = match self.model.run {
                    Some(_) => None,
                    None => Some(String::new()),
                };
            }
            Cmd::EndTask if self.end_rest(false) => {}
            Cmd::EndTask => self.end_task(win, false),
            Cmd::Efficiency => self.toggle_efficiency(win),
            Cmd::Tree => {
                self.model.tree = !self.model.tree;
                self.model.refresh_view();
            }
            Cmd::Sensors(c) => {
                if let Some(note) = self.model.sensors_command(win, c) {
                    self.model.status = Some(note);
                }
            }
            Cmd::Logical => {
                let p = &mut self.model.perf;
                p.logical = p.clocks || !p.logical;
                p.clocks = false;
            }
            Cmd::Clocks => self.model.perf.clocks = !self.model.perf.clocks,
            Cmd::Copy => {
                let text = self.model.perf_summary();
                self.model.status = Some(match crow_win32::clipboard::set_text(win, &text) {
                    Ok(()) => "Copied to the clipboard".into(),
                    Err(e) => format!("Can't copy: {}", e.message()),
                });
            }
            Cmd::StartupSettings => {
                if let Err(e) = crow_win32::shell::open("ms-settings:startupapps") {
                    self.model.status = Some(format!("Can't open Startup apps: {}", e.message()));
                }
            }
            Cmd::OpenServices => {
                if let Err(e) = crow_win32::shell::console("services.msc") {
                    self.model.status =
                        Some(format!("Can't open the Services console: {}", e.message()));
                }
            }
        }
        win.invalidate();
    }

    fn click(&mut self, win: Win, hit: Hit) {
        let m = &mut self.model;
        match hit {
            Hit::Minimize | Hit::Maximize | Hit::CloseWindow => {}
            Hit::Search | Hit::RunField => {}
            Hit::ClearSearch => {
                m.query.clear();
                m.scroll = 0.0;
                m.refresh_view();
            }
            Hit::Hamburger => match Self::size(win).0 < NARROW {
                true => m.nav_open_narrow = !m.nav_open_narrow,
                false => m.nav_open = !m.nav_open,
            },
            Hit::Nav(p) => self.set_page(win, p),
            Hit::Cmd(c) => self.command(win, c),
            Hit::Column(s) => {
                if m.sort == s {
                    m.descending = !m.descending;
                } else {
                    m.sort = s;
                    m.descending = s.desc_first();
                }
                m.refresh_view();
                m.keep_order();
            }
            Hit::Chevron(k) => {
                if let Some(Line::Item(i)) = m.lines.get(k) {
                    let key = i.key.clone();
                    m.toggle_expand(&key);
                }
            }
            Hit::Row(k) => {
                if let Some(Line::Item(i)) = m.lines.get(k) {
                    m.selected = Some(i.key.clone());
                }
                m.refresh_selected_user();
                m.end_armed = None;
                m.status = None;
            }
            Hit::Table(crow_ui::table::Hit::Action(i)) => self.sys_action(win, i),
            Hit::Table(h) => {
                if let Some(t) = m.sys_table_mut() {
                    t.click(h);
                }
                m.status = None;
                if matches!(h, crow_ui::table::Hit::Column(_)) {
                    m.keep_order();
                }
            }
            // Not both clicks of a double click.
            Hit::EndTree => {
                if !self.end_rest(true) {
                    self.end_task(win, true);
                }
            }
            Hit::OpenLocation => {
                if let Some(dir) = m
                    .selected_item()
                    .and_then(|i| i.icon_path.clone())
                    .and_then(|p| {
                        std::path::Path::new(&p)
                            .parent()
                            .map(|d| d.to_string_lossy().into_owned())
                    })
                    && let Err(e) = crow_win32::shell::open(&dir)
                {
                    m.status = Some(format!("Can't open the folder: {}", e.message()));
                }
            }
            Hit::Priority(pr) => {
                if let Some(pid) = m.single_pid() {
                    m.status = Some(match procs::set_priority(pid, pr) {
                        Ok(()) => format!("Priority of PID {pid} set to {}", pr.label()),
                        Err(e) => {
                            format!("Can't change the priority of PID {pid}: {}", e.message())
                        }
                    });
                    m.sample();
                }
            }
            Hit::Device(d) => {
                m.perf.device = d;
                m.sensors_tick();
            }
            Hit::PaneTab(t) => m.open_pane_tab(t),
            Hit::Sensors(h) => {
                if matches!(h, sensors::Hit::Tab(_)) {
                    m.scroll = 0.0;
                    m.status = None;
                }
                let query = m.query.clone();
                m.sensors.click(&query, h);
                m.scroll = m.scroll.min(m.max_scroll(Self::size(win)));
            }
            Hit::Setting(choice) => {
                self.model.apply_setting(choice);
                self.arm_sampling(win);
            }
            Hit::RunGo => self.run_task(win, false),
            Hit::RunAdmin => self.run_task(win, true),
        }
        win.invalidate();
    }

    /// Where the window's frame is: resize edges at the top, the caption buttons, the
    /// controls in the title bar (client), and the free title bar (caption: drag,
    /// double-click, window menu).
    fn hit_test(&self, win: Win, m: &Msg) -> Option<isize> {
        let (sx, sy) = m.point();
        let (cx, cy) = win.screen_to_client(sx, sy);
        let (w, h) = win.client_size_px();
        if cx < 0 || cy < 0 || cx >= w as i32 || cy >= h as i32 {
            return None; // the side and bottom borders: Windows' own
        }
        let frame = crow_win32::window::frame_thickness(win.dpi());
        if !win.hwnd().is_maximized() && cy < frame {
            return Some(if cx < 2 * frame {
                HTTOPLEFT
            } else if cx >= w as i32 - 2 * frame {
                HTTOPRIGHT
            } else {
                HTTOP
            });
        }
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(cx, d), dpi::to_dips(cy, d));
        if y >= TITLE_H || self.model.run.is_some() {
            return Some(HTCLIENT);
        }
        Some(match self.model.hit(Self::size(win), x, y) {
            Some(Hit::Minimize) => HTMINBUTTON,
            Some(Hit::Maximize) => HTMAXBUTTON,
            Some(Hit::CloseWindow) => HTCLOSE,
            Some(_) => HTCLIENT,
            None => HTCAPTION,
        })
    }
}

/// The caption button a non-client hit code stands for.
fn caption_hit(code: isize) -> Option<Hit> {
    match code {
        HTMINBUTTON => Some(Hit::Minimize),
        HTMAXBUTTON => Some(Hit::Maximize),
        HTCLOSE => Some(Hit::CloseWindow),
        _ => None,
    }
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let Some(m) = self.halves.join(m) else {
            return Some(0);
        };
        if matches!(m.id, WM_KEYDOWN | WM_CHAR) && self.keyed(win, &m) {
            return Some(0);
        }
        match m.id {
            WM_GETMINMAXINFO => {
                crow_ui::caption::least(win, &m, LEAST);
                None
            }
            // The menu key, or Shift+F10: the menu of what is selected.
            WM_CONTEXTMENU if m.lparam == -1 => {
                let size = Self::size(win);
                let model = &self.model;
                let at = model.selected.as_ref().and_then(|k| {
                    let is = |l: &Line| matches!(l, Line::Item(i) if &i.key == k);
                    model.lines.iter().position(is)
                });
                if let Some(i) = at {
                    let t = model.rows_rect(size);
                    let y = t.y + (i + 1) as f32 * ROW_H - model.scroll;
                    let y = y.clamp(t.y, t.bottom().max(t.y));
                    let d = win.dpi();
                    let (x, y) = (dpi::to_px(t.x + 60.0, d), dpi::to_px(y, d));
                    self.row_menu(win, win.client_to_screen(x, y));
                }
                Some(0)
            }
            id if id == crow_ui::glass::changed() && id != 0 => {
                self.model.opaque = !crow_ui::glass::dress(win);
                win.invalidate();
                Some(0)
            }
            WM_CREATE => {
                self.model.win = Some(win);
                if let Err(e) = dwm::set_dark_mode(win.hwnd(), true) {
                    eprintln!("dark mode: {e}");
                }
                if !crow_ui::glass::dress(win) {
                    self.model.opaque = true;
                }
                self.surface = Some(Surface::new(win, Backend::Software));
                // The title bar is ours: the search box sits in it, as in Task Manager.
                win.set_custom_caption();
                let mut meter = perf_page::Meter::start(Some(win), MSG_METER);
                meter.ask(self.model.page == Page::Performance);
                self.model.meter = Some(meter);
                self.model.sample();
                self.arm_sampling(win);
                Some(0)
            }
            MSG_METER => {
                self.model.take_meter();
                if !win.hwnd().is_minimized() {
                    self.sample(win);
                }
                Some(0)
            }
            MSG_LATE => {
                self.model.take_late();
                win.invalidate();
                Some(0)
            }
            MSG_SERVICE => {
                if let Some(said) = self.model.services.as_mut().and_then(|v| v.done()) {
                    self.model.status = Some(said);
                }
                win.invalidate();
                Some(0)
            }
            WM_NCHITTEST => self.hit_test(win, &m),
            WM_NCMOUSEMOVE => {
                let h = caption_hit(m.wparam as isize);
                if h.is_some() {
                    win.track_mouse_leave_nonclient();
                }
                if h != self.model.hover {
                    self.model.hover = h;
                    win.invalidate();
                }
                h.map(|_| 0)
            }
            WM_NCMOUSELEAVE => {
                if matches!(
                    self.model.hover,
                    Some(Hit::Minimize | Hit::Maximize | Hit::CloseWindow)
                ) {
                    self.model.hover = None;
                    win.invalidate();
                }
                Some(0)
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => caption_hit(m.wparam as isize).map(|_| 0),
            WM_NCLBUTTONUP => match caption_hit(m.wparam as isize) {
                Some(Hit::Minimize) => {
                    win.post(WM_SYSCOMMAND, SC_MINIMIZE, 0);
                    Some(0)
                }
                Some(Hit::Maximize) => {
                    let cmd = if win.hwnd().is_maximized() {
                        SC_RESTORE
                    } else {
                        SC_MAXIMIZE
                    };
                    win.post(WM_SYSCOMMAND, cmd, 0);
                    Some(0)
                }
                Some(_) => {
                    win.close();
                    Some(0)
                }
                None => None,
            },
            WM_ERASEBKGND => Some(1),
            WM_PAINT => {
                self.paint(win);
                Some(0)
            }
            WM_SIZE => {
                // Sample only while visible: minimized costs nothing.
                if m.wparam == SIZE_MINIMIZED {
                    // A sensor log the user has started goes on, reading only the sensors.
                    if !self.model.sensors.logging() {
                        win.kill_timer(TIMER_SAMPLE);
                    }
                    if let Some(s) = &mut self.surface {
                        s.release();
                    }
                    self.model.icons.values().flatten().for_each(Image::release);
                } else {
                    self.arm_sampling(win);
                }
                let max = self.model.max_scroll(Self::size(win));
                self.model.scroll = self.model.scroll.min(max);
                self.find_spot(win);
                win.invalidate();
                Some(0)
            }
            // Started again: this is the one window there is.
            id if id == msg::register(SHOW) => {
                let page = Page::NAV.into_iter().chain([Page::Settings]);
                if let Some(p) = page.into_iter().nth(m.wparam.wrapping_sub(1)) {
                    self.set_page(win, p);
                }
                if let Some(d) = perf_page::Device::ALL.get((m.lparam as usize).wrapping_sub(1)) {
                    self.model.perf.device = *d;
                }
                win.invalidate();
                Some(0)
            }
            WM_DPICHANGED => {
                if let Some((l, t, r, b)) = m.dpi_changed_rect() {
                    win.set_rect_px(l, t, r, b);
                }
                win.invalidate();
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_SAMPLE && win.hwnd().is_minimized() => {
                self.model.sensors_tick();
                Some(0)
            }
            // As in Task Manager: while Ctrl is down, nothing moves away from the mouse.
            WM_TIMER
                if m.wparam == TIMER_SAMPLE
                    && self.model.page.is_list()
                    && msg::key_held(VK_CONTROL)
                    && crow_win32::hwnd::foreground() == Some(win.hwnd()) =>
            {
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_SAMPLE => {
                // The rest is read when the counters have been, to draw it all at once.
                if !self.model.ask_meter() {
                    self.sample(win);
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_DISARM => {
                win.kill_timer(TIMER_DISARM);
                self.model.end_armed = None;
                win.invalidate();
                Some(0)
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                }
                let (x, y) = Self::point(win, &m);
                let hit = self.model.hit(Self::size(win), x, y);
                if hit != self.model.hover {
                    self.model.hover = hit;
                    if let Some(t) = self.model.sys_table_mut() {
                        t.hover = match hit {
                            Some(Hit::Table(h)) => Some(h),
                            _ => None,
                        };
                    }
                    win.invalidate();
                }
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if let Some(t) = self.model.sys_table_mut() {
                    t.hover = None;
                }
                if self.model.hover.take().is_some() {
                    win.invalidate();
                }
                Some(0)
            }
            WM_MOUSEWHEEL => {
                let size = Self::size(win);
                let notches = m.wheel_delta() as f32 / 120.0;
                if msg::key_down(VK_SHIFT) {
                    if self.model.scroll_columns(-notches.signum() as isize) {
                        win.invalidate();
                    }
                    return Some(0);
                }
                let (sx, sy) = m.point();
                let (cx, cy) = win.screen_to_client(sx, sy);
                let d = win.dpi();
                let at = (dpi::to_dips(cx, d), dpi::to_dips(cy, d));
                let pane = self.model.pane_rect(size);
                if self.model.pane_open(size) && self.model.wheel_pane(pane, at.0, at.1, notches) {
                    win.invalidate();
                    return Some(0);
                }
                let body = self.model.body(size);
                if let Some(t) = self.model.sys_table_mut() {
                    t.wheel(notches, body);
                    win.invalidate();
                    return Some(0);
                }
                let page = self.model.rows_rect(size).h;
                let next = (self.model.scroll - crow_win32::wheel::by(notches, ROW_H * 3.0, page))
                    .clamp(0.0, self.model.max_scroll(size));
                if next != self.model.scroll {
                    self.model.scroll = next;
                    win.invalidate();
                }
                Some(0)
            }
            WM_MOUSEHWHEEL => {
                if self.model.scroll_columns(m.wheel_delta().signum() as isize) {
                    win.invalidate();
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                self.model.spot = None;
                let (x, y) = Self::point(win, &m);
                let hit = self.model.hit(Self::size(win), x, y);
                // A click outside the flyout closes it.
                if self.model.run.is_some()
                    && !matches!(
                        hit,
                        Some(Hit::RunField | Hit::RunGo | Hit::RunAdmin | Hit::Cmd(Cmd::Run))
                    )
                {
                    self.model.run = None;
                    win.invalidate();
                    return Some(0);
                }
                if let Some(h) = hit {
                    self.click(win, h);
                }
                Some(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = Self::point(win, &m);
                if self.model.page == Page::Details
                    && let Some(Hit::Column(_)) = self.model.hit(Self::size(win), x, y)
                {
                    let (px, py) = m.point();
                    self.column_menu(win, win.client_to_screen(px, py));
                    return Some(0);
                }
                if let Some(Hit::Row(k) | Hit::Chevron(k)) = self.model.hit(Self::size(win), x, y)
                    && let Some(Line::Item(i)) = self.model.lines.get(k)
                {
                    self.model.selected = Some(i.key.clone());
                    self.model.refresh_selected_user();
                    self.model.end_armed = None;
                    win.invalidate();
                    let (px, py) = m.point();
                    self.row_menu(win, win.client_to_screen(px, py));
                }
                Some(0)
            }
            sensors::READY => {
                if self.model.sensors_ready() {
                    win.invalidate();
                }
                Some(0)
            }
            crow_ui::menu::PICKED => {
                self.menu_pick(win, m.wparam);
                Some(0)
            }
            WM_LBUTTONDBLCLK => {
                // Double-clicking an app or user opens or closes its group, as in Task Manager.
                let (x, y) = Self::point(win, &m);
                if let Some(Hit::Row(k)) = self.model.hit(Self::size(win), x, y)
                    && let Some(Line::Item(i)) = self.model.lines.get(k)
                    && i.expandable
                {
                    let key = i.key.clone();
                    self.model.toggle_expand(&key);
                    win.invalidate();
                }
                Some(0)
            }
            WM_KEYDOWN if self.model.run.is_some() => {
                let k = m.vkey();
                if k == VK_RETURN.0 {
                    self.run_task(win, msg::key_down(VK_CONTROL));
                } else if k == VK_ESCAPE.0 {
                    self.model.run = None;
                    win.invalidate();
                } else {
                    return None;
                }
                Some(0)
            }
            WM_CHAR if self.model.run.is_some() => {
                if let Some(cmd) = self.model.run.as_mut() {
                    match m.wparam as u32 {
                        0x08 => {
                            cmd.pop();
                        }
                        0x16 => {
                            // Ctrl+V
                            if let Some(t) = crow_win32::clipboard::get_text(win) {
                                cmd.push_str(t.lines().next().unwrap_or(""));
                            }
                        }
                        c if c >= 0x20 && c != 0x7F => {
                            if let Some(c) = char::from_u32(c) {
                                cmd.push(c);
                            }
                        }
                        _ => return Some(0),
                    }
                }
                win.invalidate();
                Some(0)
            }
            WM_KEYDOWN => {
                let k = m.vkey();
                let step = match k {
                    _ if k == VK_DOWN.0 => 1,
                    _ if k == VK_UP.0 => -1,
                    _ if k == VK_NEXT.0 => 15,
                    _ if k == VK_PRIOR.0 => -15,
                    _ if k == VK_HOME.0 => -ALL,
                    _ if k == VK_END.0 => ALL,
                    _ => 0,
                };
                let body = self.model.body(Self::size(win));
                if step != 0
                    && let Some(t) = self.model.sys_table_mut()
                {
                    t.step(step, body);
                    win.invalidate();
                    return Some(0);
                }
                if step != 0 {
                    self.select_step(win, step);
                } else if k == VK_RIGHT.0 || k == VK_LEFT.0 {
                    // Right opens the selected group, Left closes it.
                    if let Some(i) = self.model.selected_item()
                        && i.expandable
                        && i.expanded != (k == VK_RIGHT.0)
                    {
                        let key = i.key.clone();
                        self.model.toggle_expand(&key);
                        win.invalidate();
                    }
                } else if k == VK_TAB.0 && msg::key_down(VK_CONTROL) {
                    let pages: Vec<Page> = Page::NAV.into_iter().chain([Page::Settings]).collect();
                    let n = pages.len();
                    let at = pages
                        .iter()
                        .position(|p| *p == self.model.page)
                        .unwrap_or(0);
                    let by = if msg::key_down(VK_SHIFT) { n - 1 } else { 1 };
                    self.set_page(win, pages[(at + by) % n]);
                } else if k == 0x2E {
                    // Delete: pressed twice, not held down.
                    if !m.repeated() {
                        self.end_task(win, false);
                    }
                } else if k == VK_F5.0 {
                    if !self.model.ask_meter() {
                        self.sample(win);
                        win.invalidate();
                    }
                } else if k == VK_ESCAPE.0 {
                    if self.model.query.is_empty() {
                        self.model.selected = None;
                    }
                    self.model.query.clear();
                    self.model.refresh_view();
                    win.invalidate();
                } else {
                    return None;
                }
                Some(0)
            }
            WM_CHAR => {
                let ch = m.wparam as u32;
                match ch {
                    0x08 => {
                        self.model.query.pop();
                    }
                    0x16 => {
                        // Ctrl+V pastes into the search box.
                        if let Some(t) = crow_win32::clipboard::get_text(win) {
                            self.model
                                .query
                                .push_str(t.lines().next().unwrap_or("").trim());
                        }
                    }
                    0x03 => {
                        // Ctrl+C copies the search text, or the selected item's name.
                        let text = if self.model.query.is_empty() {
                            self.model.selected_item().map(|i| i.name.clone())
                        } else {
                            Some(self.model.query.clone())
                        };
                        if let Some(t) = text {
                            let _ = crow_win32::clipboard::set_text(win, &t);
                        }
                        return Some(0);
                    }
                    c if c >= 0x20 && c != 0x7F => {
                        if let Some(c) = char::from_u32(c) {
                            self.model.query.push(c);
                        }
                    }
                    _ => return Some(0),
                }
                self.model.scroll = 0.0;
                self.model.refresh_view();
                win.invalidate();
                Some(0)
            }
            WM_ENDSESSION if m.wparam != 0 => {
                crow_ui::place::keep(win, CLASS);
                Some(0)
            }
            WM_CLOSE => {
                crow_ui::place::keep(win, CLASS);
                None
            }
            WM_DESTROY => {
                win.kill_timer(TIMER_SAMPLE);
                win.kill_timer(TIMER_DISARM);
                msg::post_quit(0);
                Some(0)
            }
            _ => None,
        }
    }
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [flag, path] if flag == "--snapshot" => snapshot(path),
        // Run elevated by the Services page, for one change.
        [flag, name, what] if flag == "--service" => {
            std::process::exit(sysviews::command(name, what) as i32);
        }
        [] => run(None, None),
        // Windows was asked for Task Manager (Ctrl+Alt+Del), whose place this has. With
        // Shift, it is Windows' own.
        [flag, rest @ ..] if flag == taskmanager::FLAG => {
            if msg::key_held(msg::VK_SHIFT) {
                windows_own()
            } else {
                let startup = rest.iter().any(|a| a.eq_ignore_ascii_case("/startup"));
                run(startup.then_some(Page::Startup), None)
            }
        }
        [flag] if flag == WINDOWS_OWN => taskmanager::open_windows_own(),
        [page] if Page::from_key(page).is_some() => run(Page::from_key(page), None),
        // What it shows of the PC: cpu, memory, disk, network, gpu.
        [page, device] if page == Page::Performance.key() => {
            run(Some(Page::Performance), perf_page::Device::from_key(device))
        }
        _ => {
            eprintln!("usage: crowshell-tasks [page | --snapshot out.png]");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Opens the window, on `page` or on the one chosen in its Settings.
/// Windows' own Task Manager, though Tasks has its place.
const WINDOWS_OWN: &str = "--windows-own";

/// Starts it: as an administrator, when it wants one.
fn windows_own() -> crow_win32::Result<()> {
    match taskmanager::open_windows_own() {
        Err(_) if !crow_win32::elevation::elevated() => {
            let exe = std::env::current_exe().map_err(crow_win32::fileinfo::error)?;
            crow_win32::shell::run_as(&exe.to_string_lossy(), WINDOWS_OWN)
        }
        r => r,
    }
}

fn run(page: Option<Page>, device: Option<perf_page::Device>) -> crow_win32::Result<()> {
    if std::env::var_os("CROWSHELL_TEST_MONITOR").is_none()
        && let Some(open) = Hwnd::find_by_class(CLASS).filter(|h| h.is_visible() && !h.is_hung())
    {
        // Counted from 1; 0 is as it is.
        let mut pages = Page::NAV.into_iter().chain([Page::Settings]);
        let p = page.and_then(|p| pages.position(|q| q == p));
        let d = device.and_then(|d| perf_page::Device::ALL.iter().position(|e| *e == d));
        let number = |i: Option<usize>| i.map_or(0, |i| i + 1);
        open.post(msg::register(SHOW), number(p), number(d) as isize);
        open.activate();
        return Ok(());
    }
    let class = WindowClass::register_with(CLASS, true)?;
    let opts = WindowOptions {
        title: "Tasks".into(),
        kind: Default::default(),
        width_dips: 1180.0,
        height_dips: 780.0,
        no_redirection_bitmap: false,
    };
    let mut model = Model::new()?;
    if let Some(p) = page {
        model.open_page(p);
    }
    if let Some(d) = device {
        model.perf.device = d;
    }
    let app = App {
        halves: Halves::default(),
        model,
        surface: None,
        tracking: false,
        menu: None,
    };
    // CROWSHELL_TEST_MONITOR=secondary: open on the other display without taking focus, so
    // automated checks never pull the user out of what they are doing; without one, not at all.
    let test_area = match crow_win32::monitor::test_area() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return Ok(());
        }
    };
    let window = Window::create(&class, &opts, Box::new(app))?;
    match test_area {
        Some(area) => window.show_inactive_in(area),
        None => crow_ui::place::show(&window, CLASS),
    }
    msg::run_message_loop();
    drop(window);
    // A service that is being restarted starts again.
    while crow_ui::doing::any() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Ok(())
}

/// Renders the window offscreen after a few samples to review the design.
/// `CROWSHELL_SNAPSHOT_MODE` picks the page (processes, performance, app_history, startup,
/// sensors, users, details, services, settings), `CROWSHELL_SNAPSHOT_DEVICE` the Performance
/// device (cpu, cores, clocks, memory, disk, network, gpu; on the sensors page: latency),
/// `CROWSHELL_SNAPSHOT_SCROLL` how far down, `CROWSHELL_SNAPSHOT_QUERY` a search, `CROWSHELL_SNAPSHOT_NAV=closed` folds the
/// navigation, `CROWSHELL_SNAPSHOT_TREE` shows the process tree, `CROWSHELL_SNAPSHOT_EXPAND`
/// opens the first app, `CROWSHELL_SNAPSHOT_PANE` the pane's tab (libraries, network),
/// `CROWSHELL_SNAPSHOT_SENSOR=cpu/Package power` graphs a sensor,
/// `CROWSHELL_SNAPSHOT_COLUMNS` the columns of Details (as in settings.ini), `CROWSHELL_SNAPSHOT_RUN=text` opens Run new task with that text.
fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut m = Model::new()?;
    m.opaque = crow_ui::shot::looks();
    let page = std::env::var("CROWSHELL_SNAPSHOT_MODE")
        .ok()
        .and_then(|k| Page::from_key(&k))
        .unwrap_or(Page::Processes);
    if let Some(e) = m.open_page(page) {
        eprintln!("{e}");
    }
    if let Ok(t) = std::env::var("CROWSHELL_SNAPSHOT_RUN") {
        m.run = Some(t);
    }
    if std::env::var("CROWSHELL_SNAPSHOT_NAV").as_deref() == Ok("closed") {
        (m.nav_open, m.nav_open_narrow) = (false, false);
    }
    match std::env::var("CROWSHELL_SNAPSHOT_DEVICE").as_deref() {
        Ok("cores") => m.perf.logical = true,
        Ok("clocks") => m.perf.clocks = true,
        Ok("latency") => m
            .sensors
            .click("", sensors::Hit::Tab(sensors::Tab::Latency)),
        Ok(d) => {
            if let Some(dev) = perf_page::Device::from_key(d) {
                m.perf.device = dev;
            }
        }
        Err(_) => {}
    }
    if let Ok(c) = std::env::var("CROWSHELL_SNAPSHOT_COLUMNS") {
        m.settings.tasks_details_columns = c;
    }
    let mut meter = perf_page::Meter::start(None, 0);
    let of_gpu = m.page == Page::Performance;
    let rounds = match m.page {
        Page::Performance => 12,
        Page::Sensors => 6,
        _ => 1,
    };
    for round in 0..=rounds {
        if round > 0 {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        if let Some(r) = meter.read_now(of_gpu) {
            m.sampler.gpu = m.perf.take(r);
        }
        m.sample();
        if round > 0 {
            m.sensors.read_now();
        }
    }
    if m.page == Page::Sensors && m.sensors.tab == sensors::Tab::Latency {
        m.sensors.latency.run_now();
    }
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let size = crow_ui::shot::size(SNAPSHOT_SIZE);
    if std::env::var_os("CROWSHELL_SNAPSHOT_TREE").is_some() {
        m.tree = true;
        m.refresh_view();
    }
    if std::env::var_os("CROWSHELL_SNAPSHOT_EXPAND").is_some()
        && let Some(k) = m.lines.iter().find_map(|l| match l {
            Line::Item(i) if i.expandable => Some(i.key.clone()),
            _ => None,
        })
    {
        m.toggle_expand(&k);
    }
    if let Ok(q) = std::env::var("CROWSHELL_SNAPSHOT_QUERY") {
        m.query = q;
        m.refresh_view();
    }
    if let Some(Line::Item(i)) = m.lines.get(2) {
        m.selected = Some(i.key.clone());
    }
    m.refresh_selected_user();
    if let Ok(s) = std::env::var("CROWSHELL_SNAPSHOT_SENSOR") {
        m.sensors.select(&s);
    }
    match std::env::var("CROWSHELL_SNAPSHOT_PANE").as_deref() {
        Ok("libraries") => m.open_pane_tab(pane_tabs::Tab::Modules),
        Ok("network") => m.open_pane_tab(pane_tabs::Tab::Network),
        _ => {}
    }
    m.hover = Some(Hit::Row(5));
    let body = m.body(size);
    if let Some(t) = m.sys_table_mut() {
        t.step(2, body);
        t.step(1, body);
        t.hover = Some(crow_ui::table::Hit::Row(5));
    }
    if let Some(y) = std::env::var("CROWSHELL_SNAPSHOT_SCROLL")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
    {
        m.scroll = y.min(m.max_scroll(size));
    }
    m.ensure_icons(size, d);
    let (w, h) = (dpi::to_px(size.0, d) as u32, dpi::to_px(size.1, d) as u32);
    m.renderer.snapshot(w, h, d, path, |c| m.draw(c))?;
    println!(
        "tasks snapshot {path}: {} processes, {} lines, cost {:.1} ms",
        m.sampler.rows.len(),
        m.lines.len(),
        m.sampler.last_cost_ms
    );
    Ok(())
}
