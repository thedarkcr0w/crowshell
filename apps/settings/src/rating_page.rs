//! Settings > Experience Index: Windows 7's Windows Experience Index. Windows still rates PCs
//! (WinSAT), it only no longer shows the scores. Rating again needs an administrator.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/winsat/win32-winsat>
//! - <https://learn.microsoft.com/en-us/windows/win32/winsat/windows-system-assessment-tool-portal>
//!
//! Where Windows can't, a small measurement of our own is better than nothing.

use std::hint::black_box;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use crow_win32::hw::wmi::Wmi;
use crow_win32::{Win, clock, elevated, sysinfo};

use crate::backup::size_text;
use crate::job::{self, Teller};
use crate::page::{Button, Group, Note, Row, Source, Tone, Worker, button, choice, primary};
use crate::{SEC_STORAGE, SEC_SYSTEM, SEC_TROUBLE};

const RATE: usize = 1;
const STOP: usize = 2;
const OURS: usize = 3;
const SYSTEM: usize = 4;
const STORAGE: usize = 5;
const SLOW: usize = 6;
/// A score, which is not a button.
const SCORE: usize = 7;

const WINSAT: &str = "winsat.exe";

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Scores {
    pub processor: f32,
    pub memory: f32,
    /// `None`: it was not rated.
    pub graphics: Option<f32>,
    pub gaming: Option<f32>,
    pub disk: f32,
}

impl Scores {
    /// The lowest one, as in Windows 7: a PC is as fast as its slowest part.
    pub fn base(&self) -> f32 {
        let always = [self.processor, self.memory, self.disk];
        let more = self.graphics.into_iter().chain(self.gaming);
        always.into_iter().chain(more).fold(f32::MAX, f32::min)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Rating {
    pub scores: Scores,
    /// Something was built in or taken out since.
    old: bool,
    when: Option<SystemTime>,
    /// We measured it ourselves.
    ours: bool,
}

/// What Windows rated this PC, if it did. Worker threads only, with COM.
pub fn rated() -> Option<Rating> {
    let w = Wmi::connect(r"root\cimv2").ok()?;
    let rows = w
        .query(
            "SELECT * FROM Win32_WinSAT",
            &[
                "CPUScore",
                "MemoryScore",
                "GraphicsScore",
                "D3DScore",
                "DiskScore",
                "WinSATAssessmentState",
            ],
        )
        .ok()?;
    let r = rows.first()?;
    let n = |i: usize| r[i].number().map(|n| n as f32).filter(|n| *n > 0.0);
    // 1: valid, 2: the hardware changed; else there are no scores.
    let state = r[5].number()? as u32;
    if state != 1 && state != 2 {
        return None;
    }
    Some(Rating {
        scores: Scores {
            processor: n(0)?,
            memory: n(1)?,
            graphics: n(2),
            gaming: n(3),
            disk: n(4)?,
        },
        old: state == 2,
        when: newest_assessment(),
        ours: false,
    })
}

/// When Windows rated it last: it keeps what it found in files.
fn newest_assessment() -> Option<SystemTime> {
    let root = PathBuf::from(std::env::var_os("SystemRoot")?);
    let dir = std::fs::read_dir(root.join(r"Performance\WinSAT\DataStore")).ok()?;
    dir.flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            n.contains("formal") && n.ends_with(".xml")
        })
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .max()
}

fn can_rate() -> bool {
    std::path::Path::new(&elevated::system32(WINSAT)).exists()
}

// --- Our own ----------------------------------------------------------------------------------

/// 1.0 for `low` or less, 9.9 for `high` or more, in between by how many times it doubles
/// (pure; unit tested).
fn score(value: f64, low: f64, high: f64) -> f32 {
    let part = (value.max(low) / low).ln() / (high / low).ln();
    let s = 1.0 + 8.9 * part.clamp(0.0, 1.0);
    ((s * 10.0).round() / 10.0) as f32
}

/// Millions of steps a second, on all processors.
fn measure_processor() -> f64 {
    const TIME: Duration = Duration::from_millis(1200);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let all: u64 = std::thread::scope(|s| {
        let work: Vec<_> = (0..threads)
            .map(|i| {
                s.spawn(move || {
                    let (start, mut steps) = (Instant::now(), 0u64);
                    let (mut x, mut y) = (0x9E37_79B9_u64 + i as u64, 1.0f64);
                    while start.elapsed() < TIME {
                        for _ in 0..50_000 {
                            x ^= x << 13;
                            x ^= x >> 7;
                            x ^= x << 17;
                            y = (y * 1.000_001 + (x & 0xFF) as f64).sqrt();
                        }
                        steps += 50_000;
                    }
                    black_box((x, y));
                    steps
                })
            })
            .collect();
        work.into_iter().filter_map(|w| w.join().ok()).sum()
    });
    all as f64 / TIME.as_secs_f64() / 1e6
}

/// GB copied a second.
fn measure_memory() -> f64 {
    const SIZE: usize = 128 << 20;
    let from = vec![1u8; SIZE];
    let mut to = vec![0u8; SIZE];
    let start = Instant::now();
    let mut n = 0;
    while n < 4 || start.elapsed() < Duration::from_millis(800) {
        black_box(&mut to).copy_from_slice(black_box(&from));
        n += 1;
    }
    (n * SIZE) as f64 / start.elapsed().as_secs_f64() / 1e9
}

/// MB written a second, to a file that is gone afterwards.
fn measure_disk(stop: &AtomicBool) -> Option<f64> {
    let path = std::env::temp_dir().join(format!("crowshell-rating-{}.tmp", std::process::id()));
    // Not all the same, which some drives write faster.
    let mut x = 0x2545_F491_u64;
    let block: Vec<u8> = (0..4 << 20)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect();
    let write = || -> std::io::Result<f64> {
        let mut f = std::fs::File::create(&path)?;
        let start = Instant::now();
        let mut n = 0u64;
        while n < 128 && start.elapsed() < Duration::from_secs(6) && !stop.load(Ordering::Relaxed) {
            f.write_all(&block)?;
            n += 1;
        }
        f.sync_all()?;
        Ok((n * block.len() as u64) as f64 / start.elapsed().as_secs_f64() / 1e6)
    };
    let r = write();
    let _ = std::fs::remove_file(&path);
    r.ok()
}

fn measure(stop: &AtomicBool, on: impl Fn(&str)) -> Option<Rating> {
    let go_on = || (!stop.load(Ordering::Relaxed)).then_some(());
    on("The processor\u{2026}");
    let processor = score(measure_processor(), 150.0, 40_000.0);
    go_on()?;
    on("The memory\u{2026}");
    let memory = score(measure_memory(), 1.0, 40.0);
    go_on()?;
    on("The drive\u{2026}");
    let disk = score(measure_disk(stop)?, 20.0, 5000.0);
    go_on()?;
    let r = Rating {
        scores: Scores {
            processor,
            memory,
            graphics: None,
            gaming: None,
            disk,
        },
        old: false,
        when: Some(SystemTime::now()),
        ours: true,
    };
    if let Some(f) = ours_file() {
        let _ = std::fs::write(f, format!("{processor} {memory} {disk}"));
    }
    Some(r)
}

fn ours_file() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join("rating"))
}

/// What we measured the last time.
fn ours() -> Option<Rating> {
    let f = ours_file()?;
    let t = std::fs::read_to_string(&f).ok()?;
    let v: Vec<f32> = t
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    let &[processor, memory, disk] = v.as_slice() else {
        return None;
    };
    Some(Rating {
        scores: Scores {
            processor,
            memory,
            graphics: None,
            gaming: None,
            disk,
        },
        old: false,
        when: f.metadata().ok()?.modified().ok(),
        ours: true,
    })
}

// --- The page ---------------------------------------------------------------------------------

enum Msg {
    Rated(Option<Rating>),
    Parts(Parts),
    /// What is being rated.
    Doing(String),
    Done(Note),
}

/// Which part each score is of, and what it is called.
struct Parts {
    processor: String,
    memory: String,
    graphics: String,
    disk: String,
}

fn parts() -> Parts {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let disk = crow_win32::disks::list().into_iter().find(|d| {
        let volumes = d.parts.iter().filter_map(|p| p.volume.as_ref());
        volumes.into_iter().any(|v| v.system)
    });
    Parts {
        processor: sysinfo::cpu().name,
        memory: size_text(sysinfo::installed_memory()),
        graphics: sysinfo::gpus()
            .into_iter()
            .max_by_key(|g| g.vram)
            .map(|g| g.name)
            .unwrap_or_default(),
        disk: disk.map_or(drive, |d| d.name),
    }
}

pub struct RatingPage {
    worker: Worker<Msg>,
    parts: Option<Parts>,
    rating: Option<Rating>,
    read: bool,
    doing: Option<String>,
    started: Option<Instant>,
    stop: Arc<AtomicBool>,
}

impl RatingPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            worker: Worker::new(win),
            parts: None,
            rating: None,
            read: false,
            doing: None,
            started: None,
            stop: Arc::default(),
        };
        p.worker.run(|r| {
            r.send(Msg::Parts(parts()));
            r.send(Msg::Rated(rated().or_else(ours)));
        });
        p
    }

    fn rate(&mut self) {
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        self.doing = Some("Getting ready\u{2026}".into());
        self.started = Some(Instant::now());
        self.worker.then(move |r| {
            let done = job::run("rate", &[], &stop, |l| {
                // "> Running: Feature Enumeration ''": WinSAT's own words.
                let words = l.trim_start_matches(['>', ' ']).trim_end_matches("''");
                r.send(Msg::Doing(words.trim().to_string()));
            });
            r.send(Msg::Rated(rated().or_else(ours)));
            r.send(Msg::Done(job::note(
                done,
                "This PC was rated",
                "It couldn't be rated",
            )));
        });
    }

    fn measure(&mut self) {
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        self.doing = Some("Getting ready\u{2026}".into());
        self.worker.then(move |r| {
            let m = measure(&stop, |t| r.send(Msg::Doing(t.into())));
            let note = match &m {
                Some(_) => ("This PC was measured".into(), false),
                None => ("It was not measured".into(), true),
            };
            if m.is_some() {
                r.send(Msg::Rated(m));
            }
            r.send(Msg::Done(Some(note)));
        });
    }

    fn top(&self) -> Group {
        let mut rows = Vec::new();
        match &self.rating {
            None if !self.read => rows.push(Row::new('\u{E9D9}', "Reading\u{2026}", "")),
            None => {
                let sub = match can_rate() {
                    true => "Windows can rate it, in a minute or two",
                    false => "This Windows can't, but we can measure a little ourselves",
                };
                rows.push(
                    Row::new('\u{E9D9}', "This PC was not rated yet", sub).with(vec![
                        match can_rate() {
                            true => primary("Rate this PC", RATE),
                            false => primary("Measure", OURS),
                        },
                    ]),
                );
            }
            Some(r) => {
                let sub = match r.ours {
                    true => "Base score, by our own measure: the lowest of the scores",
                    false => "Base score: the lowest of the scores below",
                };
                let mut row = Row::new('\u{E9D9}', format!("{:.1}", r.scores.base()), sub).large();
                if self.doing.is_none() {
                    row = row.with(vec![match r.ours {
                        true => button("Measure again", OURS),
                        false => button("Rate again", RATE),
                    }]);
                }
                rows.push(row);
            }
        }
        if let Some(d) = &self.doing {
            rows.push(
                Row::new('\u{E895}', "Rating this PC", d)
                    .detail("Takes a minute or two. The picture may flicker; leave the PC alone")
                    .tone(Tone::Warning)
                    .with(vec![button("Stop", STOP)]),
            );
        } else if self.rating.as_ref().is_some_and(|r| r.old) {
            rows.push(
                Row::new(
                    '\u{E7BA}',
                    "The scores are old",
                    "The hardware changed since. Rate it again for new ones",
                )
                .tone(Tone::Warning),
            );
        }
        Group::new("", rows)
    }

    fn scores(&self) -> Option<Group> {
        let r = self.rating.as_ref()?;
        let p = self.parts.as_ref()?;
        let s = r.scores;
        let base = s.base();
        let of = |glyph, title: &str, what: &str, part: &str, score: Option<f32>| {
            let chip: Button = match score {
                Some(v) => choice(format!("{v:.1}"), v == base, SCORE),
                None => choice("\u{2013}", false, SCORE),
            };
            Row::new(glyph, title, part).detail(what).with(vec![chip])
        };
        let rows = vec![
            of(
                '\u{E950}',
                "Processor",
                "Calculations per second",
                &p.processor,
                Some(s.processor),
            ),
            of(
                '\u{EEA0}',
                "Memory (RAM)",
                "Memory operations per second",
                &p.memory,
                Some(s.memory),
            ),
            of(
                '\u{E7F4}',
                "Graphics",
                "Desktop performance",
                &p.graphics,
                s.graphics,
            ),
            of(
                '\u{E7FC}',
                "Gaming graphics",
                "3D business and gaming graphics performance",
                &p.graphics,
                s.gaming,
            ),
            of(
                '\u{EDA2}',
                "Primary hard disk",
                "Disk data transfer rate",
                &p.disk,
                Some(s.disk),
            ),
        ];
        let when = r
            .when
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .and_then(|d| clock::from_file_time((d.as_secs() + 11_644_473_600) * 10_000_000))
            .map(|t| String::from_utf16_lossy(&t.date_short()));
        let mut about = String::from("Scores go from 1.0 to 9.9.");
        if let Some(w) = when {
            about.push_str(&format!(" These are of {w}."));
        }
        if r.ours {
            about.push_str(
                " We measured them ourselves: they don't compare with Windows' scores, and \
                 graphics are not among them.",
            );
        }
        Some(Group::new("Scores", rows).about(about))
    }
}

impl Source for RatingPage {
    fn woke(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Rated(r) => {
                    self.read = true;
                    self.rating = r.or(self.rating.take());
                }
                Msg::Parts(p) => self.parts = Some(p),
                Msg::Doing(t) if !t.is_empty() => {
                    self.doing = Some(match self.started {
                        Some(s) => format!("{t} \u{B7} {} s", s.elapsed().as_secs()),
                        None => t,
                    });
                }
                Msg::Doing(_) => {}
                Msg::Done(n) => {
                    (self.doing, self.started) = (None, None);
                    note = n;
                }
            }
        }
        note
    }

    fn busy(&self) -> bool {
        self.doing.is_some()
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut v = vec![self.top()];
        v.extend(self.scores());
        let row = |g, t: &str, s: &str, id| Row::new(g, t, s).with(vec![button("Open", id)]);
        v.push(Group::new(
            "Making it faster",
            vec![
                row('\u{E90F}', "Slow PC", "What uses the most right now", SLOW),
                row('\u{EDA2}', "Storage", "Free up space", STORAGE),
                row('\u{E7F8}', "System", "What is in this PC", SYSTEM),
            ],
        ));
        v
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            RATE if self.doing.is_none() => self.rate(),
            OURS if self.doing.is_none() => self.measure(),
            STOP => self.stop.store(true, Ordering::Relaxed),
            SYSTEM => crate::go(win, SEC_SYSTEM),
            STORAGE => crate::go(win, SEC_STORAGE),
            SLOW => crate::go(win, SEC_TROUBLE),
            _ => {}
        }
        None
    }
}

/// This page's part of [`job::command`].
pub fn job(what: &str, args: &[&str], t: &mut Teller) -> Option<u32> {
    if (what, args) != ("rate", &[]) {
        return None;
    }
    let stopped = |t: &Teller| !t.stopped();
    // "-restart": also when nothing changed.
    let r = job::tool(WINSAT, "formal -restart", |l| {
        if let Some(l) = l {
            t.tell(l);
        }
        stopped(t)
    });
    Some(match r {
        Ok(Some(0)) => 0,
        Ok(Some(_)) => job::FAILED,
        Ok(None) => job::STOPPED,
        Err(_) => job::FAILED,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_base_score_is_the_lowest() {
        let mut s = Scores {
            processor: 9.4,
            memory: 9.2,
            graphics: None,
            gaming: None,
            disk: 9.7,
        };
        assert_eq!(s.base(), 9.2);
        s.gaming = Some(5.9);
        assert_eq!(s.base(), 5.9);
    }

    #[test]
    fn scores_are_in_range() {
        assert_eq!(score(0.0, 10.0, 1000.0), 1.0);
        assert_eq!(score(10.0, 10.0, 1000.0), 1.0);
        assert_eq!(score(100.0, 10.0, 1000.0), 5.5); // halfway, in doublings
        assert_eq!(score(1e9, 10.0, 1000.0), 9.9);
    }

    #[test]
    fn measures_memory() {
        assert!(measure_memory() > 0.0);
    }
}
