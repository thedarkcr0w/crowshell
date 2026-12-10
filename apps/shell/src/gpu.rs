//! The graphics card's readings: the temperature on the dock's PC card, and everything the
//! system monitor shows.
//!
//! The temperature comes from Windows ([`Thermometer`]), which costs nothing. The rest needs
//! NVIDIA's NVML, which takes 19 MB in the process that loads it and stays there for good. So
//! while the system monitor is open, the dock starts itself as `crowshell --gpu-sensors`, which
//! answers each line it is sent with one of readings ([`Sensors`]) and ends with the panel.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use crow_win32::Win;
use crow_win32::gputemp::Thermometer;
use crow_win32::nvidia::{Nvml, Sensors};

pub const HELPER: &str = "--gpu-sensors";
/// `CREATE_NO_WINDOW`: no console of its own (debug builds are console programs).
const NO_WINDOW: u32 = 0x0800_0000;
/// NVIDIA's PCI vendor id.
const NVIDIA: u32 = 0x10DE;

/// The first NVIDIA card, or whatever card there is.
pub struct Gpu {
    pub name: String,
    thermometer: Option<Thermometer>,
    /// Only where Windows does not know the temperature (old drivers).
    nvml: Option<Nvml>,
}

impl Gpu {
    /// `cards` are the PC's ([`crow_win32::sysinfo::gpus`]).
    pub fn open(cards: Vec<crow_win32::sysinfo::Gpu>) -> Self {
        let nvidia = cards.iter().find(|g| g.vendor == NVIDIA);
        let thermometer = nvidia.and_then(|g| Thermometer::open(g.luid));
        let nvml = match thermometer {
            Some(_) => None,
            None => Nvml::open(),
        };
        let name = match (&nvml, nvidia.or(cards.first())) {
            (Some(n), _) => n.name.clone(),
            (None, Some(g)) => g.name.clone(),
            (None, None) => String::new(),
        };
        Self {
            name,
            thermometer,
            nvml,
        }
    }

    pub fn celsius(&self) -> Option<f32> {
        match &self.nvml {
            Some(n) => n.sample().temp_c.map(|t| t as f32),
            None => self.thermometer.as_ref()?.celsius(),
        }
    }

    /// Turns of its fan in a minute, where Windows knows them.
    pub fn fan(&self) -> Option<u32> {
        self.thermometer.as_ref()?.fan()
    }

    /// All readings, if they are at hand in this process.
    pub fn sensors(&self) -> Option<Sensors> {
        self.nvml.as_ref().map(Nvml::sample)
    }

    /// Starts reading everything in a helper process; `msg` is posted to `win` with each
    /// reading, the first one right away. `None` where there is nothing to read.
    pub fn watch(&self, win: Win, msg: u32) -> Option<Watch> {
        self.thermometer.as_ref()?;
        Watch::start(win, msg)
    }
}

/// A running helper. It ends when this is dropped.
pub struct Watch {
    ask: Sender<()>,
    latest: Arc<Mutex<Option<Sensors>>>,
    running: Arc<AtomicBool>,
}

impl Watch {
    fn start(win: Win, msg: u32) -> Option<Self> {
        let (ask, asked) = channel();
        let latest: Arc<Mutex<Option<Sensors>>> = Default::default();
        let running = Arc::new(AtomicBool::new(true));
        let (l, r) = (latest.clone(), running.clone());
        std::thread::Builder::new()
            .name("gpu-sensors".into())
            .spawn(move || {
                let result = talk(&asked, |s| {
                    if let Ok(mut latest) = l.lock() {
                        *latest = Some(s);
                    }
                    win.post(msg, 0, 0);
                });
                r.store(false, Ordering::Relaxed);
                if let Err(e) = result {
                    // Whoever waits for an answer hears that none will come.
                    eprintln!("GPU sensors: {e}");
                    if let Ok(mut latest) = l.lock() {
                        *latest = None;
                    }
                    win.post(msg, 0, 0);
                }
            })
            .inspect_err(|e| eprintln!("GPU sensors: {e}"))
            .ok()?;
        Some(Self {
            ask,
            latest,
            running,
        })
    }

    /// Asks for a reading. False when the helper is gone.
    pub fn ask(&self) -> bool {
        self.running.load(Ordering::Relaxed) && self.ask.send(()).is_ok()
    }

    /// The last reading; `None` before the first one and when there is nothing to read.
    pub fn latest(&self) -> Option<Sensors> {
        self.latest.lock().ok().and_then(|l| *l)
    }
}

/// Runs the helper, asking it for a reading whenever `asked` says so, until `asked` closes.
fn talk(asked: &Receiver<()>, mut each: impl FnMut(Sensors)) -> std::io::Result<()> {
    let mut helper = Command::new(std::env::current_exe()?)
        .arg(HELPER)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .creation_flags(NO_WINDOW)
        .spawn()?;
    let (Some(mut to), Some(from)) = (helper.stdin.take(), helper.stdout.take()) else {
        return Ok(());
    };
    let mut lines = BufReader::new(from).lines();
    let r = loop {
        match lines.next() {
            Some(Ok(line)) => each(parse(&line)),
            Some(Err(e)) => break Err(e),
            None => break Err(std::io::ErrorKind::UnexpectedEof.into()),
        }
        if asked.recv().is_err() {
            break Ok(()); // the panel closed
        }
        // However often it was asked meanwhile, one answer will do.
        while asked.try_recv().is_ok() {}
        if let Err(e) = to.write_all(b"\n") {
            break Err(e);
        }
    };
    drop(to); // its signal to end
    helper.wait()?;
    r
}

/// `--gpu-sensors`: writes a line of readings, and another for each line read.
pub fn helper() -> i32 {
    let Some(nvml) = Nvml::open() else { return 1 };
    let mut out = std::io::stdout().lock();
    let mut asked = std::io::stdin().lock().lines();
    loop {
        let sent = writeln!(out, "{}", line(&nvml.sample())).and_then(|()| out.flush());
        if sent.is_err() || !matches!(asked.next(), Some(Ok(_))) {
            return 0;
        }
    }
}

/// One reading as a line: the fields in order, `-` for those the card does not report.
fn line(s: &Sensors) -> String {
    fn field(v: Option<impl ToString>) -> String {
        v.map_or_else(|| "-".into(), |v| v.to_string())
    }
    [
        field(s.temp_c),
        field(s.power_w),
        field(s.power_limit_w),
        field(s.fan_pct),
        field(s.core_mhz),
        field(s.mem_mhz),
        field(s.load_pct),
        field(s.memory.map(|m| m.0)),
        field(s.memory.map(|m| m.1)),
    ]
    .join(" ")
}

fn parse(line: &str) -> Sensors {
    let mut fields = line.split_whitespace();
    let mut next = || fields.next().unwrap_or("-");
    fn of<T: std::str::FromStr>(field: &str) -> Option<T> {
        field.parse().ok()
    }
    Sensors {
        temp_c: of(next()),
        power_w: of(next()),
        power_limit_w: of(next()),
        fan_pct: of(next()),
        core_mhz: of(next()),
        mem_mhz: of(next()),
        load_pct: of(next()),
        memory: of(next()).zip(of(next())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_survive_the_pipe() {
        let s = Sensors {
            temp_c: Some(47),
            power_w: Some(61.25),
            power_limit_w: None,
            fan_pct: Some(0),
            core_mhz: Some(2520),
            mem_mhz: None,
            load_pct: Some(100),
            memory: Some((3_221_225_472, 25_757_220_864)),
        };
        assert_eq!(format!("{:?}", parse(&line(&s))), format!("{s:?}"));
        let none = Sensors::default();
        assert_eq!(format!("{:?}", parse(&line(&none))), format!("{none:?}"));
        assert_eq!(format!("{:?}", parse("")), format!("{none:?}"));
    }
}
