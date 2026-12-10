//! Text copied in a browser, as paragraphs: bold, italic, underlined and struck out, headings
//! and lists. Colors, fonts and sizes stay behind (white letters of a dark page would not be
//! seen on paper), and so do pictures; cells of a table are parted by tabs.
//!
//! <https://learn.microsoft.com/en-us/windows/win32/dataxchg/html-clipboard-format>

use crate::model::{List, Look, Para, STEP, Style};

/// What a tag is in, to go back to when it ends.
struct Open {
    tag: String,
    style: Style,
    /// Spaces and line breaks are meant.
    pre: bool,
    /// Nothing in it is shown.
    hidden: bool,
    lists: usize,
}

struct Reader {
    out: Vec<Para>,
    para: Para,
    style: Style,
    pre: bool,
    hidden: bool,
    /// The lists it is in, inner ones last.
    lists: Vec<List>,
    /// The next paragraph begins a list item.
    item: bool,
    /// The next paragraph stands apart from the one before.
    apart: bool,
    open: Vec<Open>,
    /// Space that counts only if something comes after it.
    space: bool,
}

/// The part of the clipboard's HTML that was copied.
fn fragment(s: &str) -> &str {
    const FROM: &str = "<!--StartFragment";
    const TO: &str = "<!--EndFragment";
    let from = s.find(FROM).and_then(|i| {
        let end = s[i..].find("-->")? + i + 3;
        Some(end)
    });
    // Without the marks, what comes after the header, which has none of these.
    let head = s.starts_with("Version:");
    let from = from.or_else(|| s.find('<').filter(|_| head)).unwrap_or(0);
    let s = &s[from..];
    &s[..s.find(TO).unwrap_or(s.len())]
}

/// Reads what a browser put on the clipboard, with letters that look like `style` where
/// nothing else is said. `None` when nothing is written there.
pub fn read(html: &str, style: &Style) -> Option<Vec<Para>> {
    let mut r = Reader {
        out: Vec::new(),
        para: Para::new(style.clone(), Look::default()),
        style: style.clone(),
        pre: false,
        hidden: false,
        lists: Vec::new(),
        item: false,
        apart: false,
        open: Vec::new(),
        space: false,
    };
    let mut rest = fragment(html);
    while !rest.is_empty() {
        let (text, more) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
        r.text(&entities(text));
        rest = more;
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |i| &comment[i + 3..]);
        } else if let Some(tag) = rest.strip_prefix('<') {
            let end = tag_end(tag);
            r.tag(&tag[..end]);
            rest = tag.get(end + 1..).unwrap_or("");
        }
    }
    r.paragraph();
    let some = r.out.iter().any(|p| !p.text.trim().is_empty());
    some.then_some(r.out)
}

/// Where a tag ends: at a `>` that is not in quotes.
fn tag_end(s: &str) -> usize {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (None, '>') => return i,
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if q == c => quote = None,
            _ => {}
        }
    }
    s.len()
}

/// What an attribute of a tag says.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut s = tag;
    while let Some(i) = s.find('=') {
        let (left, right) = (s[..i].trim_end(), s[i + 1..].trim_start());
        let is = left
            .rsplit(char::is_whitespace)
            .next()
            .is_some_and(|n| n.eq_ignore_ascii_case(name));
        let quote = right.chars().next().filter(|c| matches!(c, '"' | '\''));
        let (value, rest) = match quote {
            Some(q) => right[1..].split_once(q).unwrap_or((&right[1..], "")),
            None => right.split_at(right.find(char::is_whitespace).unwrap_or(right.len())),
        };
        if is {
            return Some(value);
        }
        s = rest;
    }
    None
}

/// Text with what is written with an ampersand in it.
fn entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let end = rest.find(';').filter(|e| *e <= 10);
        let c = end.and_then(|e| {
            let name = &rest[..e];
            match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{A0}'),
                "ndash" => Some('–'),
                "mdash" => Some('—'),
                "hellip" => Some('…'),
                "bull" => Some('•'),
                "copy" => Some('©'),
                _ => {
                    let n = name.strip_prefix('#')?;
                    let n = match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16),
                        None => n.parse(),
                    };
                    char::from_u32(n.ok()?).filter(|c| !c.is_control())
                }
            }
        });
        match (c, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}

impl Reader {
    /// Ends the paragraph that is being read, if there is something in it.
    fn paragraph(&mut self) {
        self.space = false;
        if self.para.text.trim().is_empty() {
            self.para = Para::new(self.style.clone(), Look::default());
            return;
        }
        let mut p = std::mem::replace(
            &mut self.para,
            Para::new(self.style.clone(), Look::default()),
        );
        let end = p.text.trim_end_matches(' ').len();
        if end < p.text.len() {
            p = p.part(0, end);
        }
        let depth = self.lists.len() as i32;
        if depth > 0 {
            p.look.indent = STEP * depth.min(9);
            if std::mem::take(&mut self.item) {
                p.look.list = *self.lists.last().unwrap_or(&List::Bullet);
                p.look.first = -STEP / 2;
            }
        }
        // As far apart as they were: half a line.
        if std::mem::take(&mut self.apart) && !self.out.is_empty() {
            p.look.before = 160;
        }
        self.out.push(p);
    }

    fn push(&mut self, s: &str) {
        let style = self.style.clone();
        self.para.push(s, &style);
    }

    fn text(&mut self, s: &str) {
        if self.hidden {
            return;
        }
        if self.pre {
            for (i, l) in s.split('\n').enumerate() {
                if i > 0 {
                    self.line();
                }
                self.push(&l.trim_end_matches('\r').replace('\u{A0}', " "));
            }
            return;
        }
        let mut words = String::new();
        for c in s.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r') {
                self.space = true;
                continue;
            }
            let first = words.is_empty() && self.para.text.is_empty();
            let again = words.is_empty() && self.para.text.ends_with(' ');
            if self.space && !first && !again {
                words.push(' ');
            }
            self.space = false;
            words.push(if c == '\u{A0}' { ' ' } else { c });
        }
        self.push(&words);
    }

    /// A line that ends: the next one is a paragraph too. An empty one counts.
    fn line(&mut self) {
        if self.para.text.is_empty() && !self.out.is_empty() {
            self.out
                .push(Para::new(self.style.clone(), Look::default()));
        }
        self.paragraph();
    }

    fn tag(&mut self, tag: &str) {
        let (end, tag) = match tag.strip_prefix('/') {
            Some(t) => (true, t),
            None => (false, tag),
        };
        let name = tag
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.is_empty() || name.starts_with(['!', '?']) {
            return;
        }
        // A space before a word that looks different is of what comes before.
        if self.space && !self.para.text.is_empty() && !self.para.text.ends_with(' ') {
            self.push(" ");
            self.space = false;
        }
        let apart = matches!(
            name.as_str(),
            "p" | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "blockquote"
                | "pre"
                | "table"
                | "ul"
                | "ol"
                | "dl"
        );
        let block = apart
            || matches!(
                name.as_str(),
                "div"
                    | "li"
                    | "tr"
                    | "section"
                    | "article"
                    | "header"
                    | "footer"
                    | "main"
                    | "nav"
                    | "aside"
                    | "dt"
                    | "dd"
                    | "figure"
                    | "figcaption"
                    | "form"
                    | "hr"
                    | "body"
                    | "address"
                    | "details"
                    | "summary"
                    | "fieldset"
            );
        match name.as_str() {
            "br" if self.hidden => return,
            "br" => return self.line(),
            "hr" => return self.paragraph(),
            "td" | "th" if end && !self.para.text.is_empty() && !self.hidden => self.push("\t"),
            _ => {}
        }
        if block {
            self.paragraph();
            // A list in another follows it at once.
            if apart && self.lists.len() < 2 && !(self.item && matches!(name.as_str(), "ul" | "ol"))
            {
                self.apart = true;
            }
        }
        if end {
            let Some(i) = self.open.iter().rposition(|o| o.tag == name) else {
                return;
            };
            if let Some(o) = self.open.drain(i..).next() {
                (self.style, self.pre, self.hidden) = (o.style, o.pre, o.hidden);
                self.lists.truncate(o.lists);
            }
            if self.para.text.is_empty() {
                self.para = Para::new(self.style.clone(), Look::default());
            }
            return;
        }
        // What has no end.
        if tag.trim_end().ends_with('/')
            || matches!(
                name.as_str(),
                "img" | "input" | "meta" | "link" | "wbr" | "col" | "source" | "area" | "base"
            )
        {
            return;
        }
        self.open.push(Open {
            tag: name.clone(),
            style: self.style.clone(),
            pre: self.pre,
            hidden: self.hidden,
            lists: self.lists.len(),
        });
        let s = &mut self.style;
        let heading = |s: &mut Style, size: u16| {
            s.bold = true;
            s.size = s.size.max(size);
        };
        match name.as_str() {
            "b" | "strong" | "th" => s.bold = true,
            "i" | "em" | "cite" | "dfn" => s.italic = true,
            "u" | "ins" => s.underline = true,
            "s" | "del" | "strike" => s.strike = true,
            "h1" => heading(s, 40),
            "h2" => heading(s, 32),
            "h3" => heading(s, 28),
            "h4" | "h5" | "h6" => heading(s, 24),
            "pre" | "textarea" => self.pre = true,
            "ul" => self.lists.push(List::Bullet),
            "ol" => self.lists.push(List::Number),
            "li" => self.item = true,
            "head" | "style" | "script" | "title" | "template" | "noscript" | "svg" | "select" => {
                self.hidden = true;
            }
            _ => {}
        }
        if let Some(css) = attribute(tag, "style") {
            self.css(css);
        }
        if self.para.text.is_empty() {
            self.para = Para::new(self.style.clone(), Look::default());
        }
    }

    /// What is written of how something looks.
    fn css(&mut self, css: &str) {
        for line in css.split(';') {
            let Some((what, how)) = line.split_once(':') else {
                continue;
            };
            let how = how.trim().to_ascii_lowercase();
            let s = &mut self.style;
            match what.trim().to_ascii_lowercase().as_str() {
                "font-weight" => {
                    let n: Option<u32> = how.parse().ok();
                    match n {
                        Some(n) => s.bold = n >= 600,
                        None if how.starts_with("bold") => s.bold = true,
                        None if how == "normal" => s.bold = false,
                        None => {}
                    }
                }
                "font-style" => s.italic = how.starts_with("italic") || how.starts_with("oblique"),
                "text-decoration" | "text-decoration-line" => {
                    // A line of the outside goes on inside: "none" does not end it.
                    s.underline |= how.contains("underline");
                    s.strike |= how.contains("line-through");
                }
                "white-space" => self.pre = how.starts_with("pre") && how != "pre-line",
                "display" if how == "none" => self.hidden = true,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(html: &str) -> Vec<Para> {
        read(html, &Style::default()).unwrap_or_default()
    }

    /// Each paragraph, what is bold in it in stars, what is in italics in slashes.
    fn shown(html: &str) -> Vec<String> {
        let one = |p: &Para| {
            let mut s = match p.look.list {
                List::None => String::new(),
                List::Bullet => "- ".into(),
                List::Number => "1. ".into(),
            };
            let mut at = 0;
            for span in &p.spans {
                let t = &p.text[at..at + span.len];
                at += span.len;
                let mark = match (span.style.bold, span.style.italic) {
                    (true, _) => "*",
                    (_, true) => "/",
                    _ => "",
                };
                s.push_str(&format!("{mark}{t}{mark}"));
            }
            s
        };
        all(html).iter().map(one).collect()
    }

    #[test]
    fn what_a_browser_copies() {
        let chrome = "Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000400\r\n\
            StartFragment:0000000141\r\nEndFragment:0000000364\r\n<html>\r\n<body>\r\n\
            <!--StartFragment--><h2 style=\"color: rgb(255, 255, 255); font-weight: 700;\">\
            A title</h2><p style='font-style: normal; font-weight: 400'>Some <b>bold</b>\n  and \
            <em>slanted</em> text &amp; more&nbsp;of it.</p><ul><li>one</li><li><span \
            style=\"font-weight:600\">two</span><ol><li>inner</li></ol></li></ul>\
            <!--EndFragment-->\r\n</body>\r\n</html>";
        assert_eq!(
            shown(chrome),
            [
                "*A title*",
                "Some *bold* and /slanted/ text & more of it.",
                "- one",
                "- *two*",
                "1. inner"
            ]
        );
        let p = all(chrome);
        assert_eq!(
            (p[0].spans[0].style.size, p[1].spans[0].style.size),
            (32, 22)
        );
        assert_eq!(p[0].spans[0].style.color, None);
        let indent: Vec<i32> = p.iter().map(|p| p.look.indent).collect();
        assert_eq!(indent, [0, 0, STEP, STEP, 2 * STEP]);
    }

    #[test]
    fn lines_cells_and_code() {
        assert_eq!(shown("a<br>b<br/><br>c"), ["a", "b", "", "c"]);
        assert_eq!(
            shown("<table><tr><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></table>"),
            ["1\t2\t", "3\t4\t"]
        );
        // As code editors do it.
        assert_eq!(
            shown(
                "<div style=\"white-space: pre;\"><div><span>fn</span><span>  x</span></div><div>}</div></div>"
            ),
            ["fn  x", "}"]
        );
        assert_eq!(shown("<pre>a\n  b</pre>"), ["a", "  b"]);
        // Google's documents are in a <b> that isn't.
        assert_eq!(
            shown("<b style=\"font-weight:normal;\"><p>no</p></b>"),
            ["no"]
        );
    }

    #[test]
    fn odd_ones() {
        assert!(read("", &Style::default()).is_none());
        assert!(read("<img src='a>b.png'>", &Style::default()).is_none());
        assert_eq!(
            shown("<style>p{}</style><p>x &bogus; &#65;&#x1F600; <"),
            ["x &bogus; A😀"]
        );
        assert_eq!(shown("</b></li>a<b>c"), ["a*c*"]);
        assert_eq!(
            attribute("a b=c style = 'x=1; y' z", "style"),
            Some("x=1; y")
        );
        let deep = "<ul><li>".repeat(2000) + "x";
        assert_eq!(all(&deep).len(), 1);
    }

    /// Whatever is on the clipboard.
    #[test]
    fn nonsense_does_no_harm() {
        use crate::fuzz::{Rng, rounds};
        let pieces = [
            "<b>",
            "</b>",
            "<i>",
            "</i>",
            "<p>",
            "</p>",
            "<ul>",
            "<ol>",
            "<li>",
            "</ul>",
            "</li>",
            "<br>",
            "<pre>",
            "</pre>",
            "<td>",
            "</td>",
            "<h1>",
            "</h1>",
            "<div style='",
            "'>",
            ">",
            "font-weight:600;",
            "white-space:pre",
            "display:none",
            "<!--",
            "-->",
            "&",
            "&amp;",
            "&#x1F600;",
            "&#13;",
            ";",
            "word",
            " ",
            "\n",
            "\r",
            "\u{A0}",
            "<style>",
            "</style>",
            "<!--StartFragment-->",
            "<!--EndFragment-->",
            "Version:0.9",
            "<",
            "/",
            "=",
        ];
        for seed in 0..rounds(1000) {
            let mut g = Rng::new(seed);
            let s = g.text(&pieces, 40);
            for p in all(&g.damage_text(&s)).iter().chain(&all(&s)) {
                let long: usize = p.spans.iter().map(|s| s.len).sum();
                assert_eq!(long, p.text.len(), "{s}");
                assert!(!p.text.contains('\n'), "{s}");
            }
        }
    }
}
