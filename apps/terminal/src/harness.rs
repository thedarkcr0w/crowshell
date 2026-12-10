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
    fn start(line: &str, cols: usize, rows: usize) -> Self {
        let (tx, news) = channel();
        let cmd = Command {
            command_line: line,
            cwd: None,
            env: &[],
            cols: cols as u16,
            rows: rows as u16,
        };
        let pty = Pty::spawn(
            &cmd,
            Box::new(move || {
                let _ = tx.send(());
            }),
        )
        .expect(line);
        let mut term = Term::new(cols, rows);
        term.follow_size = false;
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
        let want = console_of(self.pty.pid())?;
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
            let g = got.get(i).map_or("(none)", |g| g.as_str());
            if g != w {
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
