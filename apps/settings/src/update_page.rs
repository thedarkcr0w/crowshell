//! Settings > Windows Update: the updates waiting to install and the update history, read
//! through the Windows Update Agent (`crow_win32::updates`) on a worker thread. Installing
//! needs administrator rights and Windows Update's own UI, which the buttons open.
//!
//! The history comes first (it is local and quick); the search for pending updates asks
//! Windows Update and can take a minute, and fills in when it is done.

use std::sync::mpsc::{Receiver, channel};

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_ICONS, GREEN, MUTED, RED, TEXT};
use crow_win32::Win;
use crow_win32::updates::{self, Outcome, Past, Pending};

/// Posted by the worker with each part it read.
pub const READY: u32 = crow_win32::msg::WM_APP + 43;

const ROW_H: f32 = 52.0;
const GAP: f32 = 6.0;
const HEAD: f32 = 36.0;
const TOP_H: f32 = 72.0;
const HISTORY_MAX: i32 = 300;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Check,
    Open,
}

enum Msg {
    History(Result<Vec<Past>, String>),
    Pending(Result<Vec<Pending>, String>),
}

struct Styles {
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    value: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
}

pub struct UpdatePage {
    history: Option<Result<Vec<Past>, String>>,
    pending: Option<Result<Vec<Pending>, String>>,
    rx: Option<Receiver<Msg>>,
    win: Option<Win>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The same update shows up many times (Defender's definitions several times a day, Store
/// app runtimes): keep the newest entry of each, versions aside.
fn collapse(history: Vec<Past>) -> Vec<Past> {
    let mut seen: Vec<String> = Vec::new();
    history
        .into_iter()
        .filter(|p| {
            let key = p
                .title
                .split(" (Version")
                .next()
                .unwrap_or(&p.title)
                .to_string();
            if seen.contains(&key) {
                return false;
            }
            seen.push(key);
            true
        })
        .collect()
}

fn size_text(b: u64) -> String {
    let mb = b as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{:.0} MB", mb.max(1.0))
    }
}

impl UpdatePage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let mut p = Self {
            history: None,
            pending: None,
            rx: None,
            win,
            st: Styles {
                head: r.text_style(FONT, 13.0, S, Align::Leading)?,
                title: r.text_style(FONT, 12.5, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                value: r.text_style(FONT, 11.5, N, Align::Trailing)?,
                glyph: r.text_style(FONT_ICONS, 20.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
        };
        p.check();
        Ok(p)
    }

    /// Reads the history, then searches for pending updates (on the worker when there is a
    /// window; for snapshots only the history, right away).
    pub fn check(&mut self) {
        self.pending = None;
        match self.win {
            Some(win) => {
                let (tx, rx) = channel();
                self.rx = Some(rx);
                let _ = std::thread::Builder::new()
                    .name("settings-updates".into())
                    .spawn(move || {
                        let _com = crow_win32::com::init_sta();
                        let h = updates::history(HISTORY_MAX).map_err(|e| e.message());
                        if tx.send(Msg::History(h)).is_err() {
                            return;
                        }
                        win.post(READY, 0, 0);
                        let p = updates::pending().map_err(|e| e.message());
                        let _ = tx.send(Msg::Pending(p));
                        win.post(READY, 0, 0);
                    });
            }
            None => {
                let _com = crow_win32::com::init_sta();
                self.history = Some(
                    updates::history(HISTORY_MAX)
                        .map(collapse)
                        .map_err(|e| e.message()),
                );
            }
        }
    }

    pub fn poll(&mut self) {
        let msgs: Vec<Msg> = self
            .rx
            .as_ref()
            .map(|r| r.try_iter().collect())
            .unwrap_or_default();
        for m in msgs {
            match m {
                Msg::History(h) => self.history = Some(h.map(collapse)),
                Msg::Pending(p) => self.pending = Some(p),
            }
        }
    }

    pub fn apply(&mut self, hit: Hit) -> Option<(String, bool)> {
        match hit {
            Hit::Check => {
                if self.pending.is_some() || self.win.is_none() {
                    self.check();
                }
                None
            }
            Hit::Open => crow_win32::shell::open("ms-settings:windowsupdate")
                .err()
                .map(|e| (format!("Can't open Windows Update: {}", e.message()), true)),
        }
    }

    fn top(area: Rect) -> Rect {
        Rect::new(area.x, area.y, area.w, TOP_H)
    }

    fn buttons(area: Rect) -> (Rect, Rect) {
        let t = Self::top(area);
        let open = Rect::new(
            t.right() - 14.0 - 170.0,
            t.y + (TOP_H - 34.0) / 2.0,
            170.0,
            34.0,
        );
        let check = Rect::new(open.x - 8.0 - 130.0, open.y, 130.0, 34.0);
        (check, open)
    }

    fn pending_list(&self) -> &[Pending] {
        match &self.pending {
            Some(Ok(v)) => v,
            _ => &[],
        }
    }

    fn history_list(&self) -> &[Past] {
        match &self.history {
            Some(Ok(v)) => v,
            _ => &[],
        }
    }

    fn history_y(&self, area: Rect) -> f32 {
        let n = self.pending_list().len().max(1) as f32;
        area.y + TOP_H + GAP + HEAD + n * (ROW_H + GAP) + GAP
    }

    pub fn content_height(&self, area: Rect) -> f32 {
        let n = self.history_list().len().max(1) as f32;
        self.history_y(area) + HEAD + n * (ROW_H + GAP) + 16.0 - area.y
    }

    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        let (check, open) = Self::buttons(area);
        if check.contains(x, y) {
            Some(Hit::Check)
        } else if open.contains(x, y) {
            Some(Hit::Open)
        } else {
            None
        }
    }

    fn row(&self, c: &mut Canvas<'_>, r: Rect, title: &str, sub: &str, right: &str, color: Color) {
        c.fill_round_rect(r, 10.0, CARD);
        c.text(
            &utf16(title),
            &self.st.title,
            Rect::new(r.x + 16.0, r.y + 7.0, r.w - 200.0, 20.0),
            TEXT,
        );
        c.text(
            &utf16(sub),
            &self.st.sub,
            Rect::new(r.x + 16.0, r.y + 27.0, r.w - 200.0, 18.0),
            MUTED,
        );
        c.text(
            &utf16(right),
            &self.st.value,
            Rect::new(r.right() - 190.0, r.y, 176.0, r.h),
            color,
        );
    }

    pub fn draw(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>) {
        // State and buttons.
        let t = Self::top(area);
        c.fill_round_rect(t, 14.0, CARD);
        let g = Rect::new(t.x + 16.0, t.y + 16.0, 40.0, 40.0);
        let (glyph, color, title, sub) = match (&self.pending, self.win.is_some()) {
            (None, true) => (
                '\u{E895}',
                ACCENT,
                "Checking for updates…".to_string(),
                "Asking Windows Update; this can take a minute".to_string(),
            ),
            (None, false) => (
                '\u{E895}',
                ACCENT,
                "Windows Update".to_string(),
                "Updates are checked when the page opens".to_string(),
            ),
            (Some(Ok(v)), _) if v.is_empty() => (
                '\u{E930}',
                GREEN,
                "You're up to date".to_string(),
                "No updates are waiting".to_string(),
            ),
            (Some(Ok(v)), _) => (
                '\u{E7BA}',
                AMBER,
                format!(
                    "{} update{} available",
                    v.len(),
                    if v.len() == 1 { "" } else { "s" }
                ),
                "Install them in Windows Update (needs administrator rights)".to_string(),
            ),
            (Some(Err(e)), _) => (
                '\u{E783}',
                RED,
                "Couldn't check for updates".to_string(),
                e.clone(),
            ),
        };
        c.fill_round_rect(g, 12.0, color.with_alpha(0.18));
        c.text(&utf16(&glyph.to_string()), &self.st.glyph, g, color);
        let (check, open) = Self::buttons(area);
        c.text(
            &utf16(&title),
            &self.st.head,
            Rect::new(
                g.right() + 14.0,
                t.y + 14.0,
                check.x - g.right() - 24.0,
                24.0,
            ),
            TEXT,
        );
        c.text(
            &utf16(&sub),
            &self.st.sub,
            Rect::new(
                g.right() + 14.0,
                t.y + 38.0,
                check.x - g.right() - 24.0,
                18.0,
            ),
            MUTED,
        );
        let busy = self.pending.is_none() && self.win.is_some();
        c.fill_round_rect(
            check,
            8.0,
            if hover == Some(Hit::Check) && !busy {
                CARD_HOVER
            } else {
                Color::rgba(255, 255, 255, 0.08)
            },
        );
        c.text(
            &utf16(if busy { "Checking…" } else { "Check again" }),
            &self.st.button,
            check,
            if busy { FAINT } else { TEXT },
        );
        c.fill_round_rect(
            open,
            8.0,
            if hover == Some(Hit::Open) {
                ACCENT
            } else {
                Color::rgba(10, 132, 255, 0.8)
            },
        );
        c.text(&utf16("Open Windows Update"), &self.st.button, open, TEXT);

        // Pending.
        let mut y = t.bottom() + GAP;
        c.text(
            &utf16("Waiting to install"),
            &self.st.head,
            Rect::new(area.x + 4.0, y, area.w, HEAD),
            TEXT,
        );
        y += HEAD;
        if self.pending_list().is_empty() {
            let msg = match &self.pending {
                None if self.win.is_none() => "Checked when the page opens",
                None => "Checking…",
                Some(Err(_)) => "Unavailable",
                _ => "Nothing waiting",
            };
            c.fill_round_rect(Rect::new(area.x, y, area.w, ROW_H), 10.0, CARD);
            c.text(
                &utf16(msg),
                &self.st.sub,
                Rect::new(area.x + 16.0, y, area.w - 32.0, ROW_H),
                FAINT,
            );
        }
        for p in self.pending_list() {
            let sub = match (&p.kb, p.size) {
                (Some(kb), Some(s)) => format!("{kb} · {}", size_text(s)),
                (Some(kb), None) => kb.clone(),
                (None, Some(s)) => size_text(s),
                (None, None) => String::new(),
            };
            let state = if p.downloaded {
                "Downloaded"
            } else {
                "Not downloaded"
            };
            self.row(
                c,
                Rect::new(area.x, y, area.w, ROW_H),
                &p.title,
                &sub,
                state,
                MUTED,
            );
            y += ROW_H + GAP;
        }

        // History.
        let y0 = self.history_y(area);
        c.text(
            &utf16("Update history"),
            &self.st.head,
            Rect::new(area.x + 4.0, y0, area.w, HEAD),
            TEXT,
        );
        let mut y = y0 + HEAD;
        if self.history_list().is_empty() {
            let msg = match &self.history {
                None => "Reading…".to_string(),
                Some(Err(e)) => format!("Unavailable: {e}"),
                _ => "No updates installed yet".to_string(),
            };
            c.fill_round_rect(Rect::new(area.x, y, area.w, ROW_H), 10.0, CARD);
            c.text(
                &utf16(&msg),
                &self.st.sub,
                Rect::new(area.x + 16.0, y, area.w - 32.0, ROW_H),
                FAINT,
            );
        }
        for p in self.history_list() {
            let date = p
                .date
                .and_then(crow_win32::clock::from_file_time)
                .map(|t| String::from_utf16_lossy(&t.date_short()))
                .unwrap_or_default();
            let (result, color) = match p.outcome {
                Outcome::Succeeded => ("Installed", GREEN),
                Outcome::Failed => ("Failed", RED),
                Outcome::Cancelled => ("Cancelled", MUTED),
                Outcome::Other => ("Finished with notes", AMBER),
            };
            self.row(
                c,
                Rect::new(area.x, y, area.w, ROW_H),
                &p.title,
                &date,
                result,
                color,
            );
            y += ROW_H + GAP;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::collapse;
    use crow_win32::updates::{Outcome, Past};

    fn p(t: &str) -> Past {
        Past {
            title: t.into(),
            date: None,
            outcome: Outcome::Succeeded,
        }
    }

    #[test]
    fn definition_updates_collapse_to_the_newest() {
        let h = vec![
            p(
                "Security Intelligence Update for Microsoft Defender Antivirus - KB2267602 (Version 1.2)",
            ),
            p("2026-12 Cumulative Update for Windows 11 (KB5040442)"),
            p("9NRZT3Q9R3DL-Microsoft.WindowsAppRuntime.2"),
            p("9NRZT3Q9R3DL-Microsoft.WindowsAppRuntime.2"),
            p(
                "Security Intelligence Update for Microsoft Defender Antivirus - KB2267602 (Version 1.1)",
            ),
        ];
        let c = collapse(h);
        assert_eq!(c.len(), 3);
        assert!(c[0].title.ends_with("1.2)"));
    }
}
