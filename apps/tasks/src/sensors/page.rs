//! Drawing the Sensors page: the two tabs, and the table of every sensor by device.

use std::collections::VecDeque;

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::SELECTED;
use crow_theme::{ACCENT, FAINT, FONT, FONT_DISPLAY, FONT_ICONS, MUTED, TEXT};

use crate::chrome::{FIELD, HOVER, LAYER_BORDER, PRESSED_BG};
use crate::{Model, utf16};

use super::{Cmd, Hit, Row, Section, State, Tab, Value};

/// The strip with the tabs, above either page.
pub const TABS_H: f32 = 44.0;
const COLS_H: f32 = 28.0;
const ROW_H: f32 = 26.0;
const GROUP_H: f32 = 38.0;
/// The selected sensor's large graph, under the table.
const CHART_H: f32 = 168.0;

pub struct Styles {
    pub cell: TextStyle,
    pub cell_r: TextStyle,
    pub head: TextStyle,
    pub head_r: TextStyle,
    pub group: TextStyle,
    pub glyph: TextStyle,
    pub tab: TextStyle,
    pub small: TextStyle,
    pub small_r: TextStyle,
    pub tiny: TextStyle,
    pub tiny_c: TextStyle,
    pub big: TextStyle,
    pub title: TextStyle,
}

impl Styles {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            cell: r.text_style(FONT, 13.0, N, Align::Leading)?,
            cell_r: r.text_style(FONT, 13.0, N, Align::Trailing)?,
            head: r.text_style(FONT, 12.0, N, Align::Leading)?,
            head_r: r.text_style(FONT, 12.0, N, Align::Trailing)?,
            group: r.text_style(FONT, 13.0, S, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 14.0, N, Align::Center)?,
            tab: r.text_style(FONT, 13.0, N, Align::Center)?,
            small: r.text_style(FONT, 12.0, N, Align::Leading)?,
            small_r: r.text_style(FONT, 12.0, N, Align::Trailing)?,
            tiny: r.text_style(FONT, 10.0, N, Align::Leading)?,
            tiny_c: r.text_style(FONT, 10.0, N, Align::Center)?,
            big: r.text_style(FONT_DISPLAY, 22.0, N, Align::Leading)?,
            title: r.text_style(FONT, 14.0, S, Align::Leading)?,
        })
    }
}

/// A line of the table: a group's header, or a sensor of it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Line {
    Group(usize),
    Row(usize, usize),
}

impl Line {
    fn height(self) -> f32 {
        match self {
            Line::Group(_) => GROUP_H,
            Line::Row(..) => ROW_H,
        }
    }
}

/// Columns right of the name: left edge and width, `None` when there is no room.
struct Columns {
    name_w: f32,
    graph: Option<(f32, f32)>,
    now: (f32, f32),
    min: (f32, f32),
    max: (f32, f32),
    average: Option<(f32, f32)>,
}

fn columns(r: Rect) -> Columns {
    let num = 108.0;
    let graph_w = 108.0;
    let average = r.w > 620.0;
    let graph = r.w > 740.0;
    let mut x = r.right();
    let mut take = |w: f32| {
        x -= w;
        (x, w)
    };
    let average = average.then(|| take(num));
    let max = take(num);
    let min = take(num);
    let now = take(num + 12.0);
    let graph = graph.then(|| take(graph_w));
    Columns {
        name_w: (x - r.x).max(120.0),
        graph,
        now,
        min,
        max,
        average,
    }
}

/// From cool to hot: blue-green, amber, red.
pub fn heat_color(v: f32, warm: f32, hot: f32) -> Color {
    const COOL: Color = Color::rgba(120, 205, 190, 1.0);
    const WARM: Color = Color::rgba(255, 190, 80, 1.0);
    const HOT: Color = Color::rgba(255, 92, 80, 1.0);
    let mix = |a: Color, b: Color, t: f32| {
        let t = t.clamp(0.0, 1.0);
        Color {
            r: a.r + (b.r - a.r) * t,
            g: a.g + (b.g - a.g) * t,
            b: a.b + (b.b - a.b) * t,
            a: 1.0,
        }
    };
    let cool = warm - 20.0;
    if v < warm {
        mix(COOL, WARM, (v - cool) / (warm - cool).max(1.0))
    } else {
        mix(WARM, HOT, (v - warm) / (hot - warm).max(1.0))
    }
}

/// A minute of history as a line, scaled to its own lowest and highest.
fn spark(c: &mut Canvas<'_>, r: Rect, q: &VecDeque<f32>, color: Color) {
    if q.len() < 2 {
        return;
    }
    let (lo, hi) = q
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    let span = hi - lo;
    let step = r.w / (crate::sampler::HISTORY - 1) as f32;
    let x0 = r.right() - (q.len() - 1) as f32 * step;
    let pts: Vec<(f32, f32)> = q
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let f = if span > hi.abs() * 1e-4 {
                (v - lo) / span
            } else {
                0.5
            };
            (x0 + i as f32 * step, r.bottom() - f * r.h)
        })
        .collect();
    c.polyline(&pts, color, 1.2);
}

impl State {
    /// The lines to show for a search text (empty shows all that are open).
    fn lines(&self, query: &str) -> Vec<Line> {
        let q = query.trim().to_lowercase();
        let mut out = Vec::new();
        for (i, s) in self.sections.iter().enumerate() {
            if q.is_empty() {
                out.push(Line::Group(i));
                if !self.collapsed.contains(&s.key) {
                    out.extend((0..s.rows.len()).map(|r| Line::Row(i, r)));
                }
                continue;
            }
            let whole = s.title.to_lowercase().contains(&q);
            let rows: Vec<usize> = (0..s.rows.len())
                .filter(|r| whole || s.rows[*r].name.to_lowercase().contains(&q))
                .collect();
            if !rows.is_empty() {
                out.push(Line::Group(i));
                out.extend(rows.into_iter().map(|r| Line::Row(i, r)));
            }
        }
        out
    }

    /// Opens or closes the group of a line; selects or unselects a sensor.
    pub fn click(&mut self, query: &str, hit: Hit) {
        let lines = self.lines(query);
        match hit {
            Hit::Tab(t) => self.tab = t,
            Hit::Group(i) => {
                if let Some(Line::Group(s)) = lines.get(i) {
                    let key = self.sections[*s].key.clone();
                    if !self.collapsed.remove(&key) {
                        self.collapsed.insert(key);
                    }
                }
            }
            Hit::Row(i) => {
                if let Some(Line::Row(s, r)) = lines.get(i) {
                    let sec = &self.sections[*s];
                    let pick = (sec.key.clone(), sec.rows[*r].name.clone());
                    let graphed = sec.rows[*r].unit().is_some();
                    self.selected = if self.selected.as_ref() == Some(&pick) || !graphed {
                        None
                    } else {
                        Some(pick)
                    };
                }
            }
        }
    }

    /// Selects a sensor by "group key/name".
    pub fn select(&mut self, s: &str) {
        self.selected = s
            .split_once('/')
            .map(|(k, n)| (k.to_string(), n.to_string()));
    }

    /// The selected sensor, when it still is there.
    fn chosen(&self) -> Option<(&Section, &Row)> {
        let (k, n) = self.selected.as_ref()?;
        let s = self.section(k)?;
        Some((s, s.rows.iter().find(|r| &r.name == n)?))
    }
}

/// Where the tabs are.
fn tab_rects(body: Rect) -> [(Tab, &'static str, Rect); 2] {
    let r = |i: f32, w: f32, x: f32| Rect::new(body.x + x, body.y + i, w, 30.0);
    [
        (Tab::Sensors, "Sensors", r(0.0, 96.0, 0.0)),
        (Tab::Latency, "Latency and speed", r(0.0, 148.0, 100.0)),
    ]
}

impl Model {
    /// The page below its tabs.
    pub(super) fn sensors_area(body: Rect) -> Rect {
        Rect::new(body.x, body.y + TABS_H, body.w, (body.h - TABS_H).max(0.0))
    }

    /// Where the table's lines scroll.
    fn sensor_rows(&self, body: Rect) -> Rect {
        let a = Self::sensors_area(body);
        let chart = if self.sensors.chosen().is_some() && a.h > CHART_H + 160.0 {
            CHART_H
        } else {
            0.0
        };
        Rect::new(a.x, a.y + COLS_H, a.w, (a.h - COLS_H - chart).max(0.0))
    }

    pub fn sensors_max_scroll(&self, body: Rect) -> f32 {
        match self.sensors.tab {
            Tab::Sensors => {
                let h: f32 = self
                    .sensors
                    .lines(&self.query)
                    .iter()
                    .map(|l| l.height())
                    .sum();
                (h - self.sensor_rows(body).h + 8.0).max(0.0)
            }
            Tab::Latency => self.latency_max_scroll(Self::sensors_area(body)),
        }
    }

    pub fn hit_sensors(&self, body: Rect, x: f32, y: f32) -> Option<crate::Hit> {
        if let Some((t, _, _)) = tab_rects(body)
            .into_iter()
            .find(|(_, _, r)| r.contains(x, y))
        {
            return Some(crate::Hit::Sensors(Hit::Tab(t)));
        }
        if self.sensors.tab != Tab::Sensors {
            return None;
        }
        let t = self.sensor_rows(body);
        if !t.contains(x, y) {
            return None;
        }
        let mut top = t.y - self.scroll;
        for (i, l) in self.sensors.lines(&self.query).into_iter().enumerate() {
            let h = l.height();
            if y >= top && y < top + h {
                return Some(crate::Hit::Sensors(match l {
                    Line::Group(_) => Hit::Group(i),
                    Line::Row(..) => Hit::Row(i),
                }));
            }
            top += h;
        }
        None
    }

    /// What a command of this page does; the message for the footer.
    pub fn sensors_command(&mut self, win: crow_win32::Win, cmd: Cmd) -> Option<String> {
        match cmd {
            Cmd::Reset => {
                self.sensors.reset();
                Some("Minimum, maximum and average start again".into())
            }
            Cmd::Copy => {
                let t = match self.sensors.tab {
                    Tab::Sensors => self.sensors.copy_text(),
                    Tab::Latency => self.sensors.latency.text(),
                };
                Some(match crow_win32::clipboard::set_text(win, &t) {
                    Ok(()) => "Copied to the clipboard".into(),
                    Err(e) => format!("Can't copy: {}", e.message()),
                })
            }
            Cmd::Save => Some(match self.sensors.save() {
                Ok(p) => format!("Saved to {}", p.display()),
                Err(e) => format!("Can't save: {e}"),
            }),
            Cmd::Log => Some(match self.sensors.toggle_log() {
                Ok(t) => t,
                Err(e) => format!("Can't log: {e}"),
            }),
            Cmd::Run => {
                self.sensors.latency.toggle(Some(win));
                None
            }
        }
    }

    pub fn draw_sensors(&self, c: &mut Canvas<'_>, body: Rect) {
        let st = &self.sensors.styles;
        for (t, label, r) in tab_rects(body) {
            let on = self.sensors.tab == t;
            if on {
                c.fill_round_rect(r, 6.0, PRESSED_BG);
                c.fill_round_rect(
                    Rect::new(r.x + r.w / 2.0 - 12.0, r.bottom() - 3.0, 24.0, 3.0),
                    1.5,
                    ACCENT,
                );
            } else if self.hover == Some(crate::Hit::Sensors(Hit::Tab(t))) {
                c.fill_round_rect(r, 6.0, HOVER);
            }
            c.text(&utf16(label), &st.tab, r, if on { TEXT } else { MUTED });
        }
        if self.sensors.tab == Tab::Latency {
            self.draw_latency(c, Self::sensors_area(body));
            return;
        }
        let a = Self::sensors_area(body);
        let cols = columns(a);
        // Column titles.
        let head = |c: &mut Canvas<'_>, t: &str, (x, w): (f32, f32)| {
            c.text(
                &utf16(t),
                &st.head_r,
                Rect::new(x, a.y, w - 12.0, COLS_H),
                MUTED,
            );
        };
        c.text(
            &utf16("Sensor"),
            &st.head,
            Rect::new(a.x + 12.0, a.y, cols.name_w, COLS_H),
            MUTED,
        );
        if let Some((x, w)) = cols.graph {
            c.text(
                &utf16("Last minute"),
                &st.head,
                Rect::new(x, a.y, w, COLS_H),
                MUTED,
            );
        }
        head(c, "Now", cols.now);
        head(c, "Minimum", cols.min);
        head(c, "Maximum", cols.max);
        if let Some(x) = cols.average {
            head(c, "Average", x);
        }
        c.fill_rect(Rect::new(a.x, a.y + COLS_H - 1.0, a.w, 1.0), LAYER_BORDER);
        let lines = self.sensors.lines(&self.query);
        let t = self.sensor_rows(body);
        if lines.is_empty() {
            let msg = if self.query.trim().is_empty() {
                "Reading sensors…".to_string()
            } else {
                format!("No sensor matches \u{201C}{}\u{201D}", self.query.trim())
            };
            c.text(
                &utf16(&msg),
                &st.cell,
                Rect::new(t.x + 12.0, t.y + 8.0, t.w, ROW_H),
                MUTED,
            );
        }
        c.clip(t, |c| {
            let mut y = t.y - self.scroll;
            for (i, l) in lines.iter().enumerate() {
                let r = Rect::new(t.x, y, t.w, l.height());
                y += r.h;
                if r.bottom() < t.y {
                    continue;
                }
                if r.y > t.bottom() {
                    break;
                }
                match *l {
                    Line::Group(s) => self.draw_group(c, r, i, &self.sensors.sections[s]),
                    Line::Row(s, k) => {
                        let sec = &self.sensors.sections[s];
                        self.draw_sensor(c, r, i, sec, &sec.rows[k], &cols);
                    }
                }
            }
        });
        // The selected sensor's graph.
        if t.bottom() + 40.0 < a.bottom()
            && let Some((s, r)) = self.sensors.chosen()
        {
            let p = Rect::new(a.x, t.bottom() + 8.0, a.w, a.bottom() - t.bottom() - 12.0);
            self.draw_chart(c, p, s, r);
        }
    }

    fn draw_group(&self, c: &mut Canvas<'_>, r: Rect, i: usize, s: &Section) {
        let st = &self.sensors.styles;
        let card = Rect::new(r.x, r.y + 6.0, r.w, r.h - 8.0);
        c.fill_round_rect(card, 5.0, FIELD);
        if self.hover == Some(crate::Hit::Sensors(Hit::Group(i))) {
            c.fill_round_rect(card, 5.0, HOVER);
        }
        let open = !self.sensors.collapsed.contains(&s.key) || !self.query.trim().is_empty();
        c.text(
            &utf16(if open { "\u{E70D}" } else { "\u{E76C}" }),
            &self.st.glyph_small,
            Rect::new(card.x + 6.0, card.y, 20.0, card.h),
            MUTED,
        );
        c.text(
            &utf16(&s.glyph.to_string()),
            &st.glyph,
            Rect::new(card.x + 30.0, card.y, 20.0, card.h),
            MUTED,
        );
        c.text(
            &utf16(&s.title),
            &st.group,
            Rect::new(card.x + 58.0, card.y, card.w * 0.6, card.h),
            TEXT,
        );
        // What matters most about a closed group.
        let hot = s
            .rows
            .iter()
            .filter(|r| r.heat.is_some() && r.number().is_some())
            .max_by(|a, b| {
                a.number()
                    .unwrap_or(0.0)
                    .total_cmp(&b.number().unwrap_or(0.0))
            });
        let (note, color) = match (open, hot) {
            (false, Some(r)) => {
                let (w, h) = r.heat.unwrap_or((70.0, 85.0));
                (r.now(), heat_color(r.number().unwrap_or(0.0) as f32, w, h))
            }
            _ => (format!("{} sensors", s.rows.len()), FAINT),
        };
        c.text(
            &utf16(&note),
            &st.small_r,
            Rect::new(card.x + card.w * 0.6, card.y, card.w * 0.4 - 14.0, card.h),
            color,
        );
    }

    fn draw_sensor(
        &self,
        c: &mut Canvas<'_>,
        r: Rect,
        i: usize,
        s: &Section,
        row: &Row,
        cols: &Columns,
    ) {
        let st = &self.sensors.styles;
        let picked = self
            .sensors
            .selected
            .as_ref()
            .is_some_and(|(k, n)| *k == s.key && *n == row.name);
        if picked {
            c.fill_round_rect(r.inset(0.0, 1.0), 4.0, SELECTED);
        } else if self.hover == Some(crate::Hit::Sensors(Hit::Row(i))) {
            c.fill_round_rect(r.inset(0.0, 1.0), 4.0, HOVER);
        }
        let cell = |c: &mut Canvas<'_>, t: &str, (x, w): (f32, f32), color: Color| {
            c.text(
                &utf16(t),
                &st.cell_r,
                Rect::new(x, r.y, w - 12.0, r.h),
                color,
            );
        };
        let wordy = matches!(row.value, Value::Text(_) | Value::Missing(_));
        // Words start further left than numbers: they need the room.
        let words_x = (r.x + 58.0 + 250.0).min(cols.graph.unwrap_or(cols.now).0);
        let name_w = if wordy {
            words_x - r.x - 66.0
        } else {
            cols.name_w - 70.0
        };
        c.text(
            &utf16(&row.name),
            &st.cell,
            Rect::new(r.x + 58.0, r.y, name_w, r.h),
            TEXT,
        );
        match &row.value {
            Value::Text(_) | Value::Missing(_) => {
                let missing = matches!(row.value, Value::Missing(_));
                c.text(
                    &utf16(&row.now()),
                    if missing { &st.small } else { &st.cell },
                    Rect::new(words_x, r.y, r.right() - words_x - 12.0, r.h),
                    if missing { FAINT } else { MUTED },
                );
                return;
            }
            Value::Num(..) | Value::Idle(_) => {}
        }
        let color = |v: f64| match row.heat {
            Some((w, h)) => heat_color(v as f32, w, h),
            None => TEXT,
        };
        if let Some((x, w)) = cols.graph
            && !row.settled()
        {
            let g = Rect::new(x, r.y + 5.0, w - 18.0, r.h - 10.0);
            let line = match row.heat {
                Some(_) => color(row.number().unwrap_or(0.0)).with_alpha(0.8),
                None => ACCENT.with_alpha(0.75),
            };
            spark(c, g, &row.history, line);
        }
        let now = row.now();
        match row.number() {
            Some(v) => cell(c, &now, cols.now, color(v)),
            None => cell(c, &now, cols.now, FAINT),
        }
        if let (Some(avg), Some(u)) = (row.average(), row.unit())
            && !row.settled()
        {
            let dim = |v: f64| match row.heat {
                Some(_) => color(v).with_alpha(0.8),
                None => MUTED,
            };
            cell(c, &u.format(row.min), cols.min, dim(row.min));
            cell(c, &u.format(row.max), cols.max, dim(row.max));
            if let Some(a) = cols.average {
                cell(c, &u.format(avg), a, dim(avg));
            }
        }
    }

    /// A minute of one sensor, large, with its scale.
    fn draw_chart(&self, c: &mut Canvas<'_>, p: Rect, s: &Section, row: &Row) {
        let st = &self.sensors.styles;
        c.fill_round_rect(p, 8.0, FIELD);
        c.stroke_round_rect(p.inset(0.5, 0.5), 7.5, LAYER_BORDER, 1.0);
        let Some(u) = row.unit() else { return };
        c.text(
            &utf16(&format!("{}: {}", s.title, row.name)),
            &st.group,
            Rect::new(p.x + 16.0, p.y + 8.0, p.w * 0.6, 22.0),
            TEXT,
        );
        c.text(
            &utf16(&format!(
                "{} now · {} to {} · {} on average",
                row.now(),
                u.format(row.min),
                u.format(row.max),
                u.format(row.average().unwrap_or(0.0))
            )),
            &st.small_r,
            Rect::new(p.x + p.w * 0.4, p.y + 8.0, p.w * 0.6 - 16.0, 22.0),
            MUTED,
        );
        let g = Rect::new(p.x + 92.0, p.y + 38.0, p.w - 108.0, p.h - 56.0);
        let (lo, hi) = row
            .history
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        if row.history.len() < 2 {
            return;
        }
        let pad = ((hi - lo) * 0.1).max(hi.abs() * 0.005).max(0.01);
        let floor = if lo >= 0.0 { 0.0 } else { f32::MIN };
        let (lo, hi) = ((lo - pad).max(floor), hi + pad);
        for k in 0..=2 {
            let f = k as f32 / 2.0;
            let y = g.bottom() - f * g.h;
            c.fill_rect(Rect::new(g.x, y, g.w, 1.0), LAYER_BORDER);
            c.text(
                &utf16(&u.format((lo + (hi - lo) * f) as f64)),
                &st.small_r,
                Rect::new(p.x + 4.0, y - 9.0, 80.0, 18.0),
                FAINT,
            );
        }
        let step = g.w / (crate::sampler::HISTORY - 1) as f32;
        let n = row.history.len();
        let x0 = g.right() - (n - 1) as f32 * step;
        let pts: Vec<(f32, f32)> = row
            .history
            .iter()
            .enumerate()
            .map(|(i, v)| {
                (
                    x0 + i as f32 * step,
                    g.bottom() - (v - lo) / (hi - lo) * g.h,
                )
            })
            .collect();
        let mut area = pts.clone();
        area.push((g.right(), g.bottom()));
        area.push((x0, g.bottom()));
        let color = match row.heat {
            Some((w, h)) => heat_color(row.number().unwrap_or(0.0) as f32, w, h),
            None => ACCENT,
        };
        c.fill_polygon(&area, color.with_alpha(0.15));
        c.polyline(&pts, color, 1.6);
        c.text(
            &utf16("the last minute"),
            &st.tiny,
            Rect::new(g.x, g.bottom() + 1.0, 200.0, 14.0),
            FAINT,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Group, Source, text};
    use super::*;

    #[test]
    fn search_finds_sensors_and_devices_even_when_closed() {
        let mut s = State::new(&Renderer::new().unwrap()).unwrap();
        let mut g = Group::new("gpu:0", "RTX 4090", 'x', 1);
        g.push(text("Power", "1"));
        g.push(text("Fan 1", "2"));
        s.absorb(Source::Fast, vec![g], true);
        assert_eq!(s.lines("").len(), 3);
        s.click("", Hit::Group(0));
        assert_eq!(s.lines("").len(), 1);
        assert_eq!(s.lines("fan"), [Line::Group(0), Line::Row(0, 1)]);
        assert_eq!(s.lines("rtx").len(), 3);
        assert!(s.lines("nothing").is_empty());
    }

    #[test]
    fn hotter_is_redder() {
        let cool = heat_color(35.0, 70.0, 85.0);
        let hot = heat_color(90.0, 70.0, 85.0);
        assert!(hot.r > cool.r && hot.g < cool.g);
    }

    #[test]
    fn narrow_tables_drop_columns() {
        let c = columns(Rect::new(0.0, 0.0, 560.0, 100.0));
        assert!(c.graph.is_none() && c.average.is_none());
        let c = columns(Rect::new(0.0, 0.0, 1000.0, 100.0));
        assert!(c.graph.is_some() && c.average.is_some());
    }
}
