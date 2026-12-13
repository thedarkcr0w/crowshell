//! Finding text, links and words in what a terminal shows.

use crate::vt::{PROMPT, Term};

/// A cell: line number and column.
pub type At = (usize, usize);

/// A line as it was written, however often it was wrapped: each character and its cell.
fn whole_line(t: &Term, mut n: usize) -> Vec<(char, At)> {
    while n > t.first_line() && t.soft(n - 1) {
        n -= 1;
    }
    let mut v = Vec::new();
    loop {
        v.extend(t.letters(n).into_iter().map(|(c, col)| (c, (n, col))));
        if !t.soft(n) || n + 1 >= t.end_line() {
            return v;
        }
        n += 1;
    }
}

/// More finds than anyone looks at.
const MOST: usize = 5000;

/// Where text is: the first and the last cell of each find, from the top.
pub fn all(t: &Term, what: &str, case: bool) -> Vec<(At, At)> {
    let fold = |c: char| match case {
        true => c,
        false => c.to_lowercase().next().unwrap_or(c),
    };
    let what: Vec<char> = what.chars().map(fold).collect();
    let mut found = Vec::new();
    if what.is_empty() {
        return found;
    }
    let mut n = t.first_line();
    while n < t.end_line() {
        let line = whole_line(t, n);
        let folded: Vec<char> = line.iter().map(|l| fold(l.0)).collect();
        let mut i = 0;
        while i + what.len() <= folded.len() {
            if folded[i..].starts_with(&what) {
                found.push((line[i].1, line[i + what.len() - 1].1));
                if found.len() >= MOST {
                    return found;
                }
                i += what.len();
            } else {
                i += 1;
            }
        }
        n = line.last().map_or(n, |l| l.1.0.max(n)) + 1;
    }
    found
}

/// What links begin with.
const SCHEMES: [&str; 6] = [
    "https://", "http://", "ftp://", "mailto:", "file://", "www.",
];

/// The link at a cell: its first and last cell, and where it goes.
pub fn link(t: &Term, at: At) -> Option<(At, At, String)> {
    // One the program made.
    let cell = *t.line(at.0).get(at.1)?;
    if let Some(uri) = t.link(cell.attr) {
        let line = t.line(at.0);
        let same = |c: usize| line.get(c).is_some_and(|c| c.attr.extra == cell.attr.extra);
        let (mut a, mut b) = (at.1, at.1);
        while a > 0 && same(a - 1) {
            a -= 1;
        }
        while same(b + 1) {
            b += 1;
        }
        return Some(((at.0, a), (at.0, b), uri.to_string()));
    }
    let line = whole_line(t, at.0);
    // The second half of a wide character is its first one's.
    let i = line.iter().rposition(|l| l.1 <= at)?;
    let chars: Vec<char> = line.iter().map(|l| l.0).collect();
    let (a, b) = url(&chars, i)?;
    let mut uri: String = chars[a..b].iter().collect();
    if uri.starts_with("www.") {
        uri.insert_str(0, "https://");
    }
    Some((line[a].1, line[b - 1].1, uri))
}

/// The address that character `i` is in: from where to where.
fn url(s: &[char], i: usize) -> Option<(usize, usize)> {
    let part = |c: char| {
        !c.is_whitespace() && !c.is_control() && !"\"<>`{}|\\^\u{2500}\u{2502}".contains(c)
    };
    if !part(*s.get(i)?) {
        return None;
    }
    let mut from = i;
    while from > 0 && part(s[from - 1]) {
        from -= 1;
    }
    let mut to = i + 1;
    while to < s.len() && part(s[to]) {
        to += 1;
    }
    // Where an address begins in that, the last one before the character.
    let begins = |k: usize| {
        SCHEMES.iter().any(|p| {
            p.chars()
                .enumerate()
                .all(|(j, c)| s.get(k + j).is_some_and(|x| x.eq_ignore_ascii_case(&c)))
        })
    };
    let free = |k: usize| k == 0 || !s[k - 1].is_alphanumeric();
    let start = (from..=i).rev().find(|&k| begins(k) && free(k))?;
    // What ends a sentence is not the address's, nor is a bracket that closes one before it.
    while to > start {
        let last = s[to - 1];
        let open = match last {
            ')' => '(',
            ']' => '[',
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' => {
                to -= 1;
                continue;
            }
            _ => break,
        };
        let count = |c: char| s[start..to].iter().filter(|x| **x == c).count();
        if count(last) <= count(open) {
            break;
        }
        to -= 1;
    }
    (i < to && to - start > 7).then_some((start, to))
}

/// Not a part of a word.
pub fn parts(c: char) -> bool {
    c.is_whitespace() || "\"'()[]{}<>|;,\u{2502}".contains(c)
}

/// The word at a cell.
pub fn word(t: &Term, at: At) -> Option<(At, At)> {
    let line = whole_line(t, at.0);
    let i = line.iter().rposition(|l| l.1 <= at)?;
    if parts(line[i].0) {
        return None;
    }
    let (mut a, mut b) = (i, i);
    while a > 0 && !parts(line[a - 1].0) {
        a -= 1;
    }
    while b + 1 < line.len() && !parts(line[b + 1].0) {
        b += 1;
    }
    Some((line[a].1, line[b].1))
}

/// The whole line a cell is in.
pub fn line(t: &Term, at: At) -> Option<(At, At)> {
    let line = whole_line(t, at.0);
    let last = line.iter().rposition(|l| !l.0.is_whitespace())?;
    Some((line[0].1, line[last].1))
}

/// The last command that ended and what it wrote, by the marks the shell makes where its
/// prompts begin (`profiles::with_marks`): from the prompt before the last one to the last line
/// before that which is not blank.
pub fn last_command(t: &Term) -> Option<(At, At)> {
    let prompt = |n: &usize| t.marks(*n) & PROMPT != 0;
    let mut prompts = (t.first_line()..t.end_line()).rev().filter(prompt);
    let (next, from) = (prompts.next()?, prompts.next()?);
    let blank = |n: usize| t.line(n).iter().all(|c| c.empty());
    let last = (from..next).rev().find(|n| !blank(*n))?;
    let end = t.line(last).iter().rposition(|c| !c.empty())?;
    Some(((from, 0), (last, end)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fed(cols: usize, s: &str) -> Term {
        let mut t = Term::new(cols, 6);
        t.feed(s.as_bytes());
        t
    }

    #[test]
    fn text_is_found_where_it_is() {
        let t = fed(10, "One two\r\nthe twofold");
        assert_eq!(all(&t, "TWO", false), [((0, 4), (0, 6)), ((1, 4), (1, 6))]);
        assert_eq!(all(&t, "TWO", true), []);
        assert_eq!(all(&t, "", false), []);
        // Also where it was wrapped.
        let t = fed(8, "aaaa bbbb cccc");
        assert_eq!(all(&t, "bbbb", false), [((0, 5), (1, 0))]);
    }

    #[test]
    fn links_are_found() {
        let t = fed(
            60,
            "see (https://a.b/c_(d)). And www.x.org, or mailto:me@x.y",
        );
        let l = link(&t, (0, 9)).unwrap();
        assert_eq!(l.2, "https://a.b/c_(d)");
        assert_eq!((l.0, l.1), ((0, 5), (0, 21)));
        assert_eq!(link(&t, (0, 30)).unwrap().2, "https://www.x.org");
        assert_eq!(link(&t, (0, 50)).unwrap().2, "mailto:me@x.y");
        assert_eq!(link(&t, (0, 1)), None);
        assert_eq!(link(&t, (0, 23)), None);
        // Wrapped, and the program's own.
        let t = fed(10, "http://a.b/cdefgh x");
        assert_eq!(link(&t, (1, 2)).unwrap().2, "http://a.b/cdefgh");
        let t = fed(30, "\x1b]8;;https://x.y/z\x07here\x1b]8;;\x07 not");
        let l = link(&t, (0, 2)).unwrap();
        assert_eq!((l.1, l.2.as_str()), ((0, 3), "https://x.y/z"));
        assert_eq!(link(&t, (0, 6)), None);
    }

    #[test]
    fn the_last_command_is_between_the_last_prompts() {
        let a = "\x1b]133;A\x1b\\";
        let t = Term::new(20, 8);
        assert_eq!(last_command(&t), None);
        let t = fed(20, &format!("{a}C:\\>dir\r\n a\r\n bc\r\n\r\n{a}C:\\>"));
        assert_eq!(last_command(&t), Some(((0, 0), (2, 2))));
        // One prompt only: nothing ended yet.
        let t = fed(20, &format!("{a}C:\\>dir\r\n a"));
        assert_eq!(last_command(&t), None);
        // The newest of several.
        let t = fed(20, &format!("{a}> x\r\n1\r\n{a}> y\r\n22\r\n{a}> "));
        assert_eq!(last_command(&t), Some(((2, 0), (3, 1))));
    }

    #[test]
    fn words_and_lines() {
        let t = fed(10, "run \"C:\\a b\\c\" longer-than-the-width");
        assert_eq!(word(&t, (0, 6)), Some(((0, 5), (0, 8))));
        assert_eq!(word(&t, (2, 0)), Some(((1, 5), (3, 5))));
        assert_eq!(word(&t, (0, 3)), None);
        assert_eq!(line(&t, (1, 1)), Some(((0, 0), (3, 5))));
    }
}
