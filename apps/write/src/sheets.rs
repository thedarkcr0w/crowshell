//! The document on paper, for the print page (`crow_ui::print`).

use std::rc::Rc;
use std::sync::Arc;

use crow_render::{Align, Canvas, Rect, Renderer, TextStyle, WEIGHT_NORMAL};
use crow_ui::app::utf16;
use crow_ui::print::{Area, Document, Look, Pages, Sort};

use crate::model::{List, Para};
use crate::page::{BLACK, Laid, dips, lay, points, rgb};

pub struct Sheets {
    pub name: String,
    pub paras: Vec<Para>,
}

/// Rows of a paragraph on a page: from where to where they go in it, and where that is on
/// the page.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Slice {
    para: usize,
    top: f32,
    h: f32,
    y: f32,
}

/// Puts rows on pages `most` high. `paras`: the room before each, where its rows begin and
/// end, and the room after.
fn break_up(paras: &[(f32, Vec<f32>, f32, f32)], most: f32) -> Vec<Vec<Slice>> {
    let mut pages = vec![Vec::new()];
    let mut y = 0.0;
    for (para, (before, tops, end, after)) in paras.iter().enumerate() {
        if y > 0.0 {
            y += before;
        }
        let mut from = 0;
        for i in 0..tops.len() {
            let bottom = tops.get(i + 1).copied().unwrap_or(*end);
            let on_it = y > 0.0 || i > from;
            if on_it && y + bottom - tops[from] > most {
                if i > from {
                    let (top, h) = (tops[from], tops[i] - tops[from]);
                    pages.last_mut().unwrap().push(Slice { para, top, h, y });
                }
                pages.push(Vec::new());
                (y, from) = (0.0, i);
            }
        }
        if let Some(&top) = tops.get(from) {
            let h = end - top;
            pages.last_mut().unwrap().push(Slice { para, top, h, y });
            y += h;
        }
        y += after;
    }
    pages
}

impl Document for Sheets {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn sort(&self) -> Sort {
        Sort::Formatted
    }

    fn lay_out(&self, r: &Renderer, area: Area, _: Look) -> crow_render::Result<Box<dyn Pages>> {
        let mut items = Vec::new();
        let mut rooms = Vec::new();
        let mut number = 0;
        for p in &self.paras {
            let p = Rc::new(p.clone());
            let indent = dips(p.look.indent).clamp(0.0, area.inner.w * 0.7);
            let laid = lay(r, &p, area.inner.w - indent, 1.0)?;
            let mut at = 0;
            let mut tops: Vec<f32> = Vec::new();
            for n in laid.text.layout.rows() {
                let y = laid.text.layout.caret(at).y;
                tops.push(if tops.is_empty() { 0.0 } else { y });
                at += n;
            }
            number = match p.look.list {
                List::Number => number + 1,
                _ => 0,
            };
            let mark = match p.look.list {
                List::None => None,
                List::Number => Some(format!("{number}.")),
                _ => Some("•".into()),
            };
            let (before, after) = (dips(p.look.before), dips(p.look.after));
            rooms.push((before, tops, laid.h, after));
            let size = points(p.style_at(0).size);
            let style = r.text_style("Segoe UI", size, WEIGHT_NORMAL, Align::Trailing)?;
            items.push(Item {
                x: area.inner.x + indent,
                laid,
                mark: mark.map(|m| (m, style)),
                para: p,
            });
        }
        let mut pages = break_up(&rooms, area.inner.h);
        // Nothing at the end is no page.
        while pages.len() > 1 && pages.last().is_some_and(Vec::is_empty) {
            pages.pop();
        }
        Ok(Box::new(OnSheets {
            area,
            items,
            pages: Arc::new(pages),
        }))
    }
}

struct Item {
    x: f32,
    laid: Laid,
    mark: Option<(String, TextStyle)>,
    para: Rc<Para>,
}

struct OnSheets {
    area: Area,
    items: Vec<Item>,
    pages: Arc<Vec<Vec<Slice>>>,
}

impl Pages for OnSheets {
    fn count(&self) -> usize {
        self.pages.len()
    }

    fn draw(&mut self, page: usize, c: &mut Canvas<'_>, _: &Renderer) {
        let a = self.area;
        let pages = self.pages.clone();
        for s in pages.get(page).into_iter().flatten() {
            let item = &mut self.items[s.para];
            let y = a.inner.y + s.y;
            c.clip(Rect::new(0.0, y, a.w, s.h), |c| {
                let text = &item.laid.text;
                c.rich_back(text, item.x, y - s.top);
                c.rich_text(text, item.x, y - s.top);
                if let (Some((mark, style)), true) = (&item.mark, s.top == 0.0) {
                    let row = text.layout.caret(0);
                    let color = item.para.style_at(0).color.map_or(BLACK, rgb);
                    let at = Rect::new(item.x - 68.0, y + row.y, 60.0, row.h);
                    c.text(&utf16(mark), style, at, color);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Doc, How};

    #[test]
    fn rows_go_on_pages() {
        // Three rows of 10, then one; pages of 25.
        let p = [
            (5.0, vec![0.0, 10.0, 20.0], 30.0, 4.0),
            (2.0, vec![0.0], 10.0, 0.0),
        ];
        let pages = break_up(&p, 25.0);
        let slice = |para, top, h, y| Slice { para, top, h, y };
        assert_eq!(
            pages,
            [
                vec![slice(0, 0.0, 20.0, 0.0)],
                vec![slice(0, 20.0, 10.0, 0.0)],
                vec![slice(1, 0.0, 10.0, 0.0)],
            ]
        );
        // A row higher than the page is on one by itself.
        let pages = break_up(&[(0.0, vec![0.0, 40.0], 50.0, 0.0)], 25.0);
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0][0].h, 40.0);
    }

    #[test]
    fn a_document() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut d = Doc::default();
        d.insert(&"a line of it\n".repeat(120), How::Other);
        let paras = d.paras.iter().map(|p| (**p).clone()).collect();
        let s = Sheets {
            name: "x".into(),
            paras,
        };
        let area = Area {
            w: 794.0,
            h: 1122.0,
            inner: Rect::new(76.0, 76.0, 642.0, 970.0),
        };
        let look = Look {
            size: 10.0,
            per_page: 1,
            fill: false,
            fine: false,
        };
        let mut p = s.lay_out(&r, area, look).unwrap();
        assert!(p.count() >= 2, "{}", p.count());
        let out = r.pixels(794, 1122, 96, |c| p.draw(0, c, &r)).unwrap();
        assert!(out.data.chunks(4).any(|c| c[3] > 128));
    }
}
