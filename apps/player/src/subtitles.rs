//! Subtitles: the `.srt` and `.vtt` files beside a film, and the pane above it they are drawn
//! in (white with a dark edge, as large as the film allows).

use std::path::{Path, PathBuf};

use crow_render::{
    Align, Canvas, Color, LayeredSurface, Rect, Renderer, TextStyle, WEIGHT_SEMIBOLD,
};
use crow_theme::FONT;
use crow_ui::app::utf16;
use crow_win32::{
    Hwnd, Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, codepage,
};

/// One text, and when it is seen (seconds).
#[derive(Clone, PartialEq, Debug)]
pub struct Cue {
    pub from: f64,
    pub to: f64,
    pub text: String,
}

/// "00:01:02,500" or "01:02.500".
fn time(s: &str) -> Option<f64> {
    let mut all = 0.0;
    for part in s.trim().replace(',', ".").split(':') {
        all = all * 60.0 + part.trim().parse::<f64>().ok()?;
    }
    (all >= 0.0 && all.is_finite()).then_some(all)
}

/// Text without its marks (`<i>`, `{\an8}`, `&amp;`).
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut inside = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (inside, c) {
            (Some(end), c) if c == end => inside = None,
            (Some(_), _) => {}
            // A mark begins with a letter or a slash: "a < b" is none.
            (None, '<')
                if chars
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '/') =>
            {
                inside = Some('>');
            }
            (None, '{') if chars.peek() == Some(&'\\') => inside = Some('}'),
            (None, c) => out.push(c),
        }
    }
    for (mark, is) in [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&nbsp;", " "),
        ("&lrm;", ""),
        ("&rlm;", ""),
        ("&amp;", "&"),
    ] {
        out = out.replace(mark, is);
    }
    out.trim().to_string()
}

/// What a `.srt` or `.vtt` file says, in order.
pub fn parse(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut lines = text.lines().map(|l| l.trim_end_matches('\r')).peekable();
    while let Some(line) = lines.next() {
        let Some((from, to)) = line.split_once("-->") else {
            continue;
        };
        // After the second time there may be where it belongs (WebVTT).
        let to = to.split_whitespace().next().unwrap_or_default();
        let mut words = Vec::new();
        while let Some(l) = lines.peek() {
            if l.trim().is_empty() || l.contains("-->") {
                break;
            }
            words.push(plain(l));
            lines.next();
        }
        // The number of the next one, when there is no empty line between them.
        let next = lines.peek().is_some_and(|l| l.contains("-->"));
        let number = |w: &String| w.bytes().all(|b| b.is_ascii_digit());
        if next && words.last().is_some_and(number) {
            words.pop();
        }
        words.retain(|w| !w.is_empty());
        if let (Some(from), Some(to)) = (time(from), time(to))
            && to > from
            && !words.is_empty()
        {
            cues.push(Cue {
                from,
                to,
                text: words.join("\n"),
            });
        }
    }
    cues.sort_by(|a, b| a.from.total_cmp(&b.from));
    cues
}

/// Reads a file, in whatever way its text is written.
pub fn read(path: &Path) -> std::io::Result<Vec<Cue>> {
    Ok(parse(&text_of(&std::fs::read(path)?)))
}

/// What a text file says.
pub fn text_of(b: &[u8]) -> String {
    let wide = |b: &[u8], big: bool| {
        let units: Vec<u16> = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| match big {
                true => u16::from_be_bytes(*c),
                false => u16::from_le_bytes(*c),
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match b {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => wide(rest, false),
        [0xFE, 0xFF, rest @ ..] => wide(rest, true),
        b => match std::str::from_utf8(b) {
            Ok(s) => s.to_string(),
            Err(_) => codepage::decode(codepage::ansi(), b),
        },
    }
}

/// Whether a file's name says it is subtitles.
pub fn is(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("srt") || e.eq_ignore_ascii_case("vtt"))
}

/// The files beside a film, and what to call them: "film.srt", "film.de.srt".
pub fn beside(film: &Path) -> Vec<(String, PathBuf)> {
    let Some(stem) = film.file_stem().map(|s| s.to_string_lossy().to_lowercase()) else {
        return Vec::new();
    };
    let mut v: Vec<(String, PathBuf)> = film
        .parent()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is(p))
        .filter_map(|p| {
            let name = p.file_name()?.to_string_lossy().into_owned();
            let rest = name.to_lowercase().strip_prefix(&stem)?.to_string();
            // Of this film, not of one whose name only begins so ("film 2.srt").
            if !rest.starts_with('.') {
                return None;
            }
            let label = rest.trim_start_matches('.');
            let label = label.rsplit_once('.').map_or(label, |(l, _)| l);
            Some((label.to_string(), p))
        })
        .collect();
    v.sort();
    v
}

/// What is seen at a time, and how long until something else is.
pub fn at(cues: &[Cue], t: f64) -> (String, Option<f64>) {
    let mut text: Vec<&str> = Vec::new();
    let mut next = f64::MAX;
    for c in cues {
        if c.from > t {
            next = next.min(c.from);
            break;
        }
        if c.to > t {
            text.push(&c.text);
            next = next.min(c.to);
        }
    }
    (text.join("\n"), (next < f64::MAX).then_some(next - t))
}

struct Nothing;

impl WindowHandler for Nothing {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        (m.id == crow_win32::msg::WM_PAINT).then(|| {
            win.paint(|| ());
            0
        })
    }
}

/// The pane the subtitles are drawn in.
pub struct Pane {
    surface: LayeredSurface,
    window: Window,
    _class: WindowClass,
    style: Option<(f32, TextStyle)>,
    /// What it shows, and over which part of the screen.
    shown: Option<(String, PxRect)>,
}

impl Pane {
    pub fn new(owner: Hwnd) -> crow_win32::Result<Self> {
        let class = WindowClass::register("CrowShell.Player.Subtitles")?;
        let opts = WindowOptions {
            title: String::new(),
            kind: WindowKind::Above { owner },
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &opts, Box::new(Nothing))?;
        Ok(Self {
            surface: LayeredSurface::new(window.win()),
            window,
            _class: class,
            style: None,
            shown: None,
        })
    }

    /// Shows a text over the film, which is at `film` (pixels of the screen).
    pub fn show(&mut self, r: &Renderer, text: &str, film: PxRect) {
        if text.is_empty() || film.width() < 40 || film.height() < 40 {
            return self.hide();
        }
        let now = (text.to_string(), film);
        if self.shown.as_ref() == Some(&now) {
            return;
        }
        let win = self.window.win();
        let dpi = win.dpi();
        let scale = dpi as f32 / 96.0;
        let (w, h) = (film.width() as f32 / scale, film.height() as f32 / scale);
        let size = size(h);
        if self.style.as_ref().is_none_or(|s| s.0 != size) {
            self.style = style(r, size).ok().map(|s| (size, s));
        }
        let Some((_, style)) = &self.style else {
            return;
        };
        let wide = w * 0.86;
        let high = r.measure_height(&utf16(text), style, wide).min(h * 0.6);
        // From the bottom of the film up, with a little room around the letters.
        let top = film.bottom - ((high + h * 0.06 + 8.0) * scale) as i32;
        let at = PxRect {
            left: film.left + ((w - wide) / 2.0 * scale) as i32,
            top: top.max(film.top),
            right: film.left + ((w + wide) / 2.0 * scale) as i32,
            bottom: film.bottom - (h * 0.06 * scale) as i32,
        };
        let drawn = self.surface.draw(r, at, dpi, |c| {
            paint(c, text, style, Rect::new(0.0, 4.0, wide, high + 2.0), size)
        });
        match drawn {
            Ok(_) => {
                win.set_visible(true);
                self.shown = Some(now);
            }
            Err(e) => eprintln!("subtitles: {e}"),
        }
    }

    pub fn hide(&mut self) {
        if self.shown.take().is_some() {
            self.window.win().hide();
        }
    }
}

/// How large letters are on a film of that height.
fn size(h: f32) -> f32 {
    (h * 0.052).round().clamp(15.0, 64.0)
}

fn style(r: &Renderer, size: f32) -> crow_render::Result<TextStyle> {
    r.text_style(FONT, size, WEIGHT_SEMIBOLD, Align::Center)?
        .untrimmed()?
        .wrapped()
}

fn paint(c: &mut Canvas<'_>, text: &str, style: &TextStyle, r: Rect, size: f32) {
    let t = utf16(text);
    let k = (size / 18.0).max(1.0);
    // Its dark edge, and a shadow below.
    for (x, y) in [
        (-1.0, 0.0),
        (1.0, 0.0),
        (0.0, -1.0),
        (0.0, 1.0),
        (-0.7, -0.7),
        (0.7, -0.7),
        (-0.7, 0.7),
        (0.7, 0.7),
        (0.0, 2.0),
    ] {
        let at = r.offset(x * k, y * k);
        c.text(&t, style, at, Color::rgba(0, 0, 0, 0.75));
    }
    c.text(&t, style, r, Color::rgba(255, 255, 255, 1.0));
}

/// For snapshots: subtitles over a picture.
pub fn picture(c: &mut Canvas<'_>, r: &Renderer, text: &str, film: Rect) {
    let size = size(film.h);
    let Ok(style) = style(r, size) else { return };
    let wide = film.w * 0.86;
    let high = r.measure_height(&utf16(text), &style, wide);
    let at = Rect::new(
        film.x + (film.w - wide) / 2.0,
        film.bottom() - film.h * 0.06 - high,
        wide,
        high + 2.0,
    );
    paint(c, text, &style, at, size);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_srt_and_vtt() {
        let srt = "1\r\n00:00:01,500 --> 00:00:03,000\r\n<i>Who's there?</i>\r\n{\\an8}Nobody.\r\n\r\n\
                   2\r\n00:01:00,000 --> 00:01:02,000\r\n2 < 3 &amp; 4\r\n\r\n3\r\nbad --> time\r\nx\r\n";
        let v = parse(srt);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].text, "Who's there?\nNobody.");
        assert_eq!((v[0].from, v[0].to), (1.5, 3.0));
        assert_eq!(v[1].text, "2 < 3 & 4");
        let vtt = "WEBVTT\n\nNOTE hello\n\nintro\n00:02.000 --> 00:04.500 line:0 align:start\n\
                   <v Ann>Hi <c.loud>you</c>\n\n01:00:00.000 --> 01:00:01.000\nLate\n";
        let v = parse(vtt);
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].from, v[0].to), (2.0, 4.5));
        assert_eq!(v[0].text, "Hi you");
        assert_eq!(v[1].from, 3600.0);
    }

    #[test]
    fn files_of_all_kinds() {
        // Nothing between them; the number of a cue is no text of the one before.
        let v = parse("1\n0:01 --> 0:02\nOne\n2\n0:03 --> 0:04\n1984\n3\n0:05 --> inf\nx\n");
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].text.as_str(), v[1].text.as_str()), ("One", "1984"));
        assert!(parse("nan --> 5\nx\n\n1 --> infinity\nx\n\n5 --> 1\nx\n").is_empty());
        let mut x = 0x2545_F491u32;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as usize % n
        };
        let parts = [
            "WEBVTT", "\n", "\r\n", "\n\n", " --> ", "-->", "00:01", ":", ",", ".", "-1", "1e9",
            "<i>", "</", "<", ">", "{\\an8}", "{", "}", "&amp;", "&", "é", "😀", "\u{FEFF}",
            "NOTE", "1:2:3:4", "12", "text", "\0", "\t",
        ];
        for _ in 0..5000 {
            let t: String = (0..next(40)).map(|_| parts[next(parts.len())]).collect();
            let v = parse(&t);
            for c in &v {
                assert!(c.to > c.from && !c.text.is_empty(), "{t:?}");
            }
            for s in [0.0, 1.0, 59.5, 1e9] {
                let (_, until) = at(&v, s);
                assert!(until.is_none_or(|u| u > 0.0 && u.is_finite()));
            }
        }
        let p = std::env::temp_dir().join(format!("crow-subs-odd-{}.srt", std::process::id()));
        for _ in 0..200 {
            let mut b: Vec<u8> = (0..next(90)).map(|_| next(256) as u8).collect();
            b.splice(
                0..0,
                [&b""[..], b"\xFF\xFE", b"\xFE\xFF", b"\xEF\xBB\xBF"][next(4)]
                    .iter()
                    .copied(),
            );
            std::fs::write(&p, b).unwrap();
            let _ = read(&p).unwrap();
        }
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn says_what_is_seen_and_for_how_long() {
        let c = |from, to, text: &str| Cue {
            from,
            to,
            text: text.into(),
        };
        let v = [c(1.0, 3.0, "a"), c(2.0, 4.0, "b"), c(9.0, 10.0, "c")];
        assert_eq!(at(&v, 0.0), (String::new(), Some(1.0)));
        assert_eq!(at(&v, 2.5), ("a\nb".into(), Some(0.5)));
        assert_eq!(at(&v, 5.0), (String::new(), Some(4.0)));
        assert_eq!(at(&v, 11.0), (String::new(), None));
    }

    #[test]
    fn finds_the_files_beside_a_film() {
        let dir = std::env::temp_dir().join(format!("crow-subs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["Film.srt", "film.de.vtt", "Film 2.srt", "Film.txt"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let v = beside(&dir.join("Film.mp4"));
        let names: Vec<&str> = v.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["de", "srt"]);
        // In Windows' old way of writing, and in UTF-16.
        let p = dir.join("a.srt");
        std::fs::write(&p, b"0:01 --> 0:02\nGr\xFC\xDFe\n").unwrap();
        assert!(read(&p).unwrap()[0].text.starts_with("Gr"));
        let mut b = vec![0xFF, 0xFE];
        b.extend(
            "0:01 --> 0:02\nGrüße\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        std::fs::write(&p, b).unwrap();
        assert_eq!(read(&p).unwrap()[0].text, "Grüße");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
