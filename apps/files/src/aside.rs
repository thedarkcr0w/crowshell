//! What the desktop asks Windows' shell, asked in a process of its own.
//!
//! Icons, names and the desktop's menu bring the shell into the process that asks for them,
//! with everything apps add to it: forty libraries and 5 MB that stay for good, for a moment's
//! work at the start of the day. So the desktop starts itself as `crowshell-files --ask-shell`,
//! which answers what it reads from its standard input on its standard output, and ends when
//! there is nothing more to answer. An app's part of the shell that crashes ends that process,
//! and not the desktop; one that hangs is not waited for longer than [`PATIENCE`].
//!
//! All numbers are `u32`, little endian; a text is its length and UTF-8.

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use crow_win32::files;
use crow_win32::shell::Bgra;
use crow_win32::shellmenu::Node;

pub const HELPER: &str = "--ask-shell";
/// `CREATE_NO_WINDOW`: no console of its own (debug builds are console programs).
/// <https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags>
const NO_WINDOW: u32 = 0x0800_0000;

/// How long an answer may take. (A film's picture on a drive that has to wake up takes a
/// while.)
const PATIENCE: Duration = Duration::from_secs(30);

// What is asked.
const PICTURE: u32 = 1;
const MENU: u32 = 2;
const ITEMS: u32 = 3;
/// More files than a menu is asked for at once.
const MAX_PATHS: u32 = 10_000;

/// More than any of them is: the other side is not ours.
const MAX_TEXT: u32 = 1 << 20;
const MAX_SIDE: u32 = 4096;
const MAX_NODES: u32 = 10_000;
/// How many menus there are in each other at the most.
const MAX_DEPTH: u32 = 16;

/// What is known of a file: its picture, and its name as Windows shows it.
pub type Look = (Option<Bgra>, Option<String>);

/// The process, while it is wanted.
#[derive(Default)]
pub struct Aside(Option<Process>);

struct Process {
    to: BufWriter<ChildStdin>,
    from: BufReader<ChildStdout>,
    /// Told when something is asked (true), and when it is answered.
    asked: Sender<bool>,
}

impl Process {
    fn start() -> io::Result<Self> {
        Self::run(Command::new(std::env::current_exe()?).arg(HELPER), PATIENCE)
    }

    fn run(program: &mut Command, patience: Duration) -> io::Result<Self> {
        let mut child = program
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .creation_flags(NO_WINDOW)
            .spawn()?;
        match (child.stdin.take(), child.stdout.take()) {
            (Some(to), Some(from)) => {
                let (asked, hear) = channel();
                std::thread::Builder::new()
                    .name("shell-watch".into())
                    .spawn(move || watch(child, &hear, patience))?;
                Ok(Self {
                    to: BufWriter::new(to),
                    from: BufReader::new(from),
                    asked,
                })
            }
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
}

/// Ends the process when an answer takes too long, which ends the waiting for it. (It ends by
/// itself when nobody has more to ask: then its input is closed.)
fn watch(mut child: Child, asked: &Receiver<bool>, patience: Duration) {
    while let Ok(waits) = asked.recv() {
        if waits && let Err(RecvTimeoutError::Timeout) = asked.recv_timeout(patience) {
            eprintln!("the shell's process doesn't answer");
            let _ = child.kill();
            return;
        }
    }
}

impl Aside {
    /// Asks; `None` when there is no answer, because the process ended.
    fn ask<T>(
        &mut self,
        ask: impl FnOnce(&mut BufWriter<ChildStdin>) -> io::Result<()>,
        answer: impl FnOnce(&mut BufReader<ChildStdout>) -> io::Result<T>,
    ) -> io::Result<Option<T>> {
        let p = match &mut self.0 {
            Some(p) => p,
            none => none.insert(Process::start()?),
        };
        let _ = p.asked.send(true);
        let answered = ask(&mut p.to)
            .and_then(|()| p.to.flush())
            .and_then(|()| answer(&mut p.from));
        let _ = p.asked.send(false);
        match answered {
            Ok(a) => Ok(Some(a)),
            Err(e) => {
                eprintln!("the shell's process: {e}");
                self.end(); // the next one is asked in another
                Ok(None)
            }
        }
    }

    /// The picture (`px` pixels) and the name of a file. Takes a moment: worker threads.
    pub fn look(&mut self, path: &str, px: u32) -> Look {
        let asked = self.ask(
            |to| {
                put(to, PICTURE)?;
                put(to, px)?;
                put_text(to, path)
            },
            |from| {
                let picture = picture(from)?;
                let name = text(from)?;
                Ok((picture, (!name.is_empty()).then_some(name)))
            },
        );
        match asked {
            Ok(look) => look.unwrap_or_default(),
            Err(e) => {
                eprintln!("the shell's process not started: {e}");
                look(path, px)
            }
        }
    }

    /// The desktop's menu, read by `here` where no process can be started. As slow.
    pub fn menu(&mut self, here: impl FnOnce() -> Vec<Node>) -> Vec<Node> {
        match self.ask(|to| put(to, MENU), |from| nodes(from, 0)) {
            Ok(menu) => menu.unwrap_or_default(),
            Err(e) => {
                eprintln!("the shell's process not started: {e}");
                here()
            }
        }
    }

    /// The shell's menu of files and the programs that open them ([`crate::item_menu::read`]),
    /// read by `here` where no process can be started.
    pub fn items(
        &mut self,
        paths: &[std::path::PathBuf],
        here: impl FnOnce(&[std::path::PathBuf]) -> (Vec<Node>, Vec<Node>),
    ) -> (Vec<Node>, Vec<Node>) {
        let asked = self.ask(
            |to| {
                put(to, ITEMS)?;
                put(to, paths.len() as u32)?;
                paths
                    .iter()
                    .try_for_each(|p| put_text(to, &p.to_string_lossy()))
            },
            |from| Ok((nodes(from, 0)?, nodes(from, 0)?)),
        );
        match asked {
            Ok(menu) => menu.unwrap_or_default(),
            Err(e) => {
                eprintln!("the shell's process not started: {e}");
                here(paths)
            }
        }
    }

    /// Nothing more is asked for now.
    pub fn end(&mut self) {
        self.0 = None;
    }
}

fn look(path: &str, px: u32) -> Look {
    (files::thumbnail(path, px), files::display_name(path))
}

/// `--ask-shell`: answers until nobody asks any more.
pub fn help() -> io::Result<()> {
    let (mut from, mut to) = (io::stdin().lock(), BufWriter::new(io::stdout().lock()));
    loop {
        match number(&mut from) {
            Ok(PICTURE) => {
                let px = number(&mut from)?;
                let path = text(&mut from)?;
                let (picture, name) = look(&path, px);
                put_picture(&mut to, picture.as_ref())?;
                put_text(&mut to, &name.unwrap_or_default())?;
            }
            Ok(MENU) => put_nodes(&mut to, &crate::desk_menu::read())?,
            Ok(ITEMS) => {
                let n = number(&mut from)?;
                if n > MAX_PATHS {
                    return Err(bad());
                }
                let paths = (0..n)
                    .map(|_| text(&mut from).map(std::path::PathBuf::from))
                    .collect::<io::Result<Vec<_>>>()?;
                let (menu, apps) = crate::item_menu::read(&paths);
                put_nodes(&mut to, &menu)?;
                put_nodes(&mut to, &apps)?;
            }
            Ok(_) => return Err(bad()),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        }
        to.flush()?;
    }
}

fn bad() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn number(from: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    from.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn put(to: &mut impl Write, n: u32) -> io::Result<()> {
    to.write_all(&n.to_le_bytes())
}

fn text(from: &mut impl Read) -> io::Result<String> {
    let len = number(from)?;
    if len > MAX_TEXT {
        return Err(bad());
    }
    let mut b = vec![0u8; len as usize];
    from.read_exact(&mut b)?;
    String::from_utf8(b).map_err(|_| bad())
}

fn put_text(to: &mut impl Write, s: &str) -> io::Result<()> {
    put(to, s.len() as u32)?;
    to.write_all(s.as_bytes())
}

fn picture(from: &mut impl Read) -> io::Result<Option<Bgra>> {
    let (width, height) = (number(from)?, number(from)?);
    if width == 0 || height == 0 {
        return Ok(None);
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(bad());
    }
    let mut data = vec![0u8; width as usize * height as usize * 4];
    from.read_exact(&mut data)?;
    Ok(Some(Bgra {
        width,
        height,
        data,
    }))
}

fn put_picture(to: &mut impl Write, p: Option<&Bgra>) -> io::Result<()> {
    let whole = |p: &&Bgra| p.width > 0 && p.data.len() == p.width as usize * p.height as usize * 4;
    match p.filter(whole) {
        Some(p) => {
            put(to, p.width)?;
            put(to, p.height)?;
            to.write_all(&p.data)
        }
        None => {
            put(to, 0)?;
            put(to, 0)
        }
    }
}

fn nodes(from: &mut impl Read, depth: u32) -> io::Result<Vec<Node>> {
    let n = number(from)?;
    if n > MAX_NODES || depth > MAX_DEPTH {
        return Err(bad());
    }
    let node = |_| {
        let id = number(from)?;
        let flags = number(from)?;
        let (label, verb, command) = (text(from)?, text(from)?, text(from)?);
        Ok(Node {
            id,
            label,
            verb,
            image: picture(from)?,
            separator: flags & 1 != 0,
            disabled: flags & 2 != 0,
            checked: flags & 4 != 0,
            command: (flags & 8 != 0).then_some(command),
            sub: nodes(from, depth + 1)?,
        })
    };
    (0..n).map(node).collect()
}

fn put_nodes(to: &mut impl Write, all: &[Node]) -> io::Result<()> {
    put(to, all.len() as u32)?;
    for n in all {
        put(to, n.id)?;
        let flags = [n.separator, n.disabled, n.checked, n.command.is_some()];
        let flag = |(i, on): (usize, bool)| u32::from(on) << i;
        put(to, flags.into_iter().enumerate().map(flag).sum())?;
        put_text(to, &n.label)?;
        put_text(to, &n.verb)?;
        put_text(to, n.command.as_deref().unwrap_or_default())?;
        put_picture(to, n.image.as_ref())?;
        put_nodes(to, &n.sub)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_hangs_is_not_waited_for() {
        // Says nothing until its input is closed.
        let mut silent = Command::new(crow_win32::elevated::system32("findstr.exe"));
        let p = Process::run(silent.arg("x"), Duration::from_millis(50)).unwrap();
        let mut a = Aside(Some(p));
        let t = std::time::Instant::now();
        let got = a.ask(|to| put(to, MENU), number);
        assert!(matches!(got, Ok(None)) && a.0.is_none());
        assert!(t.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn menus_arrive_as_they_were_sent() {
        let image = Bgra {
            width: 1,
            height: 2,
            data: vec![1, 2, 3, 4, 5, 6, 7, 8],
        };
        let all = vec![
            Node {
                id: 7,
                label: "Öffnen".into(),
                verb: "open".into(),
                image: Some(image.clone()),
                disabled: true,
                sub: vec![Node {
                    command: Some(String::new()),
                    checked: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
            Node {
                separator: true,
                ..Default::default()
            },
        ];
        let mut pipe = Vec::new();
        put_nodes(&mut pipe, &all).unwrap();
        let got = nodes(&mut pipe.as_slice(), 0).unwrap();
        assert_eq!(format!("{got:?}"), format!("{all:?}"));
        for n in 0..pipe.len() {
            assert!(nodes(&mut &pipe[..n], 0).is_err());
        }
        let mut pipe = Vec::new();
        put_picture(&mut pipe, Some(&image)).unwrap();
        put_picture(&mut pipe, None).unwrap();
        let mut from = pipe.as_slice();
        assert_eq!(picture(&mut from).unwrap(), Some(image));
        assert_eq!(picture(&mut from).unwrap(), None);
    }
}
