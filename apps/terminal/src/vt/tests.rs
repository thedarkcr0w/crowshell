use super::*;

fn row(t: &Term, r: usize) -> String {
    let s: String = t.view_line(r, 0).iter().map(|c| c.ch).collect();
    s.trim_end().to_string()
}

/// The screen, its lines with "|" between them.
fn screen(t: &Term) -> String {
    let rows: Vec<String> = (0..t.rows).map(|r| row(t, r)).collect();
    rows.join("|")
}

/// A terminal that was fed `s`.
fn fed(cols: usize, rows: usize, s: &str) -> Term {
    let mut t = Term::new(cols, rows);
    t.feed(s.as_bytes());
    t
}

fn asked(t: &mut Term, s: &str) -> String {
    t.feed(s.as_bytes());
    String::from_utf8(t.take_responses()).unwrap()
}

#[test]
fn prints_wraps_and_scrolls() {
    let mut t = fed(5, 2, "hello world");
    assert_eq!(screen(&t), " worl|d");
    assert_eq!(t.back(), 1);
    assert_eq!(t.cursor, (1, 1));
    t.feed(b"\r\nok");
    assert_eq!(row(&t, 1), "ok");
    assert_eq!(t.back(), 2);
}

#[test]
fn cursor_moves_and_erases() {
    let mut t = fed(10, 3, "abcdefghij\x1b[2;3Hxy\x1b[1;5H\x1b[K");
    assert_eq!(row(&t, 0), "abcd");
    assert_eq!(row(&t, 1), "  xy");
    t.feed(b"\x1b[2J");
    assert_eq!(row(&t, 1), "");
    t.feed(b"\x1b[3;1Habc\x1b[2D\x1b[P");
    assert_eq!(row(&t, 2), "ac");
    let t = fed(4, 3, "aaaabbbbcccc\x1b[2;2H\x1b[1J");
    assert_eq!(screen(&t), "|  bb|cccc");
    let t = fed(4, 3, "aaaabbbbcccc\x1b[2;2H\x1b[J");
    assert_eq!(screen(&t), "aaaa|b|");
    let t = fed(4, 2, "aaaabbbb\x1b[1;2H\x1b[1K\x1b[2;2H\x1b[X");
    assert_eq!(screen(&t), "  aa|b bb");
}

#[test]
fn colors_and_reports() {
    let mut t = fed(10, 2, "\x1b[1;31mR\x1b[38;2;1;2;3mG\x1b[48;5;200mB\x1b[0mn");
    let l = t.view_line(0, 0).into_owned();
    assert_eq!(l[0].attr.fg, Color::Indexed(1));
    assert!(l[0].attr.flags & BOLD != 0);
    assert_eq!(l[1].attr.fg, Color::Rgb(1, 2, 3));
    assert_eq!(l[2].attr.bg, Color::Indexed(200));
    assert_eq!(l[3].attr, Attr::default());
    assert_eq!(asked(&mut t, "\x1b[6n"), "\x1b[1;5R");
    // With colons, with and without a color space, and what comes after them still counts.
    let t = fed(
        10,
        1,
        "\x1b[38:2::9:8:7;1ma\x1b[38:2:1:2:3mb\x1b[48:5:7;3mc\x1b[4:3md\x1b[4:0me\x1b[1;me",
    );
    let l = t.view_line(0, 0).into_owned();
    assert_eq!(l[0].attr.fg, Color::Rgb(9, 8, 7));
    assert!(l[0].attr.flags & BOLD != 0);
    assert_eq!(l[1].attr.fg, Color::Rgb(1, 2, 3));
    assert_eq!(l[2].attr.bg, Color::Indexed(7));
    assert!(l[2].attr.flags & ITALIC != 0);
    assert!(l[3].attr.flags & UNDER_CURLY != 0);
    assert!(l[4].attr.flags & UNDERLINE == 0);
    // An empty number is a 0.
    assert_eq!(l[5].attr, Attr::default());
}

#[test]
fn alt_screen_title_and_utf8() {
    let mut t = fed(6, 2, "main\x1b]0;My title\x07");
    assert_eq!(t.title.as_deref(), Some("My title"));
    t.feed(b"\x1b[?1049h\x1b[Halt");
    assert_eq!(row(&t, 0), "alt");
    t.feed(b"\x1b[?1049l");
    assert_eq!(row(&t, 0), "main");
    assert_eq!(t.cursor, (0, 4));
    t.feed("\r\n█界".as_bytes());
    let l = t.view_line(1, 0);
    assert_eq!(l[0].ch, '█');
    assert_eq!((l[1].ch, l[1].wide, l[2].wide), ('界', 1, 2));
    // Broken UTF-8 eats nothing that comes after it.
    let mut t = Term::new(9, 1);
    t.feed(b"a\xE2\x82b\xFFc\xC3");
    t.feed(b"\xA9d");
    assert_eq!(row(&t, 0), "a\u{FFFD}b\u{FFFD}céd");
    // Titles are put aside and back.
    let t = fed(9, 1, "\x1b]2;a\x1b\\\x1b[22;0t\x1b]2;b\x1b\\\x1b[23;0t");
    assert_eq!(t.title.as_deref(), Some("a"));
}

#[test]
fn alt_screen_is_its_own() {
    let mut t = fed(6, 3, "one\r\ntwo\x1b7\x1b[?1049h");
    assert!(t.alt_screen());
    // What scrolls off it is gone, and its saved cursor is not the main screen's.
    t.feed(b"\x1b[3;1H\x1b7a\r\nb\r\nc\r\nd");
    assert_eq!(t.back(), 0);
    t.feed(b"\x1b[?1049l");
    assert_eq!(screen(&t), "one|two|");
    assert_eq!(t.cursor, (1, 3));
    t.feed(b"\x1b8!");
    assert_eq!(row(&t, 1), "two!");
    // Only the size of the screen it comes back to counts.
    t.feed(b"\x1b[?1049h\x1b[?1049h");
    t.resize(4, 2);
    t.feed(b"\x1b[?1049l");
    assert_eq!(screen(&t), "one|two!");
}

#[test]
fn scroll_regions() {
    let mut t = fed(4, 4, "1\r\n2\r\n3\r\n4\x1b[2;3r\x1b[3;1H\n");
    assert_eq!(screen(&t), "1|3||4");
    assert_eq!(t.back(), 0);
    t.feed(b"\x1b[2;1H\x1bM");
    assert_eq!(screen(&t), "1||3|4");
    // Below the region nothing scrolls.
    t.feed(b"\x1b[4;1H\n\nx");
    assert_eq!(screen(&t), "1||3|x");
    // Origin mode counts from the region's top, and stays in it.
    t.feed(b"\x1b[?6h\x1b[1;2Ha\x1b[9;1Hb");
    assert_eq!(screen(&t), "1| a|b|x");
    assert_eq!(asked(&mut t, "\x1b[6n"), "\x1b[2;2R");
    t.feed(b"\x1b[?6l\x1b[r");
    // Lines put in and taken out.
    let t = fed(
        4,
        4,
        "1\r\n2\r\n3\r\n4\x1b[2;1H\x1b[Lnew\x1b[1;3r\x1b[1;1H\x1b[M",
    );
    assert_eq!(screen(&t), "new|2||3");
    let t = fed(4, 4, "1\r\n2\r\n3\r\n4\x1b[S\x1b[2T");
    assert_eq!(screen(&t), "||2|3");
    assert_eq!(t.back(), 1);
}

#[test]
fn lines_are_put_together_when_copied() {
    let t = fed(6, 2, "ab  \r\ncd");
    assert_eq!(t.text((0, 0), (1, 5)), "ab\r\ncd");
    let t = fed(6, 3, "https://a.b/c\r\nend");
    assert_eq!(t.text((0, 0), (9, 9)), "https://a.b/c\r\nend");
    assert_eq!(t.block((0, 1), (1, 2)), "tt\r\n/a");
    assert_eq!(t.everything(), "https://a.b/c\r\nend");
    // Not any more when its end was written anew.
    let t = fed(4, 2, "abcdef\x1b[1;4H\x1b[K");
    assert_eq!(t.text((0, 0), (1, 3)), "abc\r\nef");
}

#[test]
fn the_scrollback_keeps_lines_as_they_were() {
    let mut t = fed(12, 2, "\x1b[31mred\x1b[0m 界x\x1b[44m  \x1b[0m\r\n");
    t.feed(b"long line that wraps\r\n\r\n");
    let l = t.line(0).into_owned();
    let s: String = l.iter().map(|c| c.ch).collect();
    assert_eq!(s, "red 界 x  "); // the blue blanks stay, the plain ones do not
    assert_eq!(l[1].attr.fg, Color::Indexed(1));
    assert_eq!((l[4].wide, l[5].wide), (1, 2));
    assert_eq!(l[8].attr.bg, Color::Indexed(4));
    assert!(t.soft(1));
    // Wrapped lines of the scrollback are put together again when there is room.
    t.resize(30, 2);
    let l: String = t.line(1).iter().map(|c| c.ch).collect();
    assert_eq!(l.trim_end(), "long line that wraps");
}

#[test]
fn lines_keep_their_numbers() {
    let mut t = Term::new(10, 2);
    t.set_limit(3);
    for i in 0..10 {
        t.feed(format!("line {i}\r\n").as_bytes());
    }
    assert_eq!((t.back(), t.first_line(), t.screen_line()), (3, 6, 9));
    let text = |t: &Term, n| t.text((n, 0), (n, 9));
    assert_eq!(text(&t, 7), "line 7");
    t.feed(b"\r\n");
    assert_eq!(text(&t, 7), "line 7");
    assert_eq!(text(&t, 2), "");
    t.feed(b"\x1b[3J");
    assert_eq!(t.back(), 0);
    assert_eq!(text(&t, t.screen_line()), "");
}

#[test]
fn says_which_lines_changed() {
    let mut t = Term::new(10, 6);
    assert_eq!(t.take_changed(), Some((0, 5)));
    assert_eq!(t.take_changed(), None);
    t.feed(b"\x1b[3;2Hab");
    assert_eq!(t.take_changed(), Some((2, 2)));
    t.feed(b"\x1b[2;1H\x1b[K\x1b[5;1Hx");
    assert_eq!(t.take_changed(), Some((1, 4)));
    t.feed(b"\x1b[6;1H\n");
    assert_eq!(t.take_changed(), Some((0, 5)));
}

#[test]
fn plain_text_prints_like_single_characters() {
    let text = b"abc\x1b[31mdefghijklmnop\x1b[2;2Hxy qrstuvwxyz0123456789 and more text";
    let (mut a, mut b) = (Term::new(7, 4), Term::new(7, 4));
    a.feed(text);
    for &c in text {
        b.byte(c);
    }
    assert_eq!((&a.screen, a.cursor), (&b.screen, b.cursor));
    assert_eq!(a.back(), b.back());
    for i in 0..a.back() {
        assert_eq!(a.line(i), b.line(i));
    }
    assert_eq!(a.wrap_pending, b.wrap_pending);
}

#[test]
fn the_last_column_waits() {
    // A character in the last column leaves the cursor there until the next one.
    let mut t = fed(4, 3, "abcd");
    assert_eq!(t.cursor, (0, 3));
    assert_eq!(asked(&mut t, "\x1b[6n"), "\x1b[1;4R");
    t.feed(b"\r\nx");
    assert_eq!(screen(&t), "abcd|x|");
    // Colors and modes don't matter; moving does.
    let t = fed(4, 3, "abcd\x1b[31m\x1b[?25le");
    assert_eq!(screen(&t), "abcd|e|");
    let t = fed(4, 3, "abcd\x1b[De");
    assert_eq!(screen(&t), "abed||");
    let t = fed(4, 3, "abcd\x08e");
    assert_eq!(screen(&t), "abed||");
    let t = fed(4, 3, "abcd\x1b[Ke");
    assert_eq!(screen(&t), "abce||");
    // Without wrapping the last one is written over.
    let t = fed(4, 3, "\x1b[?7labcdef");
    assert_eq!(screen(&t), "abcf||");
    let t = fed(4, 3, "\x1b[?7labcd\x1b[?7hef");
    assert_eq!(screen(&t), "abcd|ef|");
    // Saved and back.
    let t = fed(4, 3, "abcd\x1b7\x1b[3;1H\x1b8e");
    assert_eq!(screen(&t), "abcd|e|");
}

#[test]
fn wide_characters_at_the_margin() {
    let t = fed(5, 2, "abcd界x");
    assert_eq!(screen(&t), "abcd|界 x");
    assert!(t.soft(0));
    assert_eq!(
        t.text((0, 0), (1, 4)).split_whitespace().next(),
        Some("abcd")
    );
    let t = fed(4, 2, "ab界x");
    assert_eq!(screen(&t), "ab界|x");
    // Half of one that is written over goes, and so does half of one that is cut.
    assert_eq!(row(&fed(6, 1, "a界b\x1b[3Gx"), 0), "a xb");
    assert_eq!(row(&fed(6, 1, "a界b\x1b[2Gx"), 0), "ax b");
    assert_eq!(row(&fed(6, 1, "a界b\x1b[3G\x1b[K"), 0), "a");
    assert_eq!(row(&fed(6, 1, "a界b\x1b[2G\x1b[P"), 0), "a b");
    assert_eq!(row(&fed(4, 1, "ab界\x1b[1G\x1b[@"), 0), " ab");
    // Wrapped to another width and back.
    let mut t = fed(5, 3, "abcd界x\r\n");
    t.resize(10, 3);
    assert_eq!(row(&t, 0), "abcd界 x");
    t.resize(5, 3);
    assert_eq!(screen(&t), "abcd|界 x|");
}

#[test]
fn marks_join_in_the_newer_hosts() {
    // ConPTY gives them cells of their own.
    let t = fed(8, 1, "e\u{301}x");
    assert_eq!(t.cursor, (0, 3));
    let mut t = Term::new(8, 1);
    t.joining = true;
    t.feed("e\u{301}x❤\u{FE0F}y".as_bytes());
    assert_eq!(t.cursor, (0, 5));
    assert_eq!(t.text((0, 0), (0, 7)), "e\u{301}x❤\u{FE0F}y");
    assert_eq!(t.line(0)[2].wide, 1);
    let mut t = Term::new(8, 1);
    t.joining = true;
    t.feed("👨\u{200D}👩x".as_bytes());
    assert_eq!(t.cursor, (0, 3));
    assert_eq!(t.text((0, 0), (0, 7)), "👨\u{200D}👩x");
}

#[test]
fn inserting_and_tabs() {
    assert_eq!(row(&fed(6, 1, "abcdef\x1b[2G\x1b[2@"), 0), "a  bcd");
    assert_eq!(row(&fed(6, 1, "abcdef\x1b[2G\x1b[99@"), 0), "a");
    assert_eq!(row(&fed(6, 1, "abc\x1b[4h\x1b[2GXY\x1b[4l"), 0), "aXYbc");
    assert_eq!(row(&fed(20, 1, "a\tb\tc"), 0), "a       b       c");
    assert_eq!(
        row(&fed(20, 1, "\x1b[3g\x1b[5G\x1bH\x1b[Ga\tb"), 0),
        "a   b"
    );
    let t = fed(30, 1, "\x1b[2I\x1b[Z");
    assert_eq!(t.cursor, (0, 8));
    assert_eq!(row(&fed(10, 1, "ab\x1b[3bc"), 0), "abbbbc");
    assert_eq!(row(&fed(5, 1, "\x1b(0lqk\x1b(Bq"), 0), "┌─┐q");
    assert_eq!(screen(&fed(2, 2, "\x1b#8")), "EE|EE");
}

#[test]
fn sequences_that_are_cut_or_wrong() {
    // Control characters in a sequence are done, and the sequence goes on.
    assert_eq!(screen(&fed(6, 2, "a\x1b[3\nCb")), "a|    b");
    // Cancelled, and begun anew.
    assert_eq!(row(&fed(9, 1, "\x1b[31\x18mx"), 0), "mx");
    let t = fed(9, 1, "\x1b[3\x1b[1mx");
    assert_eq!(row(&t, 0), "x");
    // Unknown ones leave nothing behind.
    for s in [
        "\x1b[?u",
        "\x1b[>1u",
        "\x1b[<u",
        "\x1b[>4;2m",
        "\x1b[1;2;3;4z",
        "\x1b[1<2m",
        "\x1b[12 1x",
        "\x1b_Gq=2\x1b\\",
        "\x1bPsixel\x1b\\",
        "\x1b^x\x1b\\",
        "\x1b]1337;x\x07",
        "\x1b]\x07",
        "\x1b%G",
        "\x1b F",
        "\u{85}",
    ] {
        let mut t = fed(30, 1, &format!("a{s}b"));
        assert_eq!(row(&t, 0), "ab", "{s:?}");
        assert_eq!(t.attr, Attr::default(), "{s:?}");
        // One byte at a time, too.
        t = Term::new(30, 1);
        for b in format!("a{s}b").bytes() {
            t.feed(&[b]);
        }
        assert_eq!(row(&t, 0), "ab", "{s:?}");
    }
    // Any bytes at all.
    let mut x = 12345u32;
    let mut t = Term::new(9, 4);
    for i in 0..60_000 {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let b = (x >> 16) as u8;
        // More of what sequences are made of.
        let b = match b % 5 {
            0 => b"\x1b[;:?0123456789hlmHJKLMPSTXrt@"[b as usize / 5 % 30],
            _ => b,
        };
        t.feed(&[b]);
        if i % 500 == 0 {
            t.follow_size = i % 1000 == 0;
            t.resize(2 + (x as usize >> 8) % 30, 1 + (x as usize >> 4) % 9);
        }
        t.take_responses();
    }
    assert!(t.cursor.0 < t.rows && t.cursor.1 < t.cols);
    assert!(t.screen.iter().all(|l| l.len() == t.cols));
}

#[test]
fn modes_are_set_and_told() {
    let mut t = Term::new(9, 4);
    t.feed(b"\x1b[?1;1002;1006;1004;2004;2026h\x1b=");
    assert!(t.modes.app_cursor && t.modes.sgr_mouse && t.modes.focus);
    assert!(t.modes.bracketed_paste && t.modes.sync && t.modes.app_keypad);
    assert_eq!(t.modes.mouse, Mouse::Drags);
    assert_eq!(asked(&mut t, "\x1b[?2026$p"), "\x1b[?2026;1$y");
    assert_eq!(
        asked(&mut t, "\x1b[?25$p\x1b[4$p"),
        "\x1b[?25;1$y\x1b[4;2$y"
    );
    assert_eq!(asked(&mut t, "\x1b[?4711$p"), "\x1b[?4711;0$y");
    t.feed(b"\x1b[?1002;2026l\x1b[5 q");
    assert_eq!((t.modes.mouse, t.modes.sync), (Mouse::Off, false));
    assert_eq!((t.modes.shape, t.modes.blink), (Shape::Bar, Some(true)));
    assert_eq!(asked(&mut t, "\x1bP$q q\x1b\\"), "\x1bP1$r5 q\x1b\\");
    t.feed(b"\x1b[0 q");
    assert_eq!((t.modes.shape, t.modes.blink), (Shape::Own, None));
    // A soft reset, and a hard one; what ConPTY asked for stays.
    t.feed(b"\x1b[?9001h\x1b[?25l\x1b[2;3r\x1b[!p");
    assert!(t.modes.win32_input && t.modes.cursor_visible && !t.modes.app_cursor);
    t.feed(b"x\r\n\x1bc");
    assert_eq!((screen(&t), t.cursor), ("|||".into(), (0, 0)));
    assert!(t.modes.win32_input);
}

#[test]
fn questions_are_answered() {
    let mut t = Term::new(80, 24);
    assert!(asked(&mut t, "\x1b[c").starts_with("\x1b[?6"));
    assert!(asked(&mut t, "\x1b[0c").starts_with("\x1b[?6"));
    assert_eq!(asked(&mut t, "\x1b[>c"), "\x1b[>0;10;1c");
    assert!(asked(&mut t, "\x1b[>q").starts_with("\x1bP>|CrowShell"));
    assert_eq!(asked(&mut t, "\x1b[5n\x1b[?6n"), "\x1b[0n\x1b[?1;1R");
    assert_eq!(asked(&mut t, "\x1b[18t"), "\x1b[8;24;80t");
    assert_eq!(
        asked(&mut t, "\x1b]11;?\x07"),
        "\x1b]11;rgb:1414/1414/1818\x07"
    );
    assert_eq!(
        asked(&mut t, "\x1b]10;?;?\x1b\\"),
        "\x1b]10;rgb:ecec/ecec/f2f2\x1b\\\x1b]11;rgb:1414/1414/1818\x1b\\"
    );
    assert_eq!(
        asked(&mut t, "\x1b]4;1;?;15;?\x07"),
        "\x1b]4;1;rgb:ffff/5f5f/5757\x07\x1b]4;15;rgb:fafa/fafa/fcfc\x07"
    );
    assert_eq!(asked(&mut t, "\x1bP+q544e\x1b\\"), "\x1bP0+r\x1b\\");
}

#[test]
fn programs_change_colors() {
    let mut t = fed(9, 1, "\x1b]4;1;#102030\x07\x1b]11;rgb:ff/00/80\x1b\\");
    assert_eq!(t.rgb(Color::Indexed(1)), Some((16, 32, 48)));
    assert_eq!(t.own_background(), Some((255, 0, 128)));
    t.feed(b"\x1b]104;1\x07\x1b]111\x07");
    assert_eq!(t.rgb(Color::Indexed(1)), Some((255, 95, 87)));
    assert_eq!(t.own_background(), None);
    assert_eq!(parse::color_of("#fff"), Some((255, 255, 255)));
    assert_eq!(parse::color_of("rgb:1/2/3"), Some((17, 34, 51)));
    assert_eq!(parse::color_of("rgb:1/2"), None);
    assert_eq!(parse::color_of("#é12345"), None);
}

#[test]
fn links_folders_and_marks() {
    let t = fed(
        20,
        2,
        "\x1b]8;id=1;https://a.b\x1b\\link\x1b[0m!\x1b]8;;\x07 not",
    );
    let l = t.line(0).into_owned();
    assert_eq!(t.link(l[0].attr), Some("https://a.b"));
    assert_eq!(t.link(l[4].attr), Some("https://a.b"));
    assert_eq!(t.link(l[6].attr), None);
    for (s, folder) in [
        ("7;file://PC/C:/Users/A%20B", "C:\\Users\\A B"),
        ("7;file:///d/x", "D:\\x"),
        ("9;9;\"C:\\x y\"", "C:\\x y"),
    ] {
        let t = fed(9, 1, &format!("\x1b]{s}\x07"));
        assert_eq!(t.folder.as_deref(), Some(folder));
    }
    let mut t = fed(9, 3, "\x1b]133;A\x07$ dir\r\n\x1b]133;C\x07out\r\n");
    assert_eq!((t.marks(0), t.marks(1), t.marks(2)), (PROMPT, OUTPUT, 0));
    // They stay where they are in the scrollback, and when the width changes.
    t.feed(b"\r\n\r\n");
    t.resize(4, 3);
    assert_eq!(t.marks(t.first_line()), PROMPT);
    let t = fed(9, 1, "\x1b]9;4;1;40\x07");
    assert_eq!(t.progress, Progress::Done(40));
    let t = fed(9, 1, "\x1b]52;c;aGVsbG8=\x07");
    assert_eq!(t.clipboard.as_deref(), Some("hello"));
    let t = fed(9, 1, "\x1b]52;c;?\x07");
    assert_eq!(t.clipboard, None);
    assert_eq!(parse::windows_path("/c/a/b").as_deref(), Some("C:\\a\\b"));
    assert_eq!(parse::windows_path("/home/me"), None);
}

#[test]
fn resize_keeps_the_cursor_line() {
    let mut t = fed(4, 4, "a\r\nb\r\nc\r\nd");
    t.resize(6, 2);
    assert_eq!(screen(&t), "c|d");
    assert_eq!(t.cursor, (1, 1));
    assert_eq!(t.back(), 2);
}

/// All that was written, without the widths it was wrapped to.
fn all(t: &Term) -> String {
    t.everything().replace("\r\n", "\n")
}

#[test]
fn nothing_is_lost_or_doubled_by_resizing() {
    let mut want = String::new();
    let mut t = Term::new(40, 8);
    for i in 0..30 {
        let line = format!("line-{i}-{}", "x".repeat(i * 3 % 70));
        want.push_str(&line);
        want.push('\n');
        t.feed(line.as_bytes());
        t.feed(b"\r\n");
    }
    for (c, r) in [
        (30, 8),
        (30, 5),
        (80, 12),
        (20, 3),
        (21, 30),
        (100, 8),
        (40, 8),
    ] {
        t.resize(c, r);
        // A line half in the scrollback may be cut there, never more.
        let got = all(&t).replace('\n', "");
        assert_eq!(got, want.trim_end().replace('\n', ""), "{c}x{r}");
    }
}

#[test]
fn the_size_in_the_output_counts() {
    let mut t = Term::new(10, 4);
    t.follow_size = true;
    t.feed(b"abcdefghij\x1b[8;3;5tx");
    assert!(std::mem::take(&mut t.resized));
    assert_eq!(t.size(), (5, 3));
    assert_eq!(row(&t, 0), "abcde");
    t.feed(b"\x1b[8;0;0t\x1b[8;9999;5t");
    assert_eq!(t.size(), (5, 3));
    t.follow_size = false;
    t.feed(b"\x1b[8;9;9t");
    assert_eq!(t.size(), (5, 3));
}

#[test]
fn what_was_painted_for_another_size_is_no_news() {
    let paint = |rows: &[&str]| {
        let rows = rows.join("\x1b[K\r\n");
        format!("\x1b[?25l\x1b[H{rows}\x1b[K\x1b[1;2H\x1b[?25h")
    };
    let mut t = fed(9, 4, "a\r\nb\r\nc\r\nd\x1b[4;2H");
    t.resize(9, 2);
    t.settling = true;
    t.feed(paint(&["a", "b", "c", "d"]).as_bytes());
    t.feed(paint(&["c", "d"]).as_bytes());
    assert_eq!((screen(&t), t.back()), ("c|d".into(), 2));
    // What a program writes is.
    t.feed(b"\x1b[2;1H1\r\n2\r\n3");
    assert_eq!((screen(&t), t.back()), ("2|3".into(), 4));
}

/// Anything at all that a program may write, in windows of any size.
#[test]
fn nonsense_does_no_harm() {
    let mut x = 0x2545_F491u32;
    let mut next = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as usize % n
    };
    let texts = [
        "a",
        "word ",
        "中",
        "😀",
        "e\u{301}",
        "👨\u{200D}👩",
        "❤\u{FE0F}",
        "\r\n",
        "\n",
        "\r",
        "\t",
        "\x08",
        "\x0e",
        "\x0f",
        "\x1b(0",
        "\x1b)0",
        "\x1b#8",
        "\x1b7",
        "\x1b8",
        "\x1bM",
        "\x1bD",
        "\x1bE",
        "\x1bH",
        "\x1bc",
        "\x1b[!p",
        "\x1b]8;;http://x\x07",
        "\x1b]8;;\x07",
        "\x1b]4;1;#123456\x07",
        "\x1b]133;A\x07",
        "\x1b]133;C\x07",
        "\x1b]52;c;YQ==\x07",
        "\x1b]9;4;1;250\x07",
        "\x1b]2;x\x1b\\",
        "\x1b]7;file://h/C:/%zz\x07",
        "\x1bP$qm\x1b\\",
        "\x1bP+q544e\x1b\\",
        "\x1b]10;?\x07",
        "\x1b]104\x07",
    ];
    for round in 0..300 {
        let mut t = Term::new(1 + next(40), next(12));
        t.joining = round % 2 == 0;
        t.follow_size = round % 3 == 0;
        t.set_limit(1 + next(60));
        for _ in 0..400 {
            match next(12) {
                0..4 => t.feed(texts[next(texts.len())].as_bytes()),
                4..8 => {
                    let numbers = [
                        0, 1, 2, 3, 5, 7, 25, 47, 999, 1000, 1002, 1006, 1049, 2004, 2026, 65_535,
                    ];
                    let mut s = String::from("\x1b[");
                    s.push_str(["", "", "", "?", ">", "="][next(6)]);
                    for i in 0..next(5) {
                        if i > 0 {
                            s.push_str([";", ";", ":"][next(3)]);
                        }
                        let n = if next(3) == 0 {
                            numbers[next(16)]
                        } else {
                            next(14)
                        };
                        s.push_str(&n.to_string());
                    }
                    s.push_str(["", "", "", " ", "$", "!"][next(6)]);
                    s.push((0x40 + next(0x3F) as u8) as char);
                    t.feed(s.as_bytes());
                }
                8 => {
                    let b: Vec<u8> = (0..next(30)).map(|_| next(256) as u8).collect();
                    t.feed(&b);
                }
                9 => t.resize(next(50), next(14)),
                10 => t.settling = next(2) == 0,
                _ => {
                    let at = (t.first_line() + next(30), next(50));
                    let _ = crate::find::link(&t, at);
                    let _ = crate::find::word(&t, at);
                    let _ = crate::find::line(&t, at);
                    let _ = t.text(at, (t.first_line() + next(90), next(50)));
                    let _ = t.block(at, (t.first_line() + next(9), next(50)));
                }
            }
            let (cols, rows) = t.size();
            assert!(t.cursor.0 < rows && t.cursor.1 < cols, "{:?}", t.cursor);
            assert!(t.screen.len() == rows && t.screen.iter().all(|l| l.len() == cols));
            t.take_responses();
        }
        let _ = t.everything();
        let _ = crate::find::all(&t, "a", false);
    }
}

/// What must be so whatever came.
fn sound(t: &Term) {
    assert_eq!(t.screen.len(), t.rows);
    assert!(t.cursor.0 < t.rows && t.cursor.1 < t.cols);
    assert!(t.top <= t.bottom && t.bottom < t.rows);
    assert_eq!(t.tabs.len(), t.cols);
    assert!(t.scrollback.len() <= t.limit);
    if let Some(m) = &t.main {
        assert_eq!(m.len(), t.rows);
        assert!(m.iter().all(|l| l.len() == t.cols));
    }
    for (r, l) in t.screen.iter().enumerate() {
        assert_eq!(l.len(), t.cols);
        for (i, c) in l.iter().enumerate() {
            match c.wide {
                1 => assert!(l.get(i + 1).is_some_and(|c| c.wide == 2), "{r} {i}"),
                2 => assert!(i > 0 && l[i - 1].wide == 1, "{r} {i}"),
                _ => {}
            }
        }
    }
}

#[rustfmt::skip]
const PIECES: &[&str] = &[
    "a", "word", " ", "\r", "\n", "\r\n", "\t", "\u{8}", "日", "本", "😀", "👨", "\u{200D}",
    "\u{FE0F}", "\u{301}", "ﾃ", "https://a.b/c_(d)", ")", "\x1b", "\x1b[", "\x1b]", "\x1bP",
    "\x1b\\", "\x07", "\x18", ";", ":", "?", "0", "1", "2", "3", "5", "9", "38", "65535", "m",
    "\x1b[H", "\x1b[5;3H", "\x1b[2;4r", "\x1b[r", "\x1b[?6h", "\x1b[?6l", "\x1b[?7l", "\x1b[?7h",
    "\x1b[?1049h", "\x1b[?1049l", "\x1b[?47h", "\x1b[?1047l", "\x1b[4h", "\x1b[4l", "\x1b[20h",
    "\x1b7", "\x1b8", "\x1b[s", "\x1b[u", "\x1bM", "\x1bD", "\x1bE", "\x1bH", "\x1bc", "\x1b[!p",
    "\x1b#8", "\x1b(0", "\x1b(B", "\x0E", "\x0F", "\x1b[2J", "\x1b[3J", "\x1b[J", "\x1b[1J",
    "\x1b[K", "\x1b[1K", "\x1b[@", "\x1b[3@", "\x1b[P", "\x1b[2P", "\x1b[X", "\x1b[4X", "\x1b[L",
    "\x1b[2M", "\x1b[S", "\x1b[2T", "\x1b[A", "\x1b[3B", "\x1b[C", "\x1b[9C", "\x1b[D", "\x1b[99G",
    "\x1b[d", "\x1b[I", "\x1b[2Z", "\x1b[3g", "\x1b[g", "\x1b[b", "\x1b[40b", "\x1b[8;4;9t",
    "\x1b[31m", "\x1b[0;1;4:3m", "\x1b[38;2;1;2;3m", "\x1b[48:5:9m", "\x1b[58:2::1:2:3m",
    "\x1b]8;;http://x/\x07", "\x1b]8;;\x07", "\x1b]133;A\x07", "\x1b]133;C\x07",
    "\x1b]0;t\x07", "\x1b]4;1;#123;2;?\x07", "\x1b]10;?;?;?\x1b\\", "\x1b]52;c;aGk=\x07",
    "\x1b]7;file://x/C:/%41%ff\x07", "\x1b]9;4;1;50\x07", "\x1b]104\x07", "\x1bP$qm\x1b\\",
    "\x1b[6n", "\x1b[?2026h", "\x1b[22t", "\x1b[23t",
];

/// Anything may come, and the window may become any size in the middle of it.
#[test]
fn whatever_comes_is_survived() {
    use crate::find;
    use crate::fuzz::{Rng, rounds};
    for seed in 0..rounds(150) {
        let mut g = Rng::new(seed);
        let mut t = Term::new(g.below(14), g.below(8));
        t.joining = g.one_in(2);
        t.follow_size = g.one_in(4);
        t.settling = g.one_in(8);
        t.set_limit(g.below(30));
        for _ in 0..g.below(60) {
            match g.below(10) {
                0 => t.resize(g.below(16), g.below(9)),
                1 => {
                    let b = g.bytes(12);
                    t.feed(&b);
                }
                2 => {
                    let mut b = g.text(PIECES, 6).into_bytes();
                    g.damage(&mut b);
                    t.feed(&b);
                }
                3 => {
                    let mut place = || (g.below(t.end_line() + 3), g.below(20));
                    let (a, b) = (place(), place());
                    let _ = (t.text(a, b), t.block(a, b));
                    let _ = (find::link(&t, a), find::word(&t, a), find::line(&t, a));
                    find::all(&t, g.pick(&["a", "本", "wo", " ", "😀"]), false);
                    t.everything();
                }
                4 if g.one_in(8) => t.forget(),
                4 if g.one_in(8) => t.notice("ended"),
                4 if g.one_in(8) => t.set_limit(g.below(30)),
                _ => {
                    let s = g.text(PIECES, 8);
                    t.feed(s.as_bytes());
                }
            }
            sound(&t);
        }
    }
}

/// However it is cut up, the same comes out; also by the quick way for plain text.
#[test]
fn it_matters_not_how_it_arrives() {
    use crate::fuzz::{Rng, rounds};
    for seed in 0..rounds(200) {
        let mut g = Rng::new(seed);
        let (cols, rows) = (2 + g.below(14), 1 + g.below(8));
        let mut s = g.text(PIECES, 60).into_bytes();
        if g.one_in(3) {
            g.damage(&mut s);
        }
        let [mut a, mut b] = [(); 2].map(|_| Term::new(cols, rows));
        (a.joining, b.joining) = (seed % 2 == 0, seed % 2 == 0);
        a.feed(&s);
        for c in &s {
            b.byte(*c);
        }
        assert_eq!(a.screen, b.screen, "{seed}");
        assert_eq!((a.cursor, a.wrap_pending), (b.cursor, b.wrap_pending));
        assert_eq!(a.everything(), b.everything(), "{seed}");
        assert_eq!(a.responses, b.responses, "{seed}");
    }
}

/// Links go on being links however many there were, and so do joined characters.
#[test]
fn there_is_always_room_for_another_link() {
    let mut t = Term::new(20, 4);
    t.joining = true;
    t.set_limit(1000);
    for i in 0..12_000u32 {
        t.feed(format!("\x1b]8;;https://x.y/{i}\x07here\x1b]8;;\x07 ").as_bytes());
        let mark = char::from_u32(0x300 + i % 100).unwrap();
        let letter = char::from_u32(0x4E00 + i / 100).unwrap();
        t.feed(format!("{letter}{mark}\r\n").as_bytes());
    }
    let n = t.end_line() - 2;
    for k in 0..900 {
        let line = t.line(n - k);
        let i = 11_999 - k as u32;
        assert_eq!(t.link(line[0].attr), Some(&*format!("https://x.y/{i}")));
        let text = t.text((n - k, 0), (n - k, 19));
        let mark = char::from_u32(0x300 + i % 100).unwrap();
        assert!(text.ends_with(mark), "{k}: {text}");
    }
    // When all are in use, the next ones are only text.
    let mut t = Term::new(20, 4);
    for i in 0..10_000 {
        t.feed(format!("\x1b]8;;https://x.y/{i}\x07h\x1b]8;;\x07\r\n").as_bytes());
    }
    let first = t.first_line();
    let goes = |t: &Term, n: usize| t.link(t.line(n)[0].attr).map(str::to_string);
    assert_eq!(goes(&t, first + 7).as_deref(), Some("https://x.y/7"));
    assert_eq!(goes(&t, first + 9000), None);
}
