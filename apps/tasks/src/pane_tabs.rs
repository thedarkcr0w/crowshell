//! The detail pane's other tabs for one process: the libraries it has loaded and its network
//! connections. Read when their tab is opened; connections again at every sample.
//!
//! (A process's environment is not shown: Windows documents no way to read another's.)

use crow_render::{Canvas, Rect};
use crow_theme::{ACCENT, FAINT, GREEN, MUTED, TEXT};
use crow_win32::hw::net::{self, Connection};
use crow_win32::hw::proc::{self, Module};

use crate::chrome::{HOVER, PRESSED_BG};
use crate::{Hit, Model, utf16};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tab {
    #[default]
    Overview,
    Modules,
    Network,
}

const LINE_H: f32 = 36.0;

#[derive(Default)]
pub struct State {
    pub tab: Tab,
    /// The process the lists below are of.
    pid: Option<u32>,
    modules: Option<Result<Vec<Module>, String>>,
    connections: Vec<Connection>,
    pub scroll: f32,
}

impl State {
    /// Lines of the open tab: main text, second text, and its state.
    fn lines(&self) -> Vec<(String, String, String)> {
        match self.tab {
            Tab::Overview => Vec::new(),
            Tab::Modules => match &self.modules {
                Some(Ok(m)) => m
                    .iter()
                    .map(|m| {
                        (
                            m.name.clone(),
                            m.path.clone(),
                            crate::list::mem(m.size as u64),
                        )
                    })
                    .collect(),
                _ => Vec::new(),
            },
            Tab::Network => self
                .connections
                .iter()
                .map(|c| {
                    let kind = if c.tcp { "TCP" } else { "UDP" };
                    match c.remote {
                        Some(r) => (
                            r.to_string(),
                            format!("{kind} from {}", c.local),
                            c.state.into(),
                        ),
                        None => (
                            format!("{kind} port {}", c.local.port()),
                            format!("on {}", c.local.ip()),
                            c.state.into(),
                        ),
                    }
                })
                .collect(),
        }
    }
}

impl Model {
    /// The tabs, under the pane's heading: `p` is the pane.
    pub fn pane_tab_rects(&self, p: Rect) -> Vec<(Tab, String, Rect)> {
        if self.single_pid().is_none() {
            return Vec::new();
        }
        let s = &self.pane;
        let count = |n: usize| match n {
            0 => String::new(),
            n => format!(" ({n})"),
        };
        let here = s.pid == self.single_pid();
        let modules = match &s.modules {
            Some(Ok(m)) if here => count(m.len()),
            _ => String::new(),
        };
        let net = if here && s.tab == Tab::Network {
            count(s.connections.len())
        } else {
            String::new()
        };
        let w = (p.w - 32.0 - 8.0) / 3.0;
        [
            (Tab::Overview, "Overview".to_string()),
            (Tab::Modules, format!("Libraries{modules}")),
            (Tab::Network, format!("Network{net}")),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (t, l))| {
            (
                t,
                l,
                Rect::new(p.x + 16.0 + i as f32 * (w + 4.0), p.y + 58.0, w, 28.0),
            )
        })
        .collect()
    }

    /// Opens a tab and reads what it shows.
    pub fn open_pane_tab(&mut self, t: Tab) {
        self.pane.tab = t;
        self.pane.scroll = 0.0;
        self.refresh_pane(true);
    }

    /// Reads the open tab again: everything when the selected process changed.
    pub fn refresh_pane(&mut self, opened: bool) {
        let pid = self.single_pid();
        let other = self.pane.pid != pid;
        if other {
            self.pane.pid = pid;
            self.pane.modules = None;
            self.pane.connections.clear();
            self.pane.scroll = 0.0;
        }
        let Some(pid) = pid else {
            return;
        };
        match self.pane.tab {
            Tab::Overview => {}
            Tab::Modules => {
                if opened || other {
                    self.pane.modules = Some(proc::modules(pid).map_err(|e| e.message()));
                }
            }
            Tab::Network => self.pane.connections = net::connections(pid),
        }
    }

    /// Scrolls the open tab's list; whether the pane took the wheel.
    pub fn wheel_pane(&mut self, p: Rect, x: f32, y: f32, notches: f32) -> bool {
        if self.pane.tab == Tab::Overview || self.single_pid().is_none() || !p.contains(x, y) {
            return false;
        }
        let all = self.pane.lines().len() as f32 * LINE_H;
        let most = (all - (p.h - 170.0)).max(0.0);
        self.pane.scroll = (self.pane.scroll
            - crow_win32::wheel::by(notches, LINE_H * 3.0, p.h - 170.0))
        .clamp(0.0, most);
        true
    }

    /// The tabs, and the list of the one that is open. `area` is where its list goes.
    pub fn draw_pane_tabs(&self, c: &mut Canvas<'_>, p: Rect, area: Rect) {
        let st = &self.st;
        for (t, label, r) in self.pane_tab_rects(p) {
            let on = self.pane.tab == t;
            if on {
                c.fill_round_rect(r, 5.0, PRESSED_BG);
                c.fill_round_rect(
                    Rect::new(r.x + r.w / 2.0 - 10.0, r.bottom() - 3.0, 20.0, 3.0),
                    1.5,
                    ACCENT,
                );
            } else if self.hover == Some(Hit::PaneTab(t)) {
                c.fill_round_rect(r, 5.0, HOVER);
            }
            c.text(
                &utf16(&label),
                &st.small_button,
                r,
                if on { TEXT } else { MUTED },
            );
        }
        if self.pane.tab == Tab::Overview || self.single_pid().is_none() {
            return;
        }
        let lines = if self.pane.pid == self.single_pid() {
            self.pane.lines()
        } else {
            Vec::new()
        };
        if lines.is_empty() {
            let msg = match (self.pane.tab, &self.pane.modules) {
                (Tab::Modules, Some(Err(e))) => format!("Not readable: {e}"),
                (Tab::Modules, _) => "Nothing to show".into(),
                _ => "No connections".into(),
            };
            c.text(
                &utf16(&msg),
                &st.small,
                Rect::new(area.x, area.y + 4.0, area.w, 22.0),
                MUTED,
            );
            return;
        }
        c.clip(area, |c| {
            let mut y = area.y - self.pane.scroll;
            for (a, b, state) in &lines {
                if y + LINE_H >= area.y {
                    let w = 92.0;
                    c.text(
                        &utf16(a),
                        &st.small,
                        Rect::new(area.x, y, area.w - w, 18.0),
                        TEXT,
                    );
                    c.text(
                        &utf16(state),
                        &st.small_r,
                        Rect::new(area.right() - w, y, w, 18.0),
                        if state == "established" { GREEN } else { MUTED },
                    );
                    c.text(
                        &utf16(b),
                        &st.small,
                        Rect::new(area.x, y + 16.0, area.w, 17.0),
                        FAINT,
                    );
                }
                y += LINE_H;
                if y > area.bottom() {
                    break;
                }
            }
        });
    }
}
