//! Real programs in ConPTY, without a window: what our grid shows must be what ConPTY's own
//! screen shows, while the size changes. Slow, and needs the programs, so run by name:
//! `cargo test -p crowshell-terminal harness::resizing -- --ignored --exact --nocapture`
//! (`CROWSHELL_HARNESS=less` for the cases with that in their name).

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crow_win32::console::Screen;
use crow_win32::pty::{Command, Pty};

use crate::vt::Term;

struct Case {
    term: Term,
    pty: Pty,
    news: Receiver<()>,
    all: Vec<u8>,
}

impl Case {
    /// Starts a program, in Windows' own console host or another one.
    fn start(line: &str, cols: usize, rows: usize) -> Self {
        let host = std::env::var("CROWSHELL_HARNESS_HOST").ok();
        let (tx, news) = channel();
        let cmd = Command {
            command_line: line,
            cwd: None,
            env: &[],
            cols: cols as u16,
            rows: rows as u16,
        };
        let notify = Box::new(move || {
            let _ = tx.send(());
        });
        let pty = match &host {
            Some(h) => Pty::spawn_in(h, &cmd, notify),
            None => Pty::spawn(&cmd, notify),
        };
        let mut term = Term::new(cols, rows);
        term.joining = host.is_some();
        let pty = pty.expect(line);
        Self {
            term,
            pty,
            news,
            all: Vec::new(),
        }
    }

    /// Reads for so long.
    fn run(&mut self, ms: u64) {
        let until = Instant::now() + Duration::from_millis(ms);
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            if self.news.recv_timeout(left).is_err() {
                return;
            }
            let out = self.pty.take_output();
            self.all.extend_from_slice(&out);
            self.term.feed(&out);
            let r = self.term.take_responses();
            if !r.is_empty() {
                self.pty.write(&r);
            }
        }
    }

    /// Reads until nothing came for a while.
    fn settle(&mut self) {
        for _ in 0..40 {
            let before = self.all.len();
            self.run(250);
            if self.all.len() == before {
                return;
            }
        }
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        // What it wrote for the size it had first.
        self.run(0);
        self.pty.resize(cols as u16, rows as u16);
        self.term.resize(cols, rows);
        self.term.settling = true;
    }

    fn lines(&self) -> Vec<String> {
        let t = &self.term;
        let first = t.screen_line();
        (first..t.end_line())
            .map(|n| t.text((n, 0), (n, usize::MAX - 1)))
            .collect()
    }

    /// What differs from what ConPTY shows.
    fn differs(&self) -> Option<String> {
        // A host of another kind is no program of its console; what it started is.
        let host = self.pty.pid();
        let all = crow_win32::procs::snapshot().ok()?;
        let child = all.iter().find(|p| p.parent == host && self.pty.handed());
        let want = console_of(child.map_or(host, |p| p.pid))?;
        let got = self.lines();
        let mut s = String::new();
        if (want.cols, want.rows) != self.term.size() {
            s += &format!(
                "size {:?}, not {}x{}\n",
                self.term.size(),
                want.cols,
                want.rows
            );
        }
        for (i, w) in want.lines.iter().enumerate() {
            // The console tells of no characters beyond the first 65536.
            let g: String = got
                .get(i)
                .map_or("(none)", |g| g.as_str())
                .chars()
                .map(|c| if c as u32 > 0xFFFF { '\u{FFFD}' } else { c })
                .collect();
            if g != *w {
                s += &format!("  row {i}: {g:?}\n  should: {w:?}\n");
            }
        }
        if want.cursor != self.term.cursor {
            s += &format!(
                "cursor {:?}, should be {:?}\n",
                self.term.cursor, want.cursor
            );
        }
        (!s.is_empty()).then_some(s)
    }
}

/// Asks another process of ours ([`console_child`]): one has to leave one's own console for it.
fn console_of(pid: u32) -> Option<Screen> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let file = std::env::temp_dir().join(format!("crowshell-harness-{pid}"));
    let ok = std::process::Command::new(std::env::current_exe().ok()?)
        .args(["--exact", "harness::console_child", "--ignored"])
        .env("CROWSHELL_CONSOLE_OF", pid.to_string())
        .env("CROWSHELL_CONSOLE_TO", &file)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !ok.status.success() {
        eprintln!("{}", String::from_utf8_lossy(&ok.stdout));
    }
    let text = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    let mut it = text.split('\n');
    let mut n = it.next()?.split(' ').map(|n| n.parse().unwrap_or(0));
    let mut n = || n.next().unwrap_or(0);
    Some(Screen {
        cols: n(),
        rows: n(),
        cursor: (n(), n()),
        lines: it.map(String::from).collect(),
    })
}

#[test]
#[ignore = "started by the harness"]
fn console_child() {
    let (Ok(pid), Ok(to)) = (
        std::env::var("CROWSHELL_CONSOLE_OF"),
        std::env::var("CROWSHELL_CONSOLE_TO"),
    ) else {
        return;
    };
    let s = crow_win32::console::screen_of(pid.parse().unwrap()).unwrap();
    let head = format!("{} {} {} {}\n", s.cols, s.rows, s.cursor.0, s.cursor.1);
    std::fs::write(to, head + &s.lines.join("\n")).unwrap();
}

const SIZES: [(usize, usize); 9] = [
    (80, 25),
    (61, 25),
    (61, 12),
    (120, 12),
    (120, 40),
    (33, 8),
    (90, 30),
    (40, 30),
    (100, 25),
];

/// What is typed, then how long until the next.
type Typing = &'static [(&'static str, u64)];

const CASES: &[(&str, &str, Typing)] = &[
    (
        "cmd",
        "cmd.exe /d /k",
        &[
            (
                "for /L %i in (1,1,40) do @echo line %i aaaaaaaaaabbbbbbbbbbccccccccccddddddddddeeeeeeeeeeffffffffff\r",
                600,
            ),
            ("echo short\r", 100),
            (
                "rem a long command that is being typed while the window changes its size, over and over again",
                100,
            ),
        ],
    ),
    (
        "cmd few lines",
        "cmd.exe /d /k",
        &[("echo one\r", 100), ("echo two 界界 x\r", 100)],
    ),
    (
        "powershell",
        "powershell.exe -NoLogo -NoProfile",
        &[
            ("1..30 | % { \"line $_ \" + ('x' * ($_ * 5)) }\r", 900),
            (
                "Write-Host -ForegroundColor Red a long command that is typed and longer than the window is",
                500,
            ),
        ],
    ),
    (
        "less",
        "\"C:\\Program Files\\Git\\usr\\bin\\less.exe\" C:\\Windows\\System32\\drivers\\etc\\services",
        &[(" ", 300), ("j", 100), ("j", 100), ("k", 100)],
    ),
    (
        "vim",
        "\"C:\\Program Files\\Git\\usr\\bin\\vim.exe\" -u NONE -R C:\\Windows\\System32\\drivers\\etc\\services",
        &[("10j", 200), ("\x06", 200), (":set nu\r", 200)],
    ),
    ("footer", "python -u FOOTER", &[]),
];

/// A program that keeps some lines at the bottom as AI agents do: it goes up, erases, prints
/// what is new, and draws them again.
const FOOTER: &str = r#"
import sys, time, shutil
w = sys.stdout.write
def footer(n):
    c = shutil.get_terminal_size().columns
    return ["-" * (c - 1), "> typing " + str(n), "-" * (c - 1), "? for help"]
up = 0
for n in range(120):
    f = footer(n)
    if up: w("\x1b[%dA" % up)
    w("\r\x1b[J")
    if n % 3 == 0: w("message %d %s\n" % (n, "word " * (n % 25)))
    w("\n".join(f))
    up = len(f) - 1
    sys.stdout.flush()
    time.sleep(0.03)
time.sleep(60)
"#;

#[test]
#[ignore = "starts programs"]
fn resizing() {
    let footer = std::env::temp_dir().join("crowshell-footer.py");
    std::fs::write(&footer, FOOTER).unwrap();
    let only = std::env::var("CROWSHELL_HARNESS").unwrap_or_default();
    let mut bad = 0;
    for (name, line, typing) in CASES {
        if !name.contains(&only) {
            continue;
        }
        let line = line.replace("FOOTER", &footer.display().to_string());
        let (c, r) = SIZES[0];
        let mut case = Case::start(&line, c, r);
        case.run(700);
        for (keys, ms) in *typing {
            case.pty.write(keys.as_bytes());
            case.run(*ms);
        }
        let mut report = |case: &mut Case, when: String| {
            case.settle();
            match case.differs() {
                Some(d) => {
                    bad += 1;
                    println!("{name}, {when}:\n{d}");
                }
                None => println!("{name}, {when}: same"),
            }
        };
        report(&mut case, "at first".into());
        for (c, r) in SIZES.iter().cycle().skip(1).take(SIZES.len()) {
            case.resize(*c, *r);
            report(&mut case, format!("{c}x{r}"));
        }
        // One right after the other, as when dragging, while it writes.
        case.pty.write(b"\r");
        for (c, r) in SIZES {
            case.resize(c, r);
            case.run(30);
        }
        report(&mut case, "dragged".into());
        if std::env::var_os("CROWSHELL_HARNESS_DUMP").is_some() {
            println!("{}", case.term.everything());
            println!("{:?}", String::from_utf8_lossy(&case.all));
        }
    }
    assert_eq!(bad, 0);
}

/// A program that writes whatever there is to write: text, wide characters, and sequences of
/// every kind, the same ones for the same number.
const ANYTHING: &str = r#"
import sys, random, os, time
os.system("")
r = random.Random(int(sys.argv[1]))
C, R = 60, 20
out = []
def n(m): return r.randint(1, m)
words = ["a", "xyz", "word ", "0123456789" * 3, "\u6f22\u5b57", "\u2500" * 5, "x" * 59, "\U0001f680"]
def one():
    k = r.randint(0, 34)
    if k < 12: return r.choice(words)
    return [
        lambda: "\r\n", lambda: "\n", lambda: "\r", lambda: "\t", lambda: "\b",
        lambda: "\x1b[%d;%dH" % (n(R), n(C)), lambda: "\x1b[%d%s" % (n(4), r.choice("ABCDEFG")),
        lambda: "\x1b[%d%s" % (n(R), r.choice("d")), lambda: "\x1b[%dJ" % r.randint(0, 2),
        lambda: "\x1b[%dK" % r.randint(0, 2), lambda: "\x1b[%d%s" % (n(6), r.choice("@PXLMST")),
        lambda: "\x1b[%d;%dr" % (n(8), 10 + n(10)), lambda: "\x1b[r", lambda: "\x1bM",
        lambda: "\x1bD", lambda: "\x1bE", lambda: "\x1b7", lambda: "\x1b8",
        lambda: "\x1b[%d%s" % (n(3), r.choice("IZ")), lambda: "\x1b[?6" + r.choice("hl"),
        lambda: "\x1b[?7h", lambda: "\x1b[4l",
        lambda: "\x1b[%db" % n(5),
    ][r.randint(0, 22)]()
for _ in range(int(sys.argv[2])): out.append(one())
out.append("\x1b[?6l\x1b[?7h\x1b[4l")
sys.stdout.buffer.write("".join(out).encode())
sys.stdout.buffer.flush()
time.sleep(60)
"#;

/// What a program writes looks in our grid as it does in the console's own: in Windows
/// Terminal's host (`CROWSHELL_HARNESS_HOST`), which passes on what programs write as it is.
#[test]
#[ignore = "starts programs"]
fn anything() {
    let py = std::env::temp_dir().join("crowshell-anything.py");
    std::fs::write(&py, ANYTHING).unwrap();
    let run = |seed: u32, n: u32| {
        let line = format!("python {} {seed} {n}", py.display());
        let mut case = Case::start(&line, 60, 20);
        case.run(400);
        case.settle();
        (case.differs(), case)
    };
    // `CROWSHELL_HARNESS=5`: only that one, and with how much of it the difference begins.
    let only = std::env::var("CROWSHELL_HARNESS").ok();
    if let Some(seed) = only.and_then(|o| o.parse::<u32>().ok()) {
        let (mut good, mut wrong) = (0, 400);
        while wrong - good > 1 {
            let n = (good + wrong) / 2;
            match run(seed, n).0 {
                Some(_) => wrong = n,
                None => good = n,
            }
        }
        let (d, case) = run(seed, wrong);
        let all = String::from_utf8_lossy(&case.all).into_owned();
        let tail: String = all.chars().rev().take(700).collect();
        let tail: String = tail.chars().rev().collect();
        println!("{seed}, {wrong}:\n{}\n{tail:?}", d.unwrap_or_default());
        return;
    }
    let mut bad = 0;
    for seed in 0..40 {
        if let Some(d) = run(seed, 400).0 {
            bad += 1;
            println!("{seed}:\n{d}");
        }
    }
    assert_eq!(bad, 0);
}

/// Keys as ConPTY wants them do what they should, and shells tell where they are.
#[test]
#[ignore = "starts programs"]
fn shells_take_keys_and_tell_where_they_are() {
    use crate::{keys, profiles, vt::PROMPT};
    for shell in ["cmd.exe /d", "powershell.exe -NoLogo -NoProfile"] {
        let (line, env) = profiles::with_marks(shell);
        let (tx, news) = channel();
        let cmd = Command {
            command_line: &line,
            cwd: Some("C:\\Windows"),
            env: &env
                .iter()
                .map(|(k, v)| (*k, v.as_str()))
                .collect::<Vec<_>>(),
            cols: 100,
            rows: 25,
        };
        let pty = Pty::spawn(
            &cmd,
            Box::new(move || {
                let _ = tx.send(());
            }),
        );
        let mut case = Case {
            term: Term::new(100, 25),
            pty: pty.unwrap(),
            news,
            all: Vec::new(),
        };
        case.run(1500);
        case.settle();
        assert!(case.term.modes.win32_input && case.term.modes.focus);
        let key = |vk: u16, unit: char, state: u32| {
            let mut b = keys::win32(vk, 0, unit as u16, true, state, 1);
            b.extend(keys::win32(vk, 0, unit as u16, false, state, 1));
            b
        };
        for c in "echo KEYS".chars() {
            let vk = c.to_ascii_uppercase() as u16;
            let shift = if c.is_ascii_uppercase() { 0x10 } else { 0 };
            case.pty.write(&key(vk, c, shift));
        }
        // One letter too many, which Backspace takes away.
        case.pty.write(&key(0x58, 'x', 0));
        case.pty.write(&key(0x08, '\u{8}', 0));
        case.pty.write(&key(0x0D, '\r', 0));
        case.run(500);
        case.settle();
        case.pty.write(b"cd ..\r");
        case.run(500);
        case.settle();
        println!("{shell}:\n{}", case.term.everything());
        let lines = case.lines();
        assert!(lines.iter().any(|l| l == "KEYS"));
        assert_eq!(case.term.folder.as_deref(), Some("C:\\"));
        let t = &case.term;
        let marked: Vec<String> = (t.first_line()..t.end_line())
            .filter(|n| t.marks(*n) & PROMPT != 0)
            .map(|n| t.text((n, 0), (n, 99)))
            .collect();
        println!("marked: {marked:?}");
        assert_eq!(marked.len(), 3);
        assert_eq!(case.differs(), None);
    }
}

/// A lot of output arrives whole, in order, once.
#[test]
#[ignore = "starts programs"]
fn much_output() {
    let n = 20_000;
    let py = std::env::temp_dir().join("crowshell-much.py");
    let code = format!("import sys\nfor i in range({n}):\n  print('line', i, 'x' * (i % 100))\n");
    std::fs::write(&py, code).unwrap();
    let t0 = Instant::now();
    let mut case = Case::start(&format!("python {}", py.display()), 120, 30);
    case.term.set_limit(100_000);
    for _ in 0..600 {
        case.run(100);
        if case.pty.exited() {
            break;
        }
    }
    case.run(300);
    println!("{} bytes in {:?}", case.all.len(), t0.elapsed());
    let text = case.term.everything();
    let got: Vec<&str> = text.lines().collect();
    for i in 0..n {
        let want = format!("line {i} {}", "x".repeat(i % 100));
        assert_eq!(got.get(i).copied(), Some(want.trim_end()), "line {i}");
    }
}
