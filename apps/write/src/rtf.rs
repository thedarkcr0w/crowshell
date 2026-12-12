//! Rich Text Format, read and written: what a [`Para`] can say. What else is in a file is
//! passed over, and [`Read::lost`] tells what it was, for nothing is to go from a file without
//! the user knowing.
//!
//! <https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxrtfcp/> and the
//! Rich Text Format specification 1.9.1.

use std::sync::Arc;

use crow_win32::codepage;

use crate::model::{Align, List, Look, Para, Rgb, Style};
use crate::picture::{self, Kind, OBJECT, OBJECT_STR, Picture};

pub struct Read {
    pub paras: Vec<Para>,
    /// What was in the file and is not kept, in words.
    pub lost: Vec<&'static str>,
}

/// Where text goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Into {
    Text,
    Nowhere,
    Fonts,
    Colors,
    /// A list's bullet or number.
    Mark,
    /// What a list is (the older way).
    Pn,
    /// A picture's bytes and what it is.
    Pict,
}

/// A picture as it is read.
#[derive(Default)]
struct Pict {
    data: Vec<u8>,
    /// Half a byte read, waiting for the other half.
    half: Option<u8>,
    png: bool,
    jpeg: bool,
    /// The words that say what else it is, to be written back as they came.
    kept: String,
    own: (i32, i32),
    goal: (i32, i32),
    scale: (i32, i32),
    cropped: bool,
}

#[derive(Clone)]
struct State {
    into: Into,
    style: Style,
    font: i32,
    look: Look,
    sl: i32,
    /// Characters after a `\u` that stand in for it.
    uc: usize,
    hidden: bool,
    /// The group began with `\*`: to be passed over by who does not know it.
    star: bool,
}

#[derive(Default)]
struct Font {
    id: i32,
    name: String,
    charset: i32,
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
    s: State,
    stack: Vec<State>,
    fonts: Vec<Font>,
    colors: Vec<Option<Rgb>>,
    /// The color being read.
    color: (Option<u8>, Option<u8>, Option<u8>),
    cp: u32,
    deff: i32,
    /// Bytes of text that are not yet characters.
    bytes: Vec<u8>,
    high: Option<u16>,
    skip: usize,
    mark: String,
    list: Option<List>,
    para: Para,
    paras: Vec<Para>,
    lost: Vec<&'static str>,
    pict: Option<Pict>,
}

const PICTURES: &str = "pictures";
const CROPS: &str = "how pictures were cropped";
const TABLES: &str = "tables (their text stays)";
const HEADERS: &str = "headers and footers";
const NOTES: &str = "footnotes and comments";
const LINKS: &str = "links and fields (their text stays)";
const OBJECTS: &str = "embedded objects and drawings";
const PAGES: &str = "page breaks and columns";
const EFFECTS: &str = "raised, lowered and hidden text and other effects";

/// What a font's letters are numbered by.
fn charset_page(c: i32) -> Option<u32> {
    Some(match c {
        77 => 10000,
        128 => 932,
        129 => 949,
        130 => 1361,
        134 => 936,
        136 => 950,
        161 => 1253,
        162 => 1254,
        163 => 1258,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        204 => 1251,
        222 => 874,
        238 => 1250,
        255 => 437,
        _ => return None,
    })
}

fn hex(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).map(|d| d as u8)
}

/// Reads a file; none when it is not one.
pub fn read(data: &[u8]) -> Option<Read> {
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    if !data.trim_ascii_start().starts_with(b"{\\rtf") {
        return None;
    }
    let style = Style {
        font: "Times New Roman".into(),
        size: 24,
        ..Style::default()
    };
    let mut r = Reader {
        b: data,
        i: 0,
        s: State {
            into: Into::Text,
            style: style.clone(),
            font: 0,
            look: Look::default(),
            sl: 0,
            uc: 1,
            hidden: false,
            star: false,
        },
        stack: Vec::new(),
        fonts: Vec::new(),
        colors: Vec::new(),
        color: (None, None, None),
        cp: 1252,
        deff: 0,
        bytes: Vec::new(),
        high: None,
        skip: 0,
        mark: String::new(),
        list: None,
        para: Para::new(style, Look::default()),
        paras: Vec::new(),
        lost: Vec::new(),
        pict: None,
    };
    r.all();
    Some(Read {
        paras: r.paras,
        lost: r.lost,
    })
}

impl Reader<'_> {
    fn all(&mut self) {
        while let Some(&c) = self.b.get(self.i) {
            self.i += 1;
            match c {
                b'{' => {
                    self.flush();
                    self.skip = 0;
                    // Nobody's file goes that deep: it is broken.
                    if self.stack.len() > 200_000 {
                        break;
                    }
                    self.stack.push(self.s.clone());
                    self.s.star = false;
                }
                b'}' => {
                    self.flush();
                    self.skip = 0;
                    let Some(outer) = self.stack.pop() else { break };
                    let inner = std::mem::replace(&mut self.s, outer);
                    if inner.into != self.s.into {
                        self.left(inner.into);
                    }
                    if self.stack.is_empty() {
                        break;
                    }
                }
                b'\\' => self.control(),
                b'\r' | b'\n' | 0 => {}
                c => self.byte(c),
            }
        }
        self.flush();
        // Files end with the end of their last paragraph.
        if !self.para.text.is_empty() || self.paras.is_empty() {
            self.end_para();
        }
    }

    /// A group with something special in it ended.
    fn left(&mut self, into: Into) {
        match into {
            Into::Mark => {
                let first = self.mark.trim_start().chars().next();
                let number = first.is_some_and(|c| c.is_ascii_alphanumeric());
                self.mark.clear();
                let kind = if number { List::Number } else { List::Bullet };
                // "o" is the bullet of a list in a list.
                self.s.look.list = self.list.take().unwrap_or(kind);
            }
            Into::Pn => {
                if let Some(l) = self.list.take() {
                    self.s.look.list = l;
                }
            }
            Into::Pict => self.picture(),
            _ => {}
        }
    }

    /// A picture's group ended: it is a character of the text.
    fn picture(&mut self) {
        let Some(p) = self.pict.take() else { return };
        if self.s.hidden || self.s.into != Into::Text {
            return;
        }
        let kind = match (p.png, p.jpeg) {
            (true, _) => Kind::Png,
            (_, true) => Kind::Jpeg,
            _ if !p.kept.is_empty() => Kind::Kept(p.kept.as_str().into()),
            _ => return self.lose(PICTURES),
        };
        let measured = picture::measure(&p.data);
        let own = match (&kind, measured) {
            (Kind::Png | Kind::Jpeg, Some((k, px))) if k == kind => (px.0 as i32, px.1 as i32),
            (Kind::Png | Kind::Jpeg, _) => return self.lose(PICTURES),
            _ => p.own,
        };
        if p.data.is_empty() || own.0 <= 0 || own.1 <= 0 {
            return self.lose(PICTURES);
        }
        if p.cropped {
            self.lose(CROPS);
        }
        // Without its size in twips: pixels at 96 per inch, or hundredths of a millimetre.
        let pixels = !p.kept.starts_with("\\wmetafile")
            && !p.kept.starts_with("\\emfblip")
            && !p.kept.starts_with("\\pmmetafile")
            && !p.kept.starts_with("\\macpict");
        let goal = |g: i32, own: i32| {
            let own = i64::from(own);
            let g = match g {
                1.. => i64::from(g),
                _ if pixels => own * 15,
                _ => own * 1440 / 2540,
            };
            g.clamp(1, 1_000_000) as i32
        };
        let goal = (goal(p.goal.0, own.0), goal(p.goal.1, own.1));
        let scale = |s: i32| match s {
            1.. => s.min(i32::from(picture::MOST_SCALE)) as u16,
            _ => 100,
        };
        let pict = Picture {
            data: p.data.into(),
            kind,
            own,
            goal,
            scale: (scale(p.scale.0), scale(p.scale.1)),
        };
        let style = Style {
            pict: Some(Arc::new(pict)),
            ..self.s.style.clone()
        };
        self.para.push(OBJECT_STR, &style);
    }

    fn lose(&mut self, what: &'static str) {
        if !self.lost.contains(&what) {
            self.lost.push(what);
        }
    }

    /// A byte of text.
    fn byte(&mut self, c: u8) {
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        if self.s.into == Into::Pict {
            if let (Some(p), Some(d)) = (&mut self.pict, hex(c)) {
                match p.half.take() {
                    Some(h) => p.data.push(h << 4 | d),
                    None => p.half = Some(d),
                }
            }
            return;
        }
        self.bytes.push(c);
    }

    /// The bytes there are become text. None of it breaks a line: paragraphs have none in
    /// them.
    fn flush(&mut self) {
        if self.bytes.is_empty() {
            return;
        }
        let mut bytes = std::mem::take(&mut self.bytes);
        bytes.retain(|b| !matches!(b, b'\r' | b'\n' | 0));
        if bytes.is_ascii() {
            return self.text(&String::from_utf8_lossy(&bytes));
        }
        let font = self.fonts.iter().find(|f| f.id == self.s.font);
        let cp = font.and_then(|f| charset_page(f.charset));
        self.text(&codepage::decode(cp.unwrap_or(self.cp), &bytes));
    }

    fn text(&mut self, t: &str) {
        match self.s.into {
            Into::Text if self.s.hidden => {}
            Into::Text => {
                let style = self.s.style.clone();
                self.para.push(t, &style);
            }
            Into::Mark => self.mark.push_str(t),
            Into::Fonts => {
                for c in t.chars() {
                    match c {
                        ';' => {
                            if let Some(f) = self.fonts.last_mut() {
                                f.name = f.name.trim().to_string();
                            }
                        }
                        c => {
                            if let Some(f) = self.fonts.last_mut() {
                                f.name.push(c);
                            }
                        }
                    }
                }
            }
            Into::Colors => {
                for _ in t.chars().filter(|c| *c == ';') {
                    let c = match std::mem::take(&mut self.color) {
                        (None, None, None) => None,
                        (r, g, b) => {
                            let v = |c: Option<u8>| c.unwrap_or(0);
                            Some([v(r), v(g), v(b)])
                        }
                    };
                    self.colors.push(c);
                }
            }
            Into::Nowhere | Into::Pn | Into::Pict => {}
        }
    }

    /// A character of its own.
    fn char(&mut self, c: char) {
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        self.flush();
        self.text(c.encode_utf8(&mut [0; 4]));
    }

    fn end_para(&mut self) {
        self.flush();
        let style = self.s.style.clone();
        let mut p = std::mem::replace(&mut self.para, Para::new(style.clone(), Look::default()));
        if p.text.is_empty() {
            p = Para::new(style, self.s.look);
        }
        p.look = self.s.look;
        self.paras.push(p);
    }

    /// What follows a backslash.
    fn control(&mut self) {
        let Some(&c) = self.b.get(self.i) else { return };
        self.i += 1;
        if !c.is_ascii_alphabetic() {
            match c {
                b'\'' => {
                    let d = |i: usize| self.b.get(i).copied().and_then(hex);
                    if let (Some(a), Some(b)) = (d(self.i), d(self.i + 1)) {
                        self.i += 2;
                        self.byte(a << 4 | b);
                    }
                }
                b'*' => self.s.star = true,
                b'~' => self.char('\u{A0}'),
                b'_' => self.char('\u{2011}'),
                b'\r' | b'\n' if self.s.into == Into::Text => self.end_para(),
                b'{' | b'}' | b'\\' => self.byte(c),
                _ => {}
            }
            return;
        }
        let start = self.i - 1;
        while self.b.get(self.i).is_some_and(u8::is_ascii_alphabetic) {
            self.i += 1;
        }
        let word = std::str::from_utf8(&self.b[start..self.i]).unwrap_or_default();
        let minus = self.b.get(self.i) == Some(&b'-');
        let mut k = self.i + usize::from(minus);
        let mut n: Option<i32> = None;
        while let Some(d) = self.b.get(k).filter(|d| d.is_ascii_digit()) {
            let v = n.unwrap_or(0).saturating_mul(10);
            n = Some(v.saturating_add(i32::from(d - b'0')));
            k += 1;
        }
        if n.is_some() {
            self.i = k;
        }
        if self.b.get(self.i) == Some(&b' ') {
            self.i += 1;
        }
        let n = n.map(|n| if minus { -n } else { n });
        self.word(word, n);
    }

    fn word(&mut self, w: &str, n: Option<i32>) {
        if w == "bin" {
            let n = usize::try_from(n.unwrap_or(0)).unwrap_or(0);
            let end = self.i.saturating_add(n).min(self.b.len());
            if self.s.into == Into::Pict
                && let Some(p) = &mut self.pict
            {
                p.data.extend_from_slice(&self.b[self.i..end]);
            }
            self.i = end;
            return;
        }
        if w == "u" {
            return self.unicode(n.unwrap_or(0));
        }
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        self.flush();
        let star = std::mem::take(&mut self.s.star);
        let on = n != Some(0);
        match self.s.into {
            Into::Nowhere => return,
            Into::Fonts => {
                match w {
                    "f" => self.fonts.push(Font {
                        id: n.unwrap_or(0),
                        ..Font::default()
                    }),
                    "fcharset" => {
                        if let Some(f) = self.fonts.last_mut() {
                            f.charset = n.unwrap_or(0);
                        }
                    }
                    _ if star => self.s.into = Into::Nowhere,
                    _ => {}
                }
                return;
            }
            Into::Colors => {
                let v = Some(n.unwrap_or(0).clamp(0, 255) as u8);
                match w {
                    "red" => self.color.0 = v,
                    "green" => self.color.1 = v,
                    "blue" => self.color.2 = v,
                    _ => {}
                }
                return;
            }
            Into::Pn => {
                match w {
                    "pnlvlblt" => self.list = Some(List::Bullet),
                    "pnlvlbody" | "pnlvl" => self.list = Some(List::Number),
                    _ => {}
                }
                return;
            }
            Into::Mark => {
                // Its looks are not the text's.
                if w == "f" {
                    self.s.font = n.unwrap_or(0);
                }
                return;
            }
            Into::Pict => {
                if star {
                    // `\*\picprop`, `\*\blipuid` and the like.
                    self.s.into = Into::Nowhere;
                } else if let Some(p) = &mut self.pict {
                    p.word(w, n);
                }
                return;
            }
            Into::Text => {}
        }
        if self.group(w, star) {
            return;
        }
        let color = self.color_at(n);
        let s = &mut self.s;
        match w {
            "ansicpg" => self.cp = u32::try_from(n.unwrap_or(1252)).unwrap_or(1252),
            "deff" => self.deff = n.unwrap_or(0),
            "uc" => s.uc = usize::try_from(n.unwrap_or(1)).unwrap_or(1).min(16),
            // Letters.
            "plain" => {
                s.style = Style {
                    font: s.style.font.clone(),
                    size: 24,
                    ..Style::default()
                };
                s.hidden = false;
                self.set_font(self.deff);
            }
            "f" => self.set_font(n.unwrap_or(0)),
            "fs" => s.style.size = n.unwrap_or(24).clamp(2, 3276) as u16,
            "b" => s.style.bold = on,
            "i" => s.style.italic = on,
            "strike" | "striked" => s.style.strike = on,
            "ulnone" => s.style.underline = false,
            "ul" | "uld" | "uldash" | "uldashd" | "uldashdd" | "uldb" | "ulth" | "ulw"
            | "ulwave" | "ulhwave" | "ulldash" | "ulthd" => s.style.underline = on,
            "cf" => s.style.color = color,
            "highlight" | "cb" | "chcbpat" => s.style.back = color,
            "v" => {
                s.hidden = on;
                self.lose(EFFECTS);
            }
            "sub" | "super" | "up" | "dn" | "caps" | "scaps" | "outl" | "shad" | "embo"
            | "impr"
                if on =>
            {
                self.lose(EFFECTS);
            }
            // Paragraphs.
            "pard" => s.look = Look::default(),
            "ql" => s.look.align = Align::Left,
            "qc" => s.look.align = Align::Center,
            "qr" => s.look.align = Align::Right,
            "qj" => s.look.align = Align::Justify,
            "li" | "lin" => s.look.indent = n.unwrap_or(0).clamp(0, 12_000),
            "fi" => s.look.first = n.unwrap_or(0).clamp(-12_000, 12_000),
            "sb" => s.look.before = n.unwrap_or(0).clamp(0, 4000),
            "sa" => s.look.after = n.unwrap_or(0).clamp(0, 4000),
            "sl" => s.sl = n.unwrap_or(0),
            "slmult" => {
                // In 240ths of a line.
                if n == Some(1) && s.sl > 0 {
                    s.look.spacing = (s.sl.min(10_000) * 10 / 24).clamp(50, 500) as u16;
                }
            }
            "ls" if on && s.look.list == List::None => s.look.list = List::Bullet,
            "par" | "row" | "nestrow" => self.end_para(),
            "line" => self.end_para(),
            "sect" | "page" | "column" => {
                self.lose(PAGES);
                self.end_para();
            }
            "cols" if n.is_some_and(|n| n > 1) => self.lose(PAGES),
            "trowd" => self.lose(TABLES),
            // Characters.
            "tab" | "cell" | "nestcell" => self.char('\t'),
            "emdash" => self.char('—'),
            "endash" => self.char('–'),
            "bullet" => self.char('•'),
            "lquote" => self.char('‘'),
            "rquote" => self.char('’'),
            "ldblquote" => self.char('“'),
            "rdblquote" => self.char('”'),
            "emspace" => self.char('\u{2003}'),
            "enspace" => self.char('\u{2002}'),
            _ => {}
        }
    }

    /// A word that a group with a purpose begins with; whether it was one.
    fn group(&mut self, w: &str, star: bool) -> bool {
        let into = match w {
            "fonttbl" => Into::Fonts,
            "colortbl" => Into::Colors,
            "pntext" | "listtext" => {
                self.mark.clear();
                Into::Mark
            }
            "pn" => Into::Pn,
            // The same again, for others.
            "nonshppict" | "nonesttables" => Into::Nowhere,
            // Word's picture: one in it.
            "shppict" => return true,
            "pict" => {
                self.pict = Some(Pict {
                    scale: (100, 100),
                    ..Pict::default()
                });
                Into::Pict
            }
            "objdata" | "shp" | "shpinst" | "do" => {
                self.lose(OBJECTS);
                Into::Nowhere
            }
            "header" | "headerl" | "headerr" | "headerf" | "footer" | "footerl" | "footerr"
            | "footerf" => {
                self.lose(HEADERS);
                Into::Nowhere
            }
            "footnote" | "annotation" | "atnid" | "atnauthor" => {
                self.lose(NOTES);
                Into::Nowhere
            }
            "fldinst" => {
                self.lose(LINKS);
                Into::Nowhere
            }
            "stylesheet" | "info" | "listtable" | "listoverridetable" | "revtbl" | "rsidtbl"
            | "pgdsctbl" | "filetbl" | "xmlnstbl" | "themedata" | "template" | "pntxta"
            | "pntxtb" => Into::Nowhere,
            _ if star => Into::Nowhere,
            _ => return false,
        };
        self.s.into = into;
        true
    }

    fn set_font(&mut self, id: i32) {
        self.s.font = id;
        if let Some(f) = self.fonts.iter().find(|f| f.id == id)
            && !f.name.is_empty()
        {
            // "Arial CE" is Arial, with other letters.
            let name = f.name.as_str();
            let cut = [
                " CE",
                " Cyr",
                " Greek",
                " Tur",
                " (Hebrew)",
                " (Arabic)",
                " Baltic",
            ]
            .iter()
            .find_map(|e| name.strip_suffix(e));
            let name = cut.unwrap_or(name);
            if &*self.s.style.font != name {
                self.s.style.font = name.into();
            }
        }
    }

    fn color_at(&self, n: Option<i32>) -> Option<Rgb> {
        let i = usize::try_from(n.unwrap_or(0)).ok()?;
        self.colors.get(i).copied().flatten()
    }

    fn unicode(&mut self, n: i32) {
        self.flush();
        let unit = n as u16;
        let c = match unit {
            0xD800..0xDC00 => {
                self.high = Some(unit);
                None
            }
            0xDC00..0xE000 => self
                .high
                .take()
                .and_then(|h| char::decode_utf16([h, unit]).next())
                .and_then(Result::ok),
            u => char::from_u32(u32::from(u)),
        };
        if let Some(c) = c.filter(|c| !matches!(c, '\r' | '\n' | '\0')) {
            self.text(c.encode_utf8(&mut [0; 4]));
        }
        self.skip = self.s.uc;
    }
}

impl Pict {
    fn word(&mut self, w: &str, n: Option<i32>) {
        let v = n.unwrap_or(0);
        match w {
            "pngblip" => self.png = true,
            "jpegblip" => self.jpeg = true,
            "picw" => self.own.0 = v,
            "pich" => self.own.1 = v,
            "picwgoal" => self.goal.0 = v,
            "pichgoal" => self.goal.1 = v,
            "picscalex" => self.scale.0 = v,
            "picscaley" => self.scale.1 = v,
            "piccropl" | "piccropr" | "piccropt" | "piccropb" if v != 0 => self.cropped = true,
            "wmetafile" | "pmmetafile" | "dibitmap" | "wbitmap" | "wbmbitspixel" | "wbmplanes"
            | "wbmwidthbytes" | "emfblip" | "macpict" | "picbmp" | "picbpp" => {
                self.kept.push('\\');
                self.kept.push_str(w);
                if let Some(n) = n {
                    self.kept.push_str(&n.to_string());
                }
            }
            _ => {}
        }
    }
}

// --- Writing --------------------------------------------------------------------------------

fn index<T: PartialEq + Clone>(v: &mut Vec<T>, x: &T) -> usize {
    match v.iter().position(|y| y == x) {
        Some(i) => i,
        None => {
            v.push(x.clone());
            v.len() - 1
        }
    }
}

fn escape(out: &mut String, t: &str) {
    for c in t.chars() {
        match c {
            '\\' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            '\t' => out.push_str("\\tab "),
            '\u{A0}' => out.push_str("\\~"),
            ' '..='~' => out.push(c),
            c if c.is_control() => {}
            c => {
                for u in c.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!("\\u{}?", *u as i16));
                }
            }
        }
    }
}

/// Writes paragraphs as a file.
pub fn write(paras: &[impl AsRef<Para>]) -> String {
    let mut fonts: Vec<Arc<str>> = Vec::new();
    let mut colors: Vec<Rgb> = Vec::new();
    for p in paras {
        for s in &p.as_ref().spans {
            index(&mut fonts, &s.style.font);
            for c in [s.style.color, s.style.back].into_iter().flatten() {
                index(&mut colors, &c);
            }
        }
    }
    let symbol = fonts.len();
    let mut o = String::from("{\\rtf1\\ansi\\ansicpg1252\\deff0\\uc1{\\fonttbl");
    for (i, f) in fonts.iter().enumerate() {
        o.push_str(&format!("{{\\f{i}\\fnil\\fcharset0 "));
        escape(&mut o, f);
        o.push_str(";}");
    }
    if paras.iter().any(|p| p.as_ref().look.list == List::Bullet) {
        o.push_str(&format!("{{\\f{symbol}\\fnil\\fcharset2 Symbol;}}"));
    }
    o.push_str("}\r\n");
    if !colors.is_empty() {
        o.push_str("{\\colortbl ;");
        for [r, g, b] in &colors {
            o.push_str(&format!("\\red{r}\\green{g}\\blue{b};"));
        }
        o.push_str("}\r\n");
    }
    o.push_str("{\\*\\generator CrowShell Write;}\\viewkind4\r\n");
    let mut number = 0;
    for p in paras {
        let p = p.as_ref();
        let l = &p.look;
        o.push_str("\\pard");
        match l.list {
            List::None => number = 0,
            List::Bullet => o.push_str(&format!(
                "{{\\pntext\\f{symbol}\\'B7\\tab}}{{\\*\\pn\\pnlvlblt\\pnf{symbol}\\pnindent0{{\\pntxtb\\'B7}}}}"
            )),
            List::Number => {
                number += 1;
                o.push_str(&format!(
                    "{{\\pntext\\f0 {number}.\\tab}}{{\\*\\pn\\pnlvlbody\\pnf0\\pnindent0\\pnstart1\\pndec{{\\pntxta.}}}}"
                ));
            }
        }
        for (name, v) in [
            ("fi", l.first),
            ("li", l.indent),
            ("sb", l.before),
            ("sa", l.after),
        ] {
            if v != 0 {
                o.push_str(&format!("\\{name}{v}"));
            }
        }
        if l.spacing != 100 {
            o.push_str(&format!(
                "\\sl{}\\slmult1",
                (i32::from(l.spacing) * 24 + 9) / 10
            ));
        }
        o.push_str(match l.align {
            Align::Left => "",
            Align::Center => "\\qc",
            Align::Right => "\\qr",
            Align::Justify => "\\qj",
        });
        let mut at = 0;
        for s in &p.spans {
            let y = &s.style;
            let f = fonts.iter().position(|f| *f == y.font).unwrap_or(0);
            o.push_str(&format!("\\plain\\f{f}\\fs{}", y.size));
            for (on, w) in [
                (y.bold, "\\b"),
                (y.italic, "\\i"),
                (y.underline, "\\ul"),
                (y.strike, "\\strike"),
            ] {
                if on {
                    o.push_str(w);
                }
            }
            for (c, w) in [(y.color, "cf"), (y.back, "highlight")] {
                if let Some(i) = c.and_then(|c| colors.iter().position(|d| *d == c)) {
                    o.push_str(&format!("\\{w}{}", i + 1));
                }
            }
            o.push(' ');
            let text = &p.text[at..at + s.len];
            match &y.pict {
                Some(pict) => {
                    for _ in text.chars().filter(|c| *c == OBJECT) {
                        write_picture(&mut o, pict);
                    }
                }
                None => escape(&mut o, text),
            }
            at += s.len;
        }
        o.push_str("\\par\r\n");
    }
    o.push('}');
    o
}

/// A picture as Word and WordPad read it: `{\\pict\\pngblip\\picw..\\pich.. hex}`.
fn write_picture(o: &mut String, p: &Picture) {
    use std::fmt::Write as _;
    let kind: &str = match &p.kind {
        Kind::Png => "\\pngblip",
        Kind::Jpeg => "\\jpegblip",
        Kind::Kept(words) => words,
    };
    let _ = write!(
        o,
        "{{\\pict{kind}\\picw{}\\pich{}\\picwgoal{}\\pichgoal{}",
        p.own.0, p.own.1, p.goal.0, p.goal.1
    );
    if p.scale != (100, 100) {
        let _ = write!(o, "\\picscalex{}\\picscaley{}", p.scale.0, p.scale.1);
    }
    o.reserve(p.data.len() * 2 + p.data.len() / 32 + 4);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for line in p.data.chunks(64) {
        o.push_str("\r\n");
        for b in line {
            o.push(char::from(HEX[usize::from(b >> 4)]));
            o.push(char::from(HEX[usize::from(b & 15)]));
        }
    }
    o.push('}');
}

/// For lists of paragraphs of one's own and of shared ones.
impl AsRef<Para> for Para {
    fn as_ref(&self) -> &Para {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(r: &Read) -> Vec<&str> {
        r.paras.iter().map(|p| p.text.as_str()).collect()
    }

    #[test]
    fn what_wordpad_writes() {
        let f = br"{\rtf1\ansi\ansicpg1252\deff0\nouicompat{\fonttbl{\f0\fnil\fcharset0 Calibri;}{\f1\fnil\fcharset2 Symbol;}}
{\colortbl ;\red255\green0\blue0;}
{\*\generator Riched20 10.0}\viewkind4\uc1
\pard\sa200\sl276\slmult1\f0\fs22\lang9 Caf\'e9 \b bold\b0  and \cf1\i red\cf0\i0 .\par
\pard{\pntext\f1\'B7\tab}{\*\pn\pnlvlblt\pnf1\pnindent0{\pntxtb\'B7}}\fi-360\li720 one\par
{\pntext\f1\'B7\tab}two\par
\pard\qc\u8364? \u-10179?\u-8704?\{x\}\par
}";
        let r = read(f).unwrap();
        assert_eq!(
            texts(&r),
            ["Café bold and red.", "one", "two", "€ \u{1F600}{x}"]
        );
        assert!(r.lost.is_empty(), "{:?}", r.lost);
        let p = &r.paras[0];
        assert_eq!((p.look.after, p.look.spacing), (200, 115));
        assert_eq!(&*p.spans[0].style.font, "Calibri");
        assert_eq!(p.spans[0].style.size, 22);
        assert!(p.spans[1].style.bold && !p.spans[2].style.bold);
        let red = &p.spans[3].style;
        assert!(red.italic && red.color == Some([255, 0, 0]));
        assert_eq!(p.spans[4].style.color, None);
        assert_eq!(r.paras[1].look.list, List::Bullet);
        assert_eq!(r.paras[2].look.list, List::Bullet);
        assert_eq!(r.paras[2].look.indent, 720);
        assert_eq!(r.paras[3].look.align, Align::Center);
        assert_eq!(r.paras[3].look.list, List::None);
    }

    #[test]
    fn what_is_lost_is_told() {
        let f = br"{\rtf1\ansi{\fonttbl{\f0\froman\fcharset204{\*\panose 020}Times New Roman Cyr{\*\falt Times};}}
{\stylesheet{\s0 Normal;}}{\info{\title Secret}}
{\header a header\par}\f0 \'cf\'f0\'e8 {\pict\pngblip\bin2 }}}{\field{\*\fldinst HYPERLINK x}{\fldrslt a link}}
\trowd\cellx100\intbl a\cell b\cell\row {\*\whatever new {\deep thing}}x{\super 2}}";
        let r = read(f).unwrap();
        assert_eq!(texts(&r), ["При a linka\tb\t", "x2"]);
        assert_eq!(&*r.paras[0].spans[0].style.font, "Times New Roman");
        for l in [HEADERS, PICTURES, LINKS, TABLES, EFFECTS] {
            assert!(r.lost.contains(&l), "{l}");
        }
        assert_eq!(r.lost.len(), 5);
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Pictures as Word writes them (in `\shppict`, again as a metafile for others) and as
    /// WordPad does, read, written and read again.
    #[test]
    fn pictures_there_and_back() {
        use crate::picture::tests::{jpeg, png};
        let (png, jpg) = (png(4, 2), jpeg(3, 2));
        let f = format!(
            r"{{\rtf1\ansi{{\fonttbl{{\f0 Calibri;}}}}\f0\fs22 a{{\*\shppict{{\pict{{\*\picprop{{\sp{{\sn wzName}}{{\sv x}}}}}}\picscalex50\picscaley50\piccropl0\picw4\pich2\picwgoal60\pichgoal30\pngblip\bliptag1{{\*\blipuid 0123}}
{}}}}}{{\nonshppict{{\pict\wmetafile8\picw4\pich2 0100}}}}b{{\pict\jpegblip\picw3\pich2 {}}}\par}}",
            hex(&png),
            hex(&jpg)
        );
        let r = read(f.as_bytes()).unwrap();
        assert!(r.lost.is_empty(), "{:?}", r.lost);
        assert_eq!(texts(&r), ["a\u{FFFC}b\u{FFFC}"]);
        let picts: Vec<&Picture> = r.paras[0]
            .spans
            .iter()
            .filter_map(|s| s.style.pict.as_deref())
            .collect();
        let (a, b) = (picts[0], picts[1]);
        assert_eq!(
            (&a.kind, a.own, a.goal, a.scale),
            (&Kind::Png, (4, 2), (60, 30), (50, 50))
        );
        assert_eq!(&*a.data, &png[..]);
        assert_eq!(
            (&b.kind, b.own, b.goal, b.scale),
            (&Kind::Jpeg, (3, 2), (45, 30), (100, 100))
        );
        assert_eq!(&*b.data, &jpg[..]);
        assert_eq!(r.paras[0].spans[0].style.size, 22);
        let again = read(write(&r.paras).as_bytes()).unwrap();
        assert_eq!(again.paras, r.paras);
        assert!(again.lost.is_empty());
        // WordPad's: a metafile, kept as it came and written back the same.
        let w = br"{\rtf1 x{\pict{\*\picprop}\wmetafile8\picw2117\pich1270\picwgoal1200\pichgoal720 0100090000
03}\par}";
        let r = read(w).unwrap();
        let p = r.paras[0].spans[1].style.pict.clone().unwrap();
        assert_eq!(p.kind, Kind::Kept("\\wmetafile8".into()));
        assert_eq!(
            (p.own, p.goal, &*p.data),
            ((2117, 1270), (1200, 720), &[1, 0, 9, 0, 0, 3][..])
        );
        assert!(p.shown());
        let out = write(&r.paras);
        assert!(out.contains(
            "{\\pict\\wmetafile8\\picw2117\\pich1270\\picwgoal1200\\pichgoal720\r\n010009000003}"
        ));
        assert_eq!(read(out.as_bytes()).unwrap().paras, r.paras);
        // Bytes as they are (`\bin`), a size the file does not say, and what is not one.
        let mut b = br"{\rtf1{\pict\pngblip\bin".to_vec();
        b.extend(format!("{} ", png.len()).bytes());
        b.extend(&png);
        b.extend(br"}{\pict\pngblip 0102}{\pict 00}{\pict\emfblip}{\v{\pict\jpegblip ffd8}}\par}");
        let r = read(&b).unwrap();
        assert_eq!(texts(&r), ["\u{FFFC}"]);
        let p = r.paras[0].spans[0].style.pict.clone().unwrap();
        assert_eq!((p.own, p.goal, &*p.data), ((4, 2), (60, 30), &png[..]));
        assert_eq!(r.lost, [PICTURES, EFFECTS]);
    }

    #[test]
    fn broken_files_do_no_harm() {
        let whole = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}\f0\fs24 a\'e9\u8364?\bin2 xx{\b b}\par}";
        for n in 0..whole.len() {
            let _ = read(&whole[..n]);
        }
        for f in [
            &b"{\\rtf1"[..],
            b"{\\rtf1 }}}}",
            b"{\\rtf1\\bin99999999 a}",
            b"{\\rtf1\\fs-5\\u99999999999 \\'zz\\'4}",
            b"{\\rtf1\\li-99999999\\cf-1\\f-3 x}",
        ] {
            assert!(read(f).is_some());
        }
        assert!(read(b"hello").is_none());
        let deep = [b"{\\rtf1".to_vec(), vec![b'{'; 100_000]].concat();
        assert!(read(&deep).is_some());
    }

    /// Anything at all, read; and what came of it comes back the same.
    #[test]
    fn nonsense_does_no_harm() {
        let mut x = 0x9E37_79B9u32;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as usize % n
        };
        let words = [
            "{",
            "}",
            "\\",
            "\\par ",
            "\\pard",
            "\\b",
            "\\b0 ",
            "\\i",
            "\\plain",
            "\\f1 ",
            "\\fs9 ",
            "\\fs999999999 ",
            "\\u8364?",
            "\\u-10179?",
            "\\u-8704?",
            "\\uc3 ",
            "\\'e9",
            "\\'0d",
            "\\'0a",
            "\\'00",
            "\\'",
            "\\bin3 ",
            "\\bin99999999999 ",
            "\\sl2147483647",
            "\\slmult1",
            "\\li-9999999999",
            "\\fi-360",
            "\\li720",
            "\\pntext",
            "{\\*\\pn\\pnlvlblt}",
            "{\\fonttbl",
            "{\\f1\\fcharset204 Arial Cyr;}",
            "{\\colortbl ;\\red300\\green-4\\blue7;}",
            "\\cf1 ",
            "\\highlight1 ",
            "\\ansicpg65001",
            "\\ansicpg932 ",
            "\\ansicpg99999999 ",
            "\\v ",
            "\\v0 ",
            "\\cell",
            "\\row",
            "\\line ",
            "\\~",
            "\\_",
            "\\*",
            "text ",
            "caf\u{e9}",
            "\u{1F600}",
            "\r\n",
            "\0",
            ";",
            "\\ls1 ",
            "{\\listtext 1.\\tab}",
            "\\qj",
        ];
        for _ in 0..crate::fuzz::rounds(3000) {
            let mut f = b"{\\rtf1\\ansi ".to_vec();
            for _ in 0..next(60) {
                f.extend_from_slice(words[next(words.len())].as_bytes());
            }
            for _ in 0..next(4) {
                let at = next(f.len());
                f[at] = next(256) as u8;
            }
            let Some(r) = read(&f) else { continue };
            for p in &r.paras {
                assert!(!p.text.contains(['\n', '\r']));
                let all: usize = p.spans.iter().map(|s| s.len).sum();
                assert_eq!(all, p.text.len());
            }
            let again = read(write(&r.paras).as_bytes()).unwrap();
            assert_eq!(again.paras.len(), r.paras.len());
            for (a, b) in r.paras.iter().zip(&again.paras) {
                let shown: String = a
                    .text
                    .chars()
                    .filter(|c| *c == '\t' || !c.is_control())
                    .collect();
                assert_eq!(b.text, shown, "{}", String::from_utf8_lossy(&f));
                assert_eq!(a.look, b.look);
                let sound = |s: &crate::model::Span| {
                    s.style
                        .font
                        .bytes()
                        .all(|b| b.is_ascii_alphabetic() || b == b' ')
                        && s.style.font.trim() == &*s.style.font
                };
                if shown == a.text && a.spans.iter().all(sound) {
                    assert_eq!(a.spans, b.spans, "{}", String::from_utf8_lossy(&f));
                }
            }
        }
    }

    #[test]
    fn there_and_back() {
        let plain = Style::default();
        let fancy = Style {
            font: "Comic Sans MS".into(),
            size: 37,
            bold: true,
            italic: true,
            underline: true,
            strike: true,
            color: Some([1, 2, 3]),
            back: Some([255, 255, 0]),
            pict: None,
        };
        let mut a = Para::new(plain.clone(), Look::default());
        a.push("Plain {\\} ", &plain);
        a.push("fancy\té😀\u{A0}", &fancy);
        let look = Look {
            align: Align::Justify,
            list: List::None,
            indent: 300,
            first: 200,
            before: 60,
            after: 120,
            spacing: 150,
        };
        let empty = Para::new(fancy.clone(), look);
        let mut all = vec![a.clone(), empty, a.clone()];
        for (i, list) in [List::Bullet, List::Number, List::Number]
            .into_iter()
            .enumerate()
        {
            let mut p = a.clone();
            p.look = Look {
                list,
                indent: 720 + i as i32,
                first: -360,
                ..Look::default()
            };
            all.push(p);
        }
        let r = read(write(&all).as_bytes()).unwrap();
        assert_eq!(r.paras, all);
        assert!(r.lost.is_empty());
        // Nothing at all is a paragraph of nothing.
        let r = read(write(&[Para::new(plain, Look::default())]).as_bytes()).unwrap();
        assert_eq!(texts(&r), [""]);
    }
}
