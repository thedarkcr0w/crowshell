//! The window around the pages, as in Windows 11's Task Manager: the title bar (app name,
//! search box, caption buttons), the navigation rail, the page header with its command bar,
//! the footer and the Run new task flyout.

use crow_render::{Canvas, Color, Rect};
use crow_theme::{ACCENT, FAINT, MUTED, RED, TEXT};

use crate::view::{Item, Page};
use crate::{
    CAP_H, CAP_W, Cmd, FOOT_H, HEAD_H, Hit, Model, NAV_CLOSED, NAV_ITEM_H, NAV_OPEN, PAD, TITLE_H,
    utf16,
};

/// The content layer, a little lighter than the window, under the pages.
pub const LAYER: Color = Color::rgba(255, 255, 255, 0.035);
pub const LAYER_BORDER: Color = Color::rgba(255, 255, 255, 0.07);
pub const HOVER: Color = Color::rgba(255, 255, 255, 0.06);
pub const PRESSED_BG: Color = Color::rgba(255, 255, 255, 0.09);
pub const FIELD: Color = Color::rgba(255, 255, 255, 0.06);
pub const FIELD_BORDER: Color = Color::rgba(255, 255, 255, 0.09);
const FLYOUT: Color = Color::rgba(44, 44, 48, 1.0);

/// One command bar button: what it does, its glyph and label, whether it can be used now and
/// whether it is switched on (toggles).
pub struct Command {
    pub cmd: Cmd,
    pub glyph: char,
    pub label: String,
    pub enabled: bool,
    pub on: bool,
}

impl Model {
    /// Whether the navigation shows its words, in a window so wide: one with little room
    /// keeps them away until they are asked for.
    pub fn nav_shown(&self, width: f32) -> bool {
        match width < crate::NARROW {
            true => self.nav_open_narrow,
            false => self.nav_open,
        }
    }

    pub fn nav_w(&self, width: f32) -> f32 {
        match self.nav_shown(width) {
            true => NAV_OPEN,
            false => NAV_CLOSED,
        }
    }

    /// The content layer right of the navigation.
    pub fn content(&self, size: (f32, f32)) -> Rect {
        let x = self.nav_w(size.0);
        Rect::new(
            x,
            TITLE_H,
            (size.0 - x).max(0.0),
            (size.1 - TITLE_H).max(0.0),
        )
    }

    /// Where a page draws: the content layer without the header and footer.
    pub fn body(&self, size: (f32, f32)) -> Rect {
        let c = self.content(size);
        Rect::new(
            c.x + PAD,
            c.y + HEAD_H,
            (c.w - 2.0 * PAD).max(0.0),
            (c.h - HEAD_H - FOOT_H).max(0.0),
        )
    }

    pub fn caption_rects(size: (f32, f32)) -> [(Rect, Hit); 3] {
        let r = |i: f32| Rect::new(size.0 - (3.0 - i) * CAP_W, 0.0, CAP_W, CAP_H);
        [
            (r(0.0), Hit::Minimize),
            (r(1.0), Hit::Maximize),
            (r(2.0), Hit::CloseWindow),
        ]
    }

    /// The search box, centered in the title bar.
    pub fn search_rect(size: (f32, f32)) -> Rect {
        let w = (size.0 - 2.0 * 3.0 * CAP_W - 80.0).clamp(160.0, 520.0);
        Rect::new(((size.0 - w) / 2.0).max(120.0), 8.0, w, 32.0)
    }

    fn clear_rect(size: (f32, f32)) -> Rect {
        let s = Self::search_rect(size);
        Rect::new(s.right() - 32.0, s.y + 2.0, 28.0, s.h - 4.0)
    }

    fn hamburger_rect() -> Rect {
        Rect::new(4.0, TITLE_H + 2.0, NAV_CLOSED - 8.0, 36.0)
    }

    /// Navigation items: the pages, then Settings at the bottom.
    pub fn nav_rects(&self, size: (f32, f32)) -> Vec<(Page, Rect)> {
        let w = self.nav_w(size.0) - 8.0;
        let mut out: Vec<(Page, Rect)> = Page::NAV
            .iter()
            .enumerate()
            .map(|(i, p)| {
                (
                    *p,
                    Rect::new(
                        4.0,
                        TITLE_H + 46.0 + i as f32 * NAV_ITEM_H,
                        w,
                        NAV_ITEM_H - 4.0,
                    ),
                )
            })
            .collect();
        out.push((
            Page::Settings,
            Rect::new(4.0, size.1 - NAV_ITEM_H - 8.0, w, NAV_ITEM_H - 4.0),
        ));
        out
    }

    /// The command bar of the current page.
    pub fn commands(&self) -> Vec<Command> {
        let sel = self.selected_item();
        let process = sel.is_some_and(Item::ends);
        let armed = sel.is_some_and(|i| self.end_armed.as_ref() == Some(&i.key) && !self.end_tree);
        let run = Command {
            cmd: Cmd::Run,
            glyph: '\u{E710}',
            label: "Run new task".into(),
            enabled: true,
            on: self.run.is_some(),
        };
        let end = Command {
            cmd: Cmd::EndTask,
            glyph: '\u{E711}',
            label: if armed {
                "Click again to end".into()
            } else {
                "End task".into()
            },
            enabled: process,
            on: armed,
        };
        let eff_on = sel.is_some_and(|i| i.efficiency == Some(true));
        let efficiency = Command {
            cmd: Cmd::Efficiency,
            glyph: '\u{EC0A}',
            label: "Efficiency mode".into(),
            enabled: process && sel.is_some_and(|i| i.efficiency.is_some()),
            on: eff_on,
        };
        match self.page {
            Page::Processes => vec![run, end, efficiency],
            Page::Users => vec![run, end],
            Page::Details => vec![
                run,
                end,
                efficiency,
                Command {
                    cmd: Cmd::Tree,
                    glyph: '\u{E8FD}',
                    label: "Process tree".into(),
                    enabled: self.query.trim().is_empty(),
                    on: self.tree,
                },
            ],
            Page::Performance => {
                let mut v = vec![run];
                if self.perf.device == crate::perf_page::Device::Cpu {
                    v.push(Command {
                        cmd: Cmd::Logical,
                        glyph: '\u{E8A9}',
                        label: "Logical processors".into(),
                        enabled: !self.perf.cores.is_empty(),
                        on: self.perf.logical && !self.perf.clocks,
                    });
                    v.push(Command {
                        cmd: Cmd::Clocks,
                        glyph: '\u{EC4A}',
                        label: "Clocks".into(),
                        enabled: true,
                        on: self.perf.clocks,
                    });
                }
                v.push(Command {
                    cmd: Cmd::Copy,
                    glyph: '\u{E8C8}',
                    label: "Copy".into(),
                    enabled: true,
                    on: false,
                });
                v
            }
            Page::Startup => vec![
                run,
                Command {
                    cmd: Cmd::StartupSettings,
                    glyph: '\u{E713}',
                    label: "Startup settings".into(),
                    enabled: true,
                    on: false,
                },
            ],
            Page::Services => vec![
                run,
                Command {
                    cmd: Cmd::OpenServices,
                    glyph: '\u{E8A7}',
                    label: "Open Services".into(),
                    enabled: true,
                    on: false,
                },
            ],
            Page::AppHistory => vec![run],
            Page::Sensors => self.sensors_commands(),
            Page::Settings => Vec::new(),
        }
    }

    /// Command buttons, right-aligned in the page header.
    pub fn command_rects(&self, size: (f32, f32)) -> Vec<(Command, Rect)> {
        let c = self.content(size);
        let y = c.y + (HEAD_H - 34.0) / 2.0;
        let mut x = c.right() - PAD;
        let mut out = Vec::new();
        for cmd in self.commands().into_iter().rev() {
            let w = (12.0
                + 16.0
                + 8.0
                + self.renderer.measure(&utf16(&cmd.label), &self.st.command)
                + 14.0)
                .ceil();
            x -= w;
            out.push((cmd, Rect::new(x, y, w, 34.0)));
            x -= 4.0;
        }
        out.reverse();
        out
    }

    /// The Run new task flyout, under its button.
    fn flyout_rect(&self, size: (f32, f32)) -> Option<Rect> {
        self.run.as_ref()?;
        let anchor = self
            .command_rects(size)
            .into_iter()
            .find(|(c, _)| c.cmd == Cmd::Run)
            .map(|(_, r)| r)?;
        let w = 440.0;
        let x = (anchor.x)
            .min(size.0 - w - 12.0)
            .max(self.nav_w(size.0) + 8.0);
        Some(Rect::new(x, anchor.bottom() + 6.0, w, 170.0))
    }

    fn flyout_parts(&self, size: (f32, f32)) -> Option<(Rect, Rect, Rect, Rect)> {
        let f = self.flyout_rect(size)?;
        let field = Rect::new(f.x + 20.0, f.y + 54.0, f.w - 40.0, 34.0);
        let go = Rect::new(
            f.right() - 20.0 - 90.0,
            f.bottom() - 20.0 - 32.0,
            90.0,
            32.0,
        );
        let admin = Rect::new(go.x - 8.0 - 170.0, go.y, 170.0, 32.0);
        Some((f, field, admin, go))
    }

    pub fn hit_flyout(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        let (f, field, admin, go) = self.flyout_parts(size)?;
        if go.contains(x, y) {
            Some(Hit::RunGo)
        } else if admin.contains(x, y) {
            Some(Hit::RunAdmin)
        } else if field.contains(x, y) || f.contains(x, y) {
            Some(Hit::RunField)
        } else {
            None
        }
    }

    pub fn hit_chrome(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if y < TITLE_H {
            if let Some((_, h)) = Self::caption_rects(size)
                .into_iter()
                .find(|(r, _)| r.contains(x, y))
            {
                return Some(h);
            }
            if !self.query.is_empty() && Self::clear_rect(size).contains(x, y) {
                return Some(Hit::ClearSearch);
            }
            if Self::search_rect(size).contains(x, y) {
                return Some(Hit::Search);
            }
            return None;
        }
        if x < self.nav_w(size.0) {
            if Self::hamburger_rect().contains(x, y) {
                return Some(Hit::Hamburger);
            }
            return self
                .nav_rects(size)
                .into_iter()
                .find(|(_, r)| r.contains(x, y))
                .map(|(p, _)| Hit::Nav(p));
        }
        let c = self.content(size);
        if y < c.y + HEAD_H {
            return self
                .command_rects(size)
                .into_iter()
                .find(|(cmd, r)| cmd.enabled && r.contains(x, y))
                .map(|(cmd, _)| Hit::Cmd(cmd.cmd));
        }
        None
    }

    pub fn draw_chrome(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let st = &self.st;
        // Title bar: app mark and name, search box, caption buttons.
        let mark = Rect::new(16.0, (TITLE_H - 18.0) / 2.0, 18.0, 18.0);
        c.fill_round_rect(mark, 4.0, ACCENT);
        c.text(&utf16("\u{E9D9}"), &st.glyph_small, mark, TEXT);
        c.text(
            &utf16("Tasks"),
            &st.app_title,
            Rect::new(mark.right() + 12.0, 0.0, 120.0, TITLE_H),
            TEXT,
        );
        let s = Self::search_rect(size);
        c.fill_round_rect(s, 6.0, FIELD);
        c.stroke_round_rect(s.inset(0.5, 0.5), 5.5, FIELD_BORDER, 1.0);
        if !self.query.is_empty() {
            c.fill_round_rect(
                Rect::new(s.x + 1.0, s.bottom() - 2.0, s.w - 2.0, 2.0),
                1.0,
                ACCENT,
            );
        }
        c.text(
            &utf16("\u{E721}"),
            &st.glyph,
            Rect::new(s.x + 6.0, s.y, 28.0, s.h),
            MUTED,
        );
        let tr = Rect::new(s.x + 38.0, s.y, s.w - 76.0, s.h);
        if self.query.is_empty() {
            c.text(
                &utf16("Type a name, publisher, or PID to search"),
                &st.search,
                tr,
                FAINT,
            );
        } else {
            let q = utf16(&self.query);
            c.text(&q, &st.search, tr, TEXT);
            if self.run.is_none() {
                let qw = self.renderer.measure(&q, &st.search).min(tr.w);
                c.fill_rect(Rect::new(tr.x + qw + 1.0, s.y + 8.0, 1.5, 16.0), TEXT);
            }
            let cr = Self::clear_rect(size);
            if self.hover == Some(Hit::ClearSearch) {
                c.fill_round_rect(cr, 4.0, HOVER);
            }
            c.text(&utf16("\u{E711}"), &st.glyph_small, cr, MUTED);
        }
        for (r, h) in Self::caption_rects(size) {
            let glyph = match h {
                Hit::Minimize => "\u{E921}",
                Hit::Maximize if self.maximized => "\u{E923}",
                Hit::Maximize => "\u{E922}",
                _ => "\u{E8BB}",
            };
            let hover = self.hover == Some(h);
            if hover {
                c.fill_rect(
                    r,
                    if h == Hit::CloseWindow {
                        Color::rgba(196, 43, 28, 1.0)
                    } else {
                        HOVER
                    },
                );
            }
            c.text(&utf16(glyph), &st.glyph_small, r, TEXT);
        }

        // Navigation.
        let hb = Self::hamburger_rect();
        if self.hover == Some(Hit::Hamburger) {
            c.fill_round_rect(hb, 5.0, HOVER);
        }
        c.text(&utf16("\u{E700}"), &st.glyph_nav, hb, TEXT);
        for (p, r) in self.nav_rects(size) {
            let on = self.page == p;
            if on {
                c.fill_round_rect(r, 5.0, PRESSED_BG);
                c.fill_round_rect(
                    Rect::new(r.x, r.y + (r.h - 16.0) / 2.0, 3.0, 16.0),
                    1.5,
                    ACCENT,
                );
            } else if self.hover == Some(Hit::Nav(p)) {
                c.fill_round_rect(r, 5.0, HOVER);
            }
            let gr = Rect::new(r.x, r.y, NAV_CLOSED - 8.0, r.h);
            c.text(&utf16(&p.glyph().to_string()), &st.glyph_nav, gr, TEXT);
            if self.nav_shown(size.0) {
                c.text(
                    &utf16(p.title()),
                    &st.nav,
                    Rect::new(gr.right() + 2.0, r.y, r.w - gr.w - 8.0, r.h),
                    TEXT,
                );
            }
        }

        // Content layer: a rounded top-left corner, the rest runs off the window edges.
        let ct = self.content(size);
        let layer = Rect::new(ct.x, ct.y, ct.w + 20.0, ct.h + 20.0);
        c.fill_round_rect_on_base(layer, 8.0, LAYER);
        c.stroke_round_rect(layer.inset(0.5, 0.5), 7.5, LAYER_BORDER, 1.0);

        // Page header: title, then the command bar.
        let title_r = Rect::new(ct.x + PAD + 4.0, ct.y, 260.0, HEAD_H);
        c.text(&utf16(self.page.title()), &st.page_title, title_r, TEXT);
        for (cmd, r) in self.command_rects(size) {
            let hover = self.hover == Some(Hit::Cmd(cmd.cmd));
            let danger = cmd.cmd == Cmd::EndTask && cmd.on;
            if danger {
                c.fill_round_rect(r, 5.0, RED.with_alpha(0.85));
            } else if cmd.on {
                c.fill_round_rect(r, 5.0, PRESSED_BG);
            } else if hover {
                c.fill_round_rect(r, 5.0, HOVER);
            }
            let color = if !cmd.enabled {
                FAINT
            } else if cmd.on && !danger {
                ACCENT
            } else {
                TEXT
            };
            c.text(
                &utf16(&cmd.glyph.to_string()),
                &st.glyph,
                Rect::new(r.x + 10.0, r.y, 20.0, r.h),
                if danger { TEXT } else { color },
            );
            c.text(
                &utf16(&cmd.label),
                &st.command,
                Rect::new(r.x + 36.0, r.y, r.w - 40.0, r.h),
                if danger || (cmd.enabled && !cmd.on) {
                    TEXT
                } else {
                    color
                },
            );
        }
    }

    pub fn draw_footer(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let ct = self.content(size);
        let fy = ct.bottom() - FOOT_H;
        c.fill_rect(Rect::new(ct.x, fy, ct.w, 1.0), LAYER_BORDER);
        let s = &self.sampler;
        let note = self.status.clone().unwrap_or_else(|| match self.page {
            Page::Services => self
                .services
                .as_ref()
                .map(|v| v.footer())
                .unwrap_or_default(),
            Page::Startup => self
                .startup
                .as_ref()
                .map(|v| v.footer())
                .unwrap_or_default(),
            Page::AppHistory => {
                "CPU time and disk use since each program started; Windows' own history isn't read"
                    .into()
            }
            Page::Settings => String::new(),
            Page::Sensors => self.sensors.summary(),
            _ => {
                let denied = if s.denied > 0 {
                    format!(" · {} not readable without administrator rights", s.denied)
                } else {
                    String::new()
                };
                format!(
                    "{} processes · {} threads · {} handles{denied}{}",
                    fmt_int(s.rows.len() as u64),
                    fmt_int(s.threads),
                    fmt_int(s.handles),
                    if self.page == Page::Details {
                        self.columns_note(size)
                    } else {
                        String::new()
                    },
                )
            }
        });
        let speed = match self.settings.tasks_update_ms {
            0 => "Updates paused (F5 refreshes)".to_string(),
            ms => format!(
                "Updated every {} s in {:.1} ms",
                ms as f32 / 1000.0,
                s.last_cost_ms
            ),
        };
        let sw = self
            .renderer
            .measure(&utf16(&speed), &self.st.footer)
            .ceil()
            + 8.0;
        c.text(
            &utf16(&note),
            &self.st.footer,
            Rect::new(
                ct.x + PAD + 4.0,
                fy,
                (ct.w - 2.0 * PAD - sw - 16.0).max(0.0),
                FOOT_H,
            ),
            if self.status.is_some() { TEXT } else { MUTED },
        );
        c.text(
            &utf16(&speed),
            &self.st.small_r,
            Rect::new(ct.right() - PAD - sw, fy, sw, FOOT_H),
            FAINT,
        );
    }

    pub fn draw_flyout(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let Some((f, field, admin, go)) = self.flyout_parts(size) else {
            return;
        };
        let st = &self.st;
        c.shadow(f, 8.0, 8.0, 24.0, Color::rgba(0, 0, 0, 0.45));
        c.fill_round_rect(f, 8.0, FLYOUT);
        c.stroke_round_rect(f.inset(0.5, 0.5), 7.5, LAYER_BORDER, 1.0);
        c.text(
            &utf16("Create new task"),
            &st.pane_title,
            Rect::new(f.x + 20.0, f.y + 14.0, f.w - 40.0, 26.0),
            TEXT,
        );
        c.fill_round_rect(field, 5.0, FIELD);
        c.stroke_round_rect(field.inset(0.5, 0.5), 4.5, FIELD_BORDER, 1.0);
        c.fill_round_rect(
            Rect::new(field.x + 1.0, field.bottom() - 2.0, field.w - 2.0, 2.0),
            1.0,
            ACCENT,
        );
        let cmd = self.run.clone().unwrap_or_default();
        let tr = Rect::new(field.x + 12.0, field.y, field.w - 24.0, field.h);
        if cmd.is_empty() {
            c.text(
                &utf16("Program, folder, document or internet address"),
                &st.search,
                tr,
                FAINT,
            );
            c.fill_rect(Rect::new(tr.x, field.y + 9.0, 1.5, 16.0), TEXT);
        } else {
            let q = utf16(&cmd);
            c.text(&q, &st.search, tr, TEXT);
            let qw = self.renderer.measure(&q, &st.search).min(tr.w);
            c.fill_rect(Rect::new(tr.x + qw + 1.0, field.y + 9.0, 1.5, 16.0), TEXT);
        }
        c.text(
            &utf16("Enter runs it · Ctrl+Enter runs it as administrator · Esc closes"),
            &st.small,
            Rect::new(f.x + 20.0, field.bottom() + 4.0, f.w - 40.0, 22.0),
            MUTED,
        );
        let button = |c: &mut Canvas<'_>, r: Rect, label: &str, primary: bool, hover: bool| {
            let bg = match (primary, hover) {
                (true, false) => ACCENT,
                (true, true) => ACCENT.with_alpha(0.85),
                (false, false) => FIELD,
                (false, true) => PRESSED_BG,
            };
            c.fill_round_rect(r, 5.0, bg);
            c.text(&utf16(label), &st.button, r, TEXT);
        };
        button(
            c,
            admin,
            "Run as administrator",
            false,
            self.hover == Some(Hit::RunAdmin),
        );
        button(c, go, "Run", true, self.hover == Some(Hit::RunGo));
    }
}

/// "152,331".
pub fn fmt_int(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn groups_thousands() {
        assert_eq!(super::fmt_int(0), "0");
        assert_eq!(super::fmt_int(999), "999");
        assert_eq!(super::fmt_int(152_331), "152,331");
        assert_eq!(super::fmt_int(1_000_000), "1,000,000");
    }
}
