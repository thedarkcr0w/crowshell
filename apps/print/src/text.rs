//! Plain text on sheets: rows of one height, the file's name above and the page below.

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle, WEIGHT_NORMAL};
use crow_ui::print::{Area, Document, Look, Pages, Sort};

const INK: Color = Color::rgba(0, 0, 0, 1.0);
const GRAY: Color = Color::rgba(110, 110, 110, 1.0);
/// Room for the line above and the one below.
const HEAD: f32 = 30.0;
/// As much as is printed at most: some two thousand pages.
const MOST: usize = 8 << 20;

pub struct Text {
    name: String,
    lines: Vec<String>,
}

/// A file's bytes as text, whatever they were written as.
pub fn decode(bytes: &[u8]) -> String {
    let words = |swap: bool| {
        let pairs = bytes[2..].as_chunks::<2>().0.iter();
        let v: Vec<u16> = pairs
            .map(|c| match swap {
                true => u16::from_be_bytes(*c),
                false => u16::from_le_bytes(*c),
            })
            .collect();
        String::from_utf16_lossy(&v)
    };
    match bytes {
        [0xFF, 0xFE, ..] => words(false),
        [0xFE, 0xFF, ..] => words(true),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => match std::str::from_utf8(bytes) {
            Ok(s) => s.to_string(),
            Err(_) => crow_win32::codepage::decode(crow_win32::codepage::ansi(), bytes),
        },
    }
}

impl Text {
    pub fn new(name: String, bytes: &[u8]) -> Self {
        // Not in the middle of a character: it would not be taken for UTF-8 then.
        let mut end = bytes.len().min(MOST);
        while end < bytes.len() && MOST - end < 3 && bytes[end] & 0xC0 == 0x80 {
            end -= 1;
        }
        let text = decode(&bytes[..end]);
        let text = text.replace("\r\n", "\n").replace(['\r', '\u{C}'], "\n");
        let mut lines: Vec<String> = text.split('\n').map(|l| l.replace('\t', "    ")).collect();
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        Self { name, lines }
    }
}

impl Document for Text {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn sort(&self) -> Sort {
        Sort::Text
    }

    fn lay_out(&self, r: &Renderer, area: Area, look: Look) -> crow_render::Result<Box<dyn Pages>> {
        let size = look.size * 96.0 / 72.0;
        let body = r
            .text_style("Consolas", size, WEIGHT_NORMAL, Align::Leading)?
            .untrimmed()?;
        let row = (size * 1.32).ceil();
        let width = area.inner.w;
        // Consolas' characters are all as wide; what fits needs no closer look.
        let one = r.measure(&utf16("0"), &body).max(1.0);
        let fits = (width / one) as usize;
        let mut rows = Vec::new();
        for l in &self.lines {
            let l16 = utf16(l);
            if l16.len() <= fits && l.is_ascii() {
                rows.push(l16);
                continue;
            }
            let lengths = r.layout(&l16, &body, Some(width))?.rows();
            let mut at = 0;
            for n in lengths {
                let end = (at + n).min(l16.len());
                rows.push(l16[at..end].to_vec());
                at = end;
            }
        }
        let per_page = (((area.inner.h - 2.0 * HEAD) / row) as usize).max(1);
        Ok(Box::new(Laid {
            name: utf16(&self.name),
            rows,
            per_page,
            row,
            area,
            body,
            head: r.text_style("Segoe UI", 11.0, WEIGHT_NORMAL, Align::Leading)?,
            foot: r.text_style("Segoe UI", 11.0, WEIGHT_NORMAL, Align::Trailing)?,
        }))
    }
}

struct Laid {
    name: Vec<u16>,
    rows: Vec<Vec<u16>>,
    per_page: usize,
    row: f32,
    area: Area,
    body: TextStyle,
    head: TextStyle,
    foot: TextStyle,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Pages for Laid {
    fn count(&self) -> usize {
        self.rows.len().div_ceil(self.per_page)
    }

    fn draw(&mut self, page: usize, c: &mut Canvas<'_>, _: &Renderer) {
        let a = self.area.inner;
        let top = Rect::new(a.x, a.y, a.w, 18.0);
        c.text(&self.name, &self.head, top, GRAY);
        let below = Rect::new(a.x, a.bottom() - 18.0, a.w, 18.0);
        let text = utf16(&format!("{} / {}", page + 1, self.count()));
        c.text(&text, &self.foot, below, GRAY);
        let from = (page * self.per_page).min(self.rows.len());
        let to = (from + self.per_page).min(self.rows.len());
        for (i, r) in self.rows[from..to].iter().enumerate() {
            let y = a.y + HEAD + i as f32 * self.row;
            // A little wider: the spaces at its end may stand out.
            let at = Rect::new(a.x, y, a.w + 20.0, self.row);
            c.text(r, &self.body, at, INK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_breaks() {
        assert_eq!(decode(b"\xEF\xBB\xBFa"), "a");
        assert_eq!(decode(&[0xFF, 0xFE, 0x61, 0]), "a");
        assert_eq!(decode("ä".as_bytes()), "ä");
        let t = Text::new("x".into(), b"one\r\ntwo\tthree\n\n\n");
        assert_eq!(t.lines, ["one", "two    three"]);
        let t = Text::new(
            "x".into(),
            ("a".to_string() + &"é".repeat(MOST / 2)).as_bytes(),
        );
        assert!(t.lines[0].ends_with('é'));

        let r = Renderer::new().unwrap();
        let area = Area {
            w: 400.0,
            h: 300.0,
            inner: Rect::new(50.0, 50.0, 300.0, 200.0),
        };
        let look = Look {
            size: 10.0,
            per_page: 1,
            fill: false,
            fine: false,
        };
        let long = "word ".repeat(200) + "\n" + &"line\n".repeat(30);
        let t = Text::new("x".into(), long.as_bytes());
        let p = t.lay_out(&r, area, look).unwrap();
        assert!(p.count() > 3, "{}", p.count());
        let none = Text::new("x".into(), b"");
        assert!(none.lay_out(&r, area, look).unwrap().count() <= 1);
    }
}
