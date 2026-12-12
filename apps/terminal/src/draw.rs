//! Drawing the window: tabs, panes and their text.
//!
//! In software: a terminal is open all day, and the GPU's driver alone would take more memory
//! than everything else in it. What a program writes is drawn line by line, so typing costs
//! next to nothing.

use crow_config::terminal::Cursor;
use crow_render::{Canvas, Color, Rect};
use crow_theme::{window as wt, *};

use crate::model::{Fonts, Hit, Model, Pane, back_chip, grid_origin, scroll_track, thumb};
use crate::over::Over;

use crate::vt::{
    BOLD, Cell, Color as VtColor, DIM, HIDDEN, ITALIC, OVERLINE, Progress, Rgb, STRIKE, Shape,
    Term, UNDER_CURLY, UNDER_DOTTED, UNDER_DOUBLE, UNDERLINE,
};
use crate::{TAB_H, utf16, widths};

/// A filled part of a cell: x, y, width, height as fractions of the cell.
type Part = (f32, f32, f32, f32);

fn rgb(c: Rgb) -> Color {
    Color::rgba(c.0, c.1, c.2, 1.0)
}

/// Quadrant and half blocks drawn as rectangles, so pictures made of them have no seams.
/// Returns the filled parts as fractions (x, y, w, h) of the cell, and the opacity.
fn block_parts(ch: char) -> Option<(&'static [Part], f32)> {
    const FULL: &[Part] = &[(0.0, 0.0, 1.0, 1.0)];
    const E: f32 = 0.125;
    Some(match ch {
        '█' => (FULL, 1.0),
        '▀' => (&[(0.0, 0.0, 1.0, 0.5)], 1.0),
        '▁' => (&[(0.0, 7.0 * E, 1.0, E)], 1.0),
        '▂' => (&[(0.0, 6.0 * E, 1.0, 2.0 * E)], 1.0),
        '▃' => (&[(0.0, 5.0 * E, 1.0, 3.0 * E)], 1.0),
        '▄' => (&[(0.0, 0.5, 1.0, 0.5)], 1.0),
        '▅' => (&[(0.0, 3.0 * E, 1.0, 5.0 * E)], 1.0),
        '▆' => (&[(0.0, 2.0 * E, 1.0, 6.0 * E)], 1.0),
        '▇' => (&[(0.0, E, 1.0, 7.0 * E)], 1.0),
        '▉' => (&[(0.0, 0.0, 7.0 * E, 1.0)], 1.0),
        '▊' => (&[(0.0, 0.0, 6.0 * E, 1.0)], 1.0),
        '▋' => (&[(0.0, 0.0, 5.0 * E, 1.0)], 1.0),
        '▌' => (&[(0.0, 0.0, 0.5, 1.0)], 1.0),
        '▍' => (&[(0.0, 0.0, 3.0 * E, 1.0)], 1.0),
        '▎' => (&[(0.0, 0.0, 2.0 * E, 1.0)], 1.0),
        '▏' => (&[(0.0, 0.0, E, 1.0)], 1.0),
        '▐' => (&[(0.5, 0.0, 0.5, 1.0)], 1.0),
        '▔' => (&[(0.0, 0.0, 1.0, E)], 1.0),
        '▕' => (&[(7.0 * E, 0.0, E, 1.0)], 1.0),
        '░' => (FULL, 0.25),
        '▒' => (FULL, 0.5),
        '▓' => (FULL, 0.75),
        '▖' => (&[(0.0, 0.5, 0.5, 0.5)], 1.0),
        '▗' => (&[(0.5, 0.5, 0.5, 0.5)], 1.0),
        '▘' => (&[(0.0, 0.0, 0.5, 0.5)], 1.0),
        '▝' => (&[(0.5, 0.0, 0.5, 0.5)], 1.0),
        '▙' => (&[(0.0, 0.0, 0.5, 1.0), (0.5, 0.5, 0.5, 0.5)], 1.0),
        '▛' => (&[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 0.5)], 1.0),
        '▜' => (&[(0.5, 0.0, 0.5, 1.0), (0.0, 0.0, 0.5, 0.5)], 1.0),
        '▟' => (&[(0.5, 0.0, 0.5, 1.0), (0.0, 0.5, 0.5, 0.5)], 1.0),
        '▚' => (&[(0.0, 0.0, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)], 1.0),
        '▞' => (&[(0.5, 0.0, 0.5, 0.5), (0.0, 0.5, 0.5, 0.5)], 1.0),
        _ => return None,
    })
}

/// Characters drawn with the terminal's own font when it has them, one column each: letters,
/// punctuation, lines and Braille. (Others may need another font, or be emoji.)
fn needs_no_layout(c: char) -> bool {
    matches!(
        c as u32,
        0x20..=0x7E
            | 0xA1..=0x24F
            | 0x370..=0x52F
            | 0x2010..=0x2027
            | 0x2030..=0x203B
            | 0x2500..=0x257F
            | 0x2800..=0x28FF
    )
}

/// Characters that fonts with ligatures draw together.
fn joins_others(c: char) -> bool {
    "-=<>!|&+*/:.~#%^?_\\$@".contains(c)
}

impl Model {
    /// Draws what is in `area` (the rest is clipped away).
    pub fn draw(&mut self, c: &mut Canvas<'_>, area: Rect) {
        c.clear(if self.opaque {
            wt::BASE_OPAQUE
        } else {
            wt::base()
        });
        crow_ui::glass::sheen(c);
        if area.y < TAB_H && !self.fullscreen {
            self.draw_tabs(c);
        }
        let places = self.places();
        let several = places.len() > 1;
        for (id, place) in places {
            if !place.overlaps(&area) {
                continue;
            }
            let Some(p) = self.pane_of(id) else { continue };
            let active = self.tab().is_some_and(|t| t.active == id);
            let bg = match p.term.own_background() {
                Some(c) => rgb(c).with_alpha(p.look.alpha.max(0.85)),
                None => rgb(p.look.bg).with_alpha(p.look.alpha),
            };
            c.fill_round_rect_on_base(place, 12.0, bg);
            let edge = match several && active {
                true => ACCENT.with_alpha(0.8),
                false => wt::BORDER,
            };
            c.stroke_round_rect(place.inset(0.5, 0.5), 11.5, edge, 1.0);
            c.clip(place.inset(1.0, 1.0), |c| {
                self.draw_grid(c, area, place, p, active)
            });
            if p.flash.is_some() {
                let light = Color::rgba(255, 255, 255, 0.07);
                c.fill_round_rect(place, 12.0, light);
            }
            if p.offset > 0 {
                self.draw_scroll_hint(c, place, p);
            }
        }
        self.draw_over(c);
    }

    fn draw_caption(&self, c: &mut Canvas<'_>) {
        for (r, h) in self.caption_rects() {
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
                        Color::rgba(255, 255, 255, 0.08)
                    },
                );
            }
            c.text(
                &utf16(glyph),
                &self.glyph_small,
                r,
                if hover || self.focused { TEXT } else { FAINT },
            );
        }
    }

    fn draw_tabs(&self, c: &mut Canvas<'_>) {
        self.draw_caption(c);
        for (i, t) in self.tabs.iter().enumerate() {
            let r = self.tab_rect(i);
            let active = i == self.active;
            let hover = matches!(self.hover, Some(Hit::Tab(h) | Hit::Close(h)) if h == i);
            let own = t.color.map(rgb);
            if let Some(own) = own {
                let a = if active { 0.30 } else { 0.16 };
                c.fill_round_rect(r, 10.0, own.with_alpha(a));
            }
            if active {
                c.fill_round_rect(r, 10.0, Color::rgba(255, 255, 255, 0.10));
                c.stroke_round_rect(r.inset(0.5, 0.5), 9.5, wt::BORDER, 1.0);
                c.fill_round_rect(
                    Rect::new(r.x + 14.0, r.bottom() - 3.0, 18.0, 3.0),
                    1.5,
                    own.unwrap_or(ACCENT),
                );
            } else if hover {
                c.fill_round_rect(r, 10.0, Color::rgba(255, 255, 255, 0.05));
            }
            self.draw_progress(c, r, t.progress());
            let pane = t.pane();
            let glyph = pane
                .profile
                .and_then(|p| self.profiles.get(p))
                .map_or('\u{E756}', |p| p.glyph);
            let gc = if pane.exited {
                FAINT
            } else if active {
                own.unwrap_or(ACCENT)
            } else {
                MUTED
            };
            c.text(
                &utf16(&glyph.to_string()),
                &self.glyph,
                Rect::new(r.x + 8.0, r.y, 28.0, r.h),
                gc,
            );
            let show_close = active || hover;
            let tw = r.w - 40.0 - if show_close { 28.0 } else { 8.0 };
            c.text(
                &utf16(&t.title()),
                if active { &self.ui_bold } else { &self.ui },
                Rect::new(r.x + 36.0, r.y, tw, r.h),
                if active { TEXT } else { MUTED },
            );
            if t.activity && !active {
                c.fill_ellipse(r.right() - 16.0, r.y + r.h / 2.0, 3.0, 3.0, ACCENT);
            } else if show_close {
                let cr = self.close_rect(i);
                if self.hover == Some(Hit::Close(i)) {
                    c.fill_round_rect(cr, 6.0, Color::rgba(255, 255, 255, 0.12));
                }
                c.text(&utf16("\u{E711}"), &self.glyph_small, cr, MUTED);
            }
        }
        for (rect, glyph, hit) in [
            (self.new_rect(), "\u{E710}", Hit::New),
            (self.profiles_rect(), "\u{E70D}", Hit::Profiles),
        ] {
            if self.hover == Some(hit) {
                c.fill_round_rect(rect, 8.0, Color::rgba(255, 255, 255, 0.10));
            }
            let style = if hit == Hit::New {
                &self.glyph
            } else {
                &self.glyph_small
            };
            c.text(&utf16(glyph), style, rect, MUTED);
        }
    }

    /// How far what runs in a tab is, along its bottom.
    fn draw_progress(&self, c: &mut Canvas<'_>, r: Rect, p: Progress) {
        let (part, color) = match p {
            Progress::None => return,
            Progress::Done(n) => (f32::from(n) / 100.0, GREEN),
            Progress::Failed => (1.0, RED),
            Progress::Busy => (1.0, AMBER.with_alpha(0.6)),
        };
        let line = Rect::new(r.x + 10.0, r.bottom() - 1.5, r.w - 20.0, 1.5);
        c.fill_rect(line, Color::rgba(255, 255, 255, 0.08));
        c.fill_rect(Rect::new(line.x, line.y, line.w * part, line.h), color);
    }

    fn draw_grid(&self, c: &mut Canvas<'_>, area: Rect, place: Rect, p: &Pane, active: bool) {
        let (ox, oy) = grid_origin(place);
        let f = &*p.fonts;
        let (cw, ch) = (f.cell_w, f.cell_h);
        let (cols, rows) = p.term.size();
        let first_line = p.term.screen_line() - p.offset.min(p.term.back());
        let finds = match &self.over {
            Over::Find(f) if f.pane == p.id => &f.found[..],
            _ => &[],
        };
        let find_at = match &self.over {
            Over::Find(f) => f.at,
            _ => 0,
        };
        // Lines are drawn over each other's edges: the ones next to the area, too.
        let row = |y: f32| ((y - oy) / ch).floor() as isize;
        let first = (row(area.y) - 1).clamp(0, rows as isize) as usize;
        let last = (row(area.bottom()) + 2).clamp(0, rows as isize) as usize;
        for y in first..last {
            let n = first_line + y;
            let line = p.term.line(n);
            let line = &*line;
            let ry = oy + y as f32 * ch;
            // Backgrounds, merged per run of the same color.
            let mut x = 0;
            while x < line.len() {
                let (_, bg) = p.term.cell_colors(&line[x]);
                let start = x;
                while x < line.len() && p.term.cell_colors(&line[x]).1 == bg {
                    x += 1;
                }
                if let Some(bg) = bg {
                    c.fill_rect(
                        self.snapped(ox + start as f32 * cw, ry, (x - start) as f32 * cw, ch),
                        rgb(bg),
                    );
                }
            }
            let cells = |from: usize, to: usize| {
                Rect::new(
                    ox + from as f32 * cw,
                    ry,
                    to.saturating_sub(from) as f32 * cw,
                    ch,
                )
            };
            if let Some((from, to)) = p.selection.and_then(|s| s.of_line(n, cols)) {
                c.fill_rect(cells(from, to), ACCENT.with_alpha(0.38));
            }
            // Where the keyboard is, in mark mode.
            if let Some(s) = p.selection.filter(|s| p.marking && s.to.0 == n) {
                let r = cells(s.to.1, s.to.1 + 1);
                c.stroke_round_rect(r.inset(0.5, 0.5), 1.0, ACCENT, 1.0);
            }
            let begin = finds.partition_point(|m| m.1.0 < n);
            for (i, m) in finds.iter().enumerate().skip(begin) {
                if m.0.0 > n {
                    break;
                }
                let from = if m.0.0 == n { m.0.1 } else { 0 };
                let to = if m.1.0 == n { m.1.1 + 1 } else { cols };
                let a = if i == find_at { 0.75 } else { 0.32 };
                c.fill_rect(cells(from, to), AMBER.with_alpha(a));
            }
            self.draw_line_text(c, &p.term, f, line, ox, ry);
            if let Some((id, a, b)) = self.link
                && id == p.id
                && (a.0..=b.0).contains(&n)
            {
                let from = if a.0 == n { a.1 } else { 0 };
                let to = if b.0 == n { b.1 + 1 } else { line.len() };
                let r = cells(from, to);
                let uy = r.bottom() - 2.5;
                c.line((r.x, uy), (r.right(), uy), TEXT, 1.0);
            }
        }
        let marking = p.marking && p.selection.is_some();
        if p.offset == 0 && p.term.modes.cursor_visible && !p.exited && !marking {
            let hidden = self.dark && active && self.focused;
            let (r, col) = p.term.cursor;
            let wide = p.term.view_line(r, 0).get(col).is_some_and(|c| c.wide == 1);
            let w = if wide { 2.0 * cw } else { cw };
            let rect = Rect::new(ox + col as f32 * cw, oy + r as f32 * ch, w, ch);
            if !hidden {
                self.draw_cursor(c, p, rect, active);
            }
        }
    }

    /// The cursor: a soft accent block (or as set), outlined where one doesn't type.
    fn draw_cursor(&self, c: &mut Canvas<'_>, p: &Pane, r: Rect, active: bool) {
        let color = match p.term.own_cursor() {
            Some(c) => rgb(c),
            None if p.look.own => ACCENT,
            None => rgb(p.look.cursor),
        };
        let shape = match p.term.modes.shape {
            Shape::Own => self.cfg.cursor,
            Shape::Block => Cursor::Block,
            Shape::Underline => Cursor::Underline,
            Shape::Bar => Cursor::Bar,
        };
        if !self.focused || !active {
            c.stroke_round_rect(r.inset(0.5, 0.5), 2.0, color, 1.0);
            return;
        }
        match shape {
            Cursor::Block => c.fill_round_rect(r, 2.0, color.with_alpha(0.75)),
            Cursor::Hollow => c.stroke_round_rect(r.inset(0.5, 0.5), 2.0, color, 1.0),
            Cursor::Bar => c.fill_rect(self.snapped(r.x, r.y, 2.0, r.h), color),
            Cursor::Underline => {
                c.fill_rect(self.snapped(r.x, r.bottom() - 2.5, r.w, 2.5), color);
            }
        }
    }

    fn draw_line_text(
        &self,
        c: &mut Canvas<'_>,
        t: &Term,
        f: &Fonts,
        line: &[Cell],
        ox: f32,
        ry: f32,
    ) {
        let (cw, ch) = (f.cell_w, f.cell_h);
        let mut x = 0;
        while x < line.len() {
            let cell = line[x];
            if cell.wide == 2 || cell.attr.flags & HIDDEN != 0 {
                x += 1;
                continue;
            }
            let (fg, _) = t.cell_colors(&cell);
            let alpha = if cell.attr.flags & DIM != 0 { 0.6 } else { 1.0 };
            let color = rgb(fg).with_alpha(alpha);
            let cx = ox + x as f32 * cw;
            if let Some((parts, a)) = block_parts(cell.ch) {
                for &(px, py, pw, ph) in parts {
                    c.fill_rect(
                        self.snapped(cx + px * cw, ry + py * ch, pw * cw, ph * ch),
                        color.with_alpha(alpha * a),
                    );
                }
                x += 1;
                continue;
            }
            let bold = cell.attr.flags & BOLD != 0;
            let italic = cell.attr.flags & ITALIC != 0;
            let style = if bold { &f.bold } else { &f.mono };
            let font = &f.runs[usize::from(bold) + 2 * usize::from(italic)];
            let plain = |x: usize| {
                line.get(x).is_some_and(|n| {
                    n.attr == cell.attr
                        && n.wide == 0
                        && needs_no_layout(n.ch)
                        && (n.ch.is_ascii() || line.get(x + 1).is_none_or(|m| !widths::joins(m.ch)))
                })
            };
            if let Some(font) = font {
                let start = x;
                while plain(x) && font.has(line[x].ch) {
                    x += 1;
                }
                let run = &line[start..x];
                if !run.is_empty() {
                    let w = run.len() as f32 * cw;
                    if run.iter().any(|n| n.ch != ' ') {
                        let chars = run.iter().map(|n| n.ch);
                        let pairs = run.windows(2);
                        let ligatures = self.cfg.ligatures
                            && pairs
                                .into_iter()
                                .any(|p| p.iter().all(|c| joins_others(c.ch)));
                        if ligatures {
                            let text: String = chars.collect();
                            let r = Rect::new(cx, ry, w + 2.0 * cw, ch);
                            c.text(&utf16(&text), style, r, color);
                        } else if run.iter().all(|n| n.ch.is_ascii()) {
                            c.mono_text(chars, font, cx, (ry, ch), color);
                        } else {
                            // Lines are taller than a row; they end at its edge.
                            c.clip(Rect::new(cx, ry, w + cw, ch), |c| {
                                c.mono_text(chars, font, cx, (ry, ch), color)
                            });
                        }
                    }
                    self.decorate(c, t, &cell, (cx, ry, w, ch), color);
                    continue;
                }
            }
            if !cell.ch.is_ascii() || cell.wide == 1 {
                let w = if cell.wide == 1 { 2 } else { 1 };
                // Marks that follow are drawn onto it (they have cells of their own).
                let mut text = match t.cluster(cell.ch) {
                    Some(s) => s.to_string(),
                    None => cell.ch.to_string(),
                };
                let mut next = x + w;
                while let Some(n) = line.get(next).filter(|n| widths::joins(n.ch)) {
                    text.push(n.ch);
                    next += n.wide.max(1) as usize;
                }
                let room = (next - x) as f32 * cw;
                let units = utf16(&text);
                let over = cell.wide == 0
                    && *f.oversize.borrow_mut().entry(cell.ch).or_insert_with(|| {
                        self.renderer.measure(&utf16(&cell.ch.to_string()), style) > cw * 1.25
                    });
                if over {
                    let at = Rect::new(cx - cw * 0.5, ry, room + cw, ch);
                    c.text(&units, &f.small, at, color);
                } else {
                    c.text(&units, style, Rect::new(cx, ry, room + cw, ch), color);
                }
                self.decorate(c, t, &cell, (cx, ry, room, ch), color);
                x = next;
                continue;
            }
            // A run of ASCII cells with the same look.
            let start = x;
            let mut run = String::new();
            while x < line.len() {
                let n = line[x];
                if n.attr != cell.attr || !n.ch.is_ascii() || n.wide != 0 {
                    break;
                }
                run.push(n.ch);
                x += 1;
            }
            let w = (x - start) as f32 * cw;
            if !run.trim().is_empty() {
                let r = Rect::new(cx, ry, w + 2.0 * cw, ch);
                c.text(&utf16(&run), style, r, color);
            }
            self.decorate(c, t, &cell, (cx, ry, w, ch), color);
        }
    }

    /// A rectangle with its edges on device pixels, so neighbouring cells meet without a seam.
    fn snapped(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        let s = self.scale.max(0.5);
        let snap = |v: f32| (v * s).round() / s;
        let (x0, y0) = (snap(x), snap(y));
        Rect::new(x0, y0, snap(x + w) - x0, snap(y + h) - y0)
    }

    /// The lines of a run: under it (as the program wants it), over it, through it.
    fn decorate(
        &self,
        c: &mut Canvas<'_>,
        t: &Term,
        cell: &Cell,
        (x, y, w, h): (f32, f32, f32, f32),
        color: Color,
    ) {
        let flags = cell.attr.flags;
        let extra = match cell.attr.extra {
            0 => None,
            _ => t.extra(cell.attr),
        };
        let link = extra.is_some_and(|e| e.link.is_some());
        let uy = y + h - 2.5;
        if flags & UNDERLINE != 0 {
            let under = match extra.map(|e| e.under) {
                Some(u) if u != VtColor::Default => t.rgb(u).map_or(color, rgb),
                _ => color,
            };
            if flags & UNDER_DOUBLE != 0 {
                c.line((x, uy - 2.0), (x + w, uy - 2.0), under, 1.0);
                c.line((x, uy), (x + w, uy), under, 1.0);
            } else if flags & UNDER_CURLY != 0 {
                let n = (w / 2.0).ceil() as usize;
                let at = |i: usize| {
                    let dy = if i.is_multiple_of(2) { 1.0 } else { -1.0 };
                    ((x + i as f32 * 2.0).min(x + w), uy + dy)
                };
                let points: Vec<(f32, f32)> = (0..=n).map(at).collect();
                c.polyline(&points, under, 1.0);
            } else if flags & UNDER_DOTTED != 0 {
                dots(c, x, uy, w, under, 2.0);
            } else {
                c.line((x, uy), (x + w, uy), under, 1.0);
            }
        } else if link {
            dots(c, x, uy, w, color.with_alpha(0.55), 3.0);
        }
        if flags & STRIKE != 0 {
            let sy = y + h / 2.0;
            c.line((x, sy), (x + w, sy), color, 1.0);
        }
        if flags & OVERLINE != 0 {
            c.line((x, y + 1.0), (x + w, y + 1.0), color, 1.0);
        }
    }

    fn draw_scroll_hint(&self, c: &mut Canvas<'_>, place: Rect, p: &Pane) {
        // A slim position bar on the right edge (it can be dragged) and a "back to now" chip.
        let track = scroll_track(place);
        let (y, h) = thumb(track, p.term.back(), p.term.size().1, p.offset);
        let held = matches!(self.hover, Some(Hit::Bar(id)) if id == p.id);
        let color = if held { TEXT } else { MUTED };
        c.fill_round_rect(Rect::new(track.x, y, track.w, h), 1.5, color);
        let chip = back_chip(place);
        let over = matches!(self.hover, Some(Hit::Back(id)) if id == p.id);
        c.fill_round_rect(chip, 14.0, MENU);
        if over {
            c.fill_round_rect(chip, 14.0, wt::CARD_HOVER);
        }
        c.stroke_round_rect(chip.inset(0.5, 0.5), 13.5, wt::BORDER, 1.0);
        c.text(
            &utf16(&format!(
                "{} back  ·  Shift+End",
                crow_ui::counted(p.offset, "line")
            )),
            &self.ui,
            chip.inset(14.0, 0.0),
            MUTED,
        );
    }
}

/// A dotted line.
fn dots(c: &mut Canvas<'_>, x: f32, y: f32, w: f32, color: Color, step: f32) {
    let mut at = x;
    while at < x + w {
        c.line((at, y), ((at + 1.0).min(x + w), y), color, 1.0);
        at += step;
    }
}
