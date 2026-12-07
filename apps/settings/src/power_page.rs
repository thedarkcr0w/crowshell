//! Settings > Power: power status, the power plan, when the screen turns off and the PC
//! sleeps, and the session's power actions (sign out, restart and shut down need a second
//! click within 4 seconds).

use std::time::{Duration, Instant};

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, FONT, FONT_ICONS, GREEN, MUTED, RED, TEXT};
use crow_win32::power::{self, Plan, Status, Timeout};

const CONFIRM: Duration = Duration::from_secs(4);
const ROW_H: f32 = 64.0;
const GAP: f32 = 10.0;
const HEAD: f32 = 34.0;

/// Choices for the screen and sleep timeouts, seconds (0: never).
const CHOICES: [(u32, &str); 7] = [
    (60, "1 min"),
    (300, "5 min"),
    (600, "10 min"),
    (900, "15 min"),
    (1800, "30 min"),
    (3600, "1 hour"),
    (0, "Never"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Lock,
    SignOut,
    Sleep,
    Restart,
    ShutDown,
}

const ACTIONS: [(Action, char, &str); 5] = [
    (Action::Lock, '\u{E72E}', "Lock"),
    (Action::SignOut, '\u{F3B1}', "Sign out"),
    (Action::Sleep, '\u{E708}', "Sleep"),
    (Action::Restart, '\u{E777}', "Restart"),
    (Action::ShutDown, '\u{E7E8}', "Shut down"),
];

pub const LINKS: [(&str, &str); 2] = [
    (
        "Power & sleep in Windows Settings",
        "ms-settings:powersleep",
    ),
    ("Advanced power options", "powercfg.cpl"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Plan(usize),
    /// (screen or sleep, seconds)
    Timeout(bool, u32),
    Action(usize),
    Link(usize),
}

struct Styles {
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    pill: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
}

pub struct PowerPage {
    status: Status,
    plans: Vec<Plan>,
    screen: Option<(u32, u32)>,
    sleep: Option<(u32, u32)>,
    armed: Option<(Action, Instant)>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn duration_text(s: u32) -> String {
    match s {
        0 => "Never".into(),
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s if s >= 60 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

impl PowerPage {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let mut p = Self {
            status: Status::default(),
            plans: Vec::new(),
            screen: None,
            sleep: None,
            armed: None,
            st: Styles {
                head: r.text_style(FONT, 13.0, S, Align::Leading)?,
                title: r.text_style(FONT, 13.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                pill: r.text_style(FONT, 12.0, S, Align::Center)?,
                glyph: r.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
        };
        p.refresh();
        Ok(p)
    }

    pub fn refresh(&mut self) {
        self.status = power::status();
        self.plans = power::plans();
        self.screen = power::timeout(Timeout::Screen);
        self.sleep = power::timeout(Timeout::Sleep);
    }

    // Layout, top to bottom: status, plans, screen, sleep, actions, links.
    fn status_rect(area: Rect) -> Rect {
        Rect::new(area.x, area.y, area.w, ROW_H)
    }

    fn plan_rects(&self, area: Rect) -> Vec<Rect> {
        let y0 = area.y + ROW_H + GAP + HEAD;
        (0..self.plans.len())
            .map(|i| Rect::new(area.x, y0 + i as f32 * (48.0 + 6.0), area.w, 48.0))
            .collect()
    }

    fn after_plans(&self, area: Rect) -> f32 {
        area.y + ROW_H + GAP + HEAD + self.plans.len() as f32 * 54.0 + GAP
    }

    fn timeout_row(&self, area: Rect, screen: bool) -> Rect {
        let y = self.after_plans(area) + HEAD + if screen { 0.0 } else { ROW_H + 6.0 };
        Rect::new(area.x, y, area.w, ROW_H)
    }

    fn pills(&self, row: Rect, current: Option<u32>) -> Vec<(u32, String, Rect)> {
        let mut opts: Vec<(u32, String)> =
            CHOICES.iter().map(|(s, l)| (*s, l.to_string())).collect();
        if let Some(c) = current
            && !opts.iter().any(|(s, _)| *s == c)
        {
            // In order by time, "Never" (0) last.
            let at = if c == 0 {
                opts.len()
            } else {
                opts.iter()
                    .position(|(s, _)| *s == 0 || *s > c)
                    .unwrap_or(opts.len())
            };
            opts.insert(at, (c, duration_text(c)));
        }
        let w = 64.0;
        let total = opts.len() as f32 * (w + 4.0) - 4.0;
        let mut x = row.right() - 14.0 - total;
        opts.into_iter()
            .map(|(s, l)| {
                let r = Rect::new(x, row.y + (ROW_H - 30.0) / 2.0, w, 30.0);
                x += w + 4.0;
                (s, l, r)
            })
            .collect()
    }

    fn actions_y(&self, area: Rect) -> f32 {
        self.after_plans(area) + HEAD + 2.0 * (ROW_H + 6.0) + GAP + HEAD
    }

    fn action_rects(&self, area: Rect) -> Vec<Rect> {
        let y = self.actions_y(area);
        let w = (area.w - 4.0 * 8.0) / 5.0;
        (0..ACTIONS.len())
            .map(|i| Rect::new(area.x + i as f32 * (w + 8.0), y, w, 72.0))
            .collect()
    }

    fn link_rects(&self, area: Rect) -> Vec<Rect> {
        let y = self.actions_y(area) + 72.0 + 2.0 * GAP;
        let w = (area.w - 8.0) / 2.0;
        (0..LINKS.len())
            .map(|i| Rect::new(area.x + i as f32 * (w + 8.0), y, w, 40.0))
            .collect()
    }

    pub fn content_height(&self, area: Rect) -> f32 {
        self.actions_y(area) + 72.0 + 2.0 * GAP + 40.0 + 16.0 - area.y
    }

    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        if let Some(i) = self.plan_rects(area).iter().position(|r| r.contains(x, y)) {
            return Some(Hit::Plan(i));
        }
        for screen in [true, false] {
            let row = self.timeout_row(area, screen);
            let cur = if screen { self.screen } else { self.sleep }.map(|t| t.0);
            if let Some((s, _, _)) = self
                .pills(row, cur)
                .into_iter()
                .find(|(_, _, r)| r.contains(x, y))
            {
                return Some(Hit::Timeout(screen, s));
            }
        }
        if let Some(i) = self
            .action_rects(area)
            .iter()
            .position(|r| r.contains(x, y))
        {
            return Some(Hit::Action(i));
        }
        self.link_rects(area)
            .iter()
            .position(|r| r.contains(x, y))
            .map(Hit::Link)
    }

    fn armed(&self, a: Action) -> bool {
        self.armed
            .is_some_and(|(x, t)| x == a && t.elapsed() < CONFIRM)
    }

    /// Applies a click. Returns (message, is error) to show, if any, and whether a disarm
    /// timer is needed.
    pub fn apply(&mut self, hit: Hit) -> (Option<(String, bool)>, bool) {
        let err = |e: crow_win32::Error| Some((format!("Can't do that: {}", e.message()), true));
        match hit {
            Hit::Plan(i) => {
                let Some(p) = self.plans.get(i) else {
                    return (None, false);
                };
                let r = power::set_plan(&p.guid);
                self.refresh();
                (r.err().and_then(err), false)
            }
            Hit::Timeout(screen, s) => {
                let t = if screen {
                    Timeout::Screen
                } else {
                    Timeout::Sleep
                };
                let r = power::set_timeout(t, s);
                self.refresh();
                (r.err().and_then(err), false)
            }
            Hit::Action(i) => {
                let a = ACTIONS[i].0;
                let needs_confirm =
                    matches!(a, Action::SignOut | Action::Restart | Action::ShutDown);
                if needs_confirm && !self.armed(a) {
                    self.armed = Some((a, Instant::now()));
                    return (None, true);
                }
                self.armed = None;
                use crow_win32::session;
                let r = match a {
                    Action::Lock => session::lock(),
                    Action::SignOut => session::sign_out(),
                    Action::Sleep => session::sleep(),
                    Action::Restart => session::restart(),
                    Action::ShutDown => session::shut_down(),
                };
                (r.err().and_then(err), false)
            }
            Hit::Link(_) => (None, false),
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>) {
        // Status.
        let s = Self::status_rect(area);
        c.fill_round_rect(s, 14.0, CARD);
        let (glyph, title, sub) = match (self.status.has_battery, self.status.on_ac) {
            (true, ac) => (
                if ac == Some(true) {
                    "\u{E83E}"
                } else {
                    "\u{E859}"
                },
                format!(
                    "Battery {}%{}",
                    self.status.battery.unwrap_or(0),
                    if self.status.charging {
                        " · charging"
                    } else {
                        ""
                    }
                ),
                if ac == Some(true) {
                    "Plugged in"
                } else {
                    "On battery"
                }
                .to_string(),
            ),
            (false, _) => (
                "\u{E945}",
                "Plugged in".to_string(),
                "This PC has no battery".to_string(),
            ),
        };
        let gr = Rect::new(s.x + 14.0, s.y + 14.0, 36.0, 36.0);
        c.fill_round_rect(gr, 10.0, Color::rgba(48, 209, 88, 0.16));
        c.text(&utf16(glyph), &self.st.glyph, gr, GREEN);
        c.text(
            &utf16(&title),
            &self.st.title,
            Rect::new(s.x + 62.0, s.y + 12.0, s.w - 80.0, 22.0),
            TEXT,
        );
        let sub = if self.status.saver {
            format!("{sub} · battery saver on")
        } else {
            sub
        };
        c.text(
            &utf16(&sub),
            &self.st.sub,
            Rect::new(s.x + 62.0, s.y + 34.0, s.w - 80.0, 18.0),
            MUTED,
        );

        // Plans.
        let y = area.y + ROW_H + GAP;
        c.text(
            &utf16("Power plan"),
            &self.st.head,
            Rect::new(area.x + 4.0, y, area.w, HEAD),
            TEXT,
        );
        for (i, (p, r)) in self.plans.iter().zip(self.plan_rects(area)).enumerate() {
            let hover = hover == Some(Hit::Plan(i));
            c.fill_round_rect(r, 12.0, if hover { CARD_HOVER } else { CARD });
            let dot = Rect::new(r.x + 16.0, r.y + 16.0, 16.0, 16.0);
            c.stroke_ellipse(
                dot.x + 8.0,
                dot.y + 8.0,
                7.0,
                7.0,
                if p.active { ACCENT } else { FAINT },
                1.5,
            );
            if p.active {
                c.fill_ellipse(dot.x + 8.0, dot.y + 8.0, 4.0, 4.0, ACCENT);
            }
            c.text(
                &utf16(&p.name),
                &self.st.title,
                Rect::new(r.x + 44.0, r.y, r.w - 160.0, r.h),
                TEXT,
            );
            if p.active {
                c.text(
                    &utf16("Active"),
                    &self.st.sub,
                    Rect::new(r.right() - 80.0, r.y, 70.0, r.h),
                    GREEN,
                );
            }
        }

        // Screen and sleep.
        let y = self.after_plans(area);
        c.text(
            &utf16("Screen and sleep"),
            &self.st.head,
            Rect::new(area.x + 4.0, y, area.w, HEAD),
            TEXT,
        );
        for screen in [true, false] {
            let row = self.timeout_row(area, screen);
            c.fill_round_rect(row, 12.0, CARD);
            let (title, cur) = if screen {
                ("Turn off the screen after", self.screen)
            } else {
                ("Put the PC to sleep after", self.sleep)
            };
            let pills = self.pills(row, cur.map(|t| t.0));
            let first = pills.first().map_or(row.right(), |p| p.2.x);
            c.text(
                &utf16(title),
                &self.st.title,
                Rect::new(row.x + 18.0, row.y + 12.0, first - row.x - 28.0, 22.0),
                TEXT,
            );
            let sub = match cur {
                Some((ac, dc)) if self.status.has_battery => {
                    format!(
                        "Plugged in: {} · on battery: {}",
                        duration_text(ac),
                        duration_text(dc)
                    )
                }
                Some(_) => "When plugged in".to_string(),
                None => "Not readable".to_string(),
            };
            c.text(
                &utf16(&sub),
                &self.st.sub,
                Rect::new(row.x + 18.0, row.y + 34.0, first - row.x - 28.0, 18.0),
                MUTED,
            );
            for (secs, label, r) in pills {
                let on = cur.is_some_and(|c| c.0 == secs);
                let bg = if on {
                    ACCENT
                } else if hover == Some(Hit::Timeout(screen, secs)) {
                    CARD_HOVER
                } else {
                    Color::rgba(255, 255, 255, 0.06)
                };
                c.fill_round_rect(r, 8.0, bg);
                c.text(
                    &utf16(&label),
                    &self.st.pill,
                    r,
                    if on { TEXT } else { MUTED },
                );
            }
        }

        // Actions.
        let y = self.actions_y(area) - HEAD;
        c.text(
            &utf16("Power"),
            &self.st.head,
            Rect::new(area.x + 4.0, y, area.w, HEAD),
            TEXT,
        );
        for (i, ((a, g, label), r)) in ACTIONS.iter().zip(self.action_rects(area)).enumerate() {
            let armed = self.armed(*a);
            let bg = if armed {
                Color::rgba(255, 69, 58, 0.30)
            } else if hover == Some(Hit::Action(i)) {
                CARD_HOVER
            } else {
                CARD
            };
            c.fill_round_rect(r, 12.0, bg);
            c.text(
                &utf16(&g.to_string()),
                &self.st.glyph,
                Rect::new(r.x, r.y + 10.0, r.w, 26.0),
                if armed { RED } else { TEXT },
            );
            let label = if armed { "Click again" } else { label };
            c.text(
                &utf16(label),
                &self.st.button,
                Rect::new(r.x, r.y + 40.0, r.w, 20.0),
                TEXT,
            );
        }
        for (i, r) in self.link_rects(area).iter().enumerate() {
            let bg = if hover == Some(Hit::Link(i)) {
                CARD_HOVER
            } else {
                CARD
            };
            c.fill_round_rect(*r, 10.0, bg);
            c.text(&utf16(LINKS[i].0), &self.st.button, *r, TEXT);
        }
    }
}
