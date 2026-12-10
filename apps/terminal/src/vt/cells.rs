//! What the screen is made of: cells, lines of the scrollback, and wrapping lines to
//! another width (pure).

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

pub const BOLD: u16 = 1;
pub const DIM: u16 = 2;
pub const ITALIC: u16 = 4;
pub const UNDERLINE: u16 = 8;
pub const INVERSE: u16 = 16;
pub const STRIKE: u16 = 32;
pub const HIDDEN: u16 = 64;
pub const OVERLINE: u16 = 128;
/// How an underline looks, beside [`UNDERLINE`]: without one of these it is a plain one.
pub const UNDER_DOUBLE: u16 = 256;
pub const UNDER_CURLY: u16 = 512;
pub const UNDER_DOTTED: u16 = 1024;
pub const UNDER_STYLES: u16 = UNDER_DOUBLE | UNDER_CURLY | UNDER_DOTTED;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Attr {
    pub fg: Color,
    pub bg: Color,
    pub flags: u16,
    /// A link or an underline's color: which of [`super::Term::extra`]; 0: none.
    pub extra: u16,
}

/// The line goes on in the next one (in its last cell): it was wrapped, not ended.
pub const SOFT: u8 = 1;
/// A shell's prompt starts in this line (in its first cell; OSC 133;A).
pub const PROMPT: u8 = 2;
/// What a command prints starts in this line (OSC 133;C).
pub const OUTPUT: u8 = 4;
pub const MARKS: u8 = PROMPT | OUTPUT;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: char,
    pub attr: Attr,
    /// 0: an ordinary cell; 1: the first half of a wide character; 2: its second half.
    pub wide: u8,
    /// [`SOFT`], [`PROMPT`], [`OUTPUT`].
    pub bits: u8,
}

impl Cell {
    /// Nothing to see.
    pub fn empty(&self) -> bool {
        self.ch == ' ' && self.wide == 0 && self.attr == Attr::default()
    }

    pub fn soft(&self) -> bool {
        self.bits & SOFT != 0
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            attr: Attr::default(),
            wide: 0,
            bits: 0,
        }
    }
}

/// A line of the scrollback. Ten thousand lines of [`Cell`]s would take tens of megabytes, so
/// it holds one character per cell and how many cells in a row look alike; blank cells at the
/// end are left out.
pub struct Line {
    text: Box<str>,
    runs: Box<[(u16, Look)]>,
}

/// What a cell has besides its character.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Look {
    attr: Attr,
    wide: u8,
    bits: u8,
}

impl Line {
    pub fn pack(cells: &[Cell]) -> Self {
        let blank = Cell::default();
        let end = cells.iter().rposition(|c| *c != blank).map_or(0, |e| e + 1);
        let mut text = String::with_capacity(end);
        let mut runs: Vec<(u16, Look)> = Vec::new();
        for c in &cells[..end] {
            text.push(c.ch);
            let look = Look {
                attr: c.attr,
                wide: c.wide,
                bits: c.bits,
            };
            match runs.last_mut() {
                Some((n, l)) if *l == look && *n < u16::MAX => *n += 1,
                _ => runs.push((1, look)),
            }
        }
        Self {
            text: text.into(),
            runs: runs.into(),
        }
    }

    pub fn cells(&self) -> Vec<Cell> {
        let looks = self
            .runs
            .iter()
            .flat_map(|(n, l)| std::iter::repeat_n(l, *n as usize));
        let cell = |(ch, l): (char, &Look)| Cell {
            ch,
            attr: l.attr,
            wide: l.wide,
            bits: l.bits,
        };
        self.text.chars().zip(looks).map(cell).collect()
    }

    /// One character for each cell; a wide one has a blank after it.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// How its cells look, one for each run of those that look alike.
    pub fn attrs(&self) -> impl Iterator<Item = Attr> {
        self.runs.iter().map(|r| r.1.attr)
    }

    /// What is in its first cell besides the character.
    pub fn marks(&self) -> u8 {
        self.runs.first().map_or(0, |r| r.1.bits & MARKS)
    }

    /// It goes on in the next line.
    pub fn soft(&self) -> bool {
        self.runs.last().is_some_and(|r| r.1.bits & SOFT != 0)
    }
}

/// Lines wrapped to a new width: the pieces of one wrapped line are put together and cut
/// again. `cursor` (line, column) is followed to where it ends up.
pub fn reflow(
    lines: &[Vec<Cell>],
    cols: usize,
    cursor: Option<(usize, usize)>,
) -> (Vec<Vec<Cell>>, Option<(usize, usize)>) {
    let mut out: Vec<Vec<Cell>> = Vec::with_capacity(lines.len());
    let mut at = None;
    let mut whole: Vec<Cell> = Vec::new();
    // The cursor's place in the line being put together.
    let mut mark = None;
    for (i, line) in lines.iter().enumerate() {
        let goes_on = line.last().is_some_and(Cell::soft) && i + 1 < lines.len();
        let here = cursor.filter(|c| c.0 == i).map(|c| c.1);
        let mut end = line.len();
        if !goes_on {
            end = line.iter().rposition(|c| !c.empty()).map_or(0, |e| e + 1);
        } else if line.last().is_some_and(Cell::empty)
            && lines[i + 1].first().is_some_and(|c| c.wide == 1)
        {
            // A wide character did not fit in the last column: that cell is no text.
            end -= 1;
        }
        if let Some(col) = here {
            mark = Some(whole.len() + col);
        }
        let plain = |c: &Cell| Cell {
            bits: c.bits & !SOFT,
            ..*c
        };
        whole.extend(line[..end].iter().map(plain));
        if goes_on {
            continue;
        }
        let mut start = 0;
        loop {
            let mut stop = (start + cols).min(whole.len());
            // A wide character is not cut in two.
            if stop < whole.len() && whole[stop - 1].wide == 1 && stop - start > 1 {
                stop -= 1;
            }
            let last = stop >= whole.len();
            if let Some(m) = mark
                && at.is_none()
                && m >= start
                && (m < stop || last)
            {
                at = Some((out.len(), (m - start).min(cols - 1)));
            }
            let mut piece = whole[start..stop].to_vec();
            piece.resize(cols, Cell::default());
            if !last {
                piece[cols - 1].bits |= SOFT;
            }
            out.push(piece);
            if last {
                break;
            }
            start = stop;
        }
        whole.clear();
        mark = None;
    }
    (out, at)
}
