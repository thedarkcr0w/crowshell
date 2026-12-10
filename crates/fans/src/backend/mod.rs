//! What reads fans and sets them.
//!
//! - [`nvidia`]: the graphics card's own fans, through NVIDIA's driver.
//! - [`ite`]: case and processor fans on Gigabyte's boards, through the board's firmware, or
//!   through PawnIO, when the user has installed that driver.
//! - [`monitor`]: the same and more through LibreHardwareMonitor, when it runs with its web
//!   server on.
//! - [`shared`]: what HWiNFO and others publish; only read.

pub mod ite;
pub mod monitor;
pub mod nvidia;
pub mod shared;

use crate::{Fan, Need, Reading};

/// What has to be read to keep the fans: which of them are kept, and the temperatures that
/// curves follow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub fans: Vec<String>,
    pub temps: Vec<String>,
}

impl Wanted {
    pub fn fan(&self, id: &str) -> bool {
        self.fans.iter().any(|f| f == id)
    }

    pub fn temp(&self, id: &str) -> bool {
        self.temps.iter().any(|t| t == id)
    }
}

pub type Result<T> = std::result::Result<T, String>;

/// One way to fans. Everything may take a while: worker threads only.
pub trait Backend {
    /// The fans it has; always the same ones.
    fn fans(&self) -> &[Fan];
    fn read(&mut self) -> Result<Reading>;
    /// Reads what is wanted, for the keeper, who does it all day: whether the fans are still
    /// set by hand (now and then), and temperatures (those that have a limit always). What
    /// else there is may be left out where it costs something.
    fn read_wanted(&mut self, _: &Wanted) -> Result<Reading> {
        self.read()
    }
    /// Has fan `i` run at `percent`; the caller keeps to its floor.
    fn set(&mut self, i: usize, percent: u8) -> Result<()>;
    /// Gives fan `i` back to the BIOS or driver.
    fn give_back(&mut self, i: usize) -> Result<()>;
    /// What fan `i` does now, to be put back later: a line of text.
    fn before(&mut self, _i: usize) -> Result<String> {
        Ok(String::new())
    }
    /// Another process set fan `i`, and noted this before.
    fn adopt(&mut self, _i: usize, _before: &str) {}
}

/// Everything that was found.
#[derive(Default)]
pub struct Found {
    pub backends: Vec<Box<dyn Backend>>,
    pub needs: Vec<Need>,
    /// The board's firmware gives its fans: nothing has to be installed for them.
    pub firmware: bool,
}

/// The graphics cards', which nothing else has to be asked for.
pub fn graphics() -> Vec<Box<dyn Backend>> {
    nvidia::Nvidia::open()
        .map(|n| Box::new(n) as Box<dyn Backend>)
        .into_iter()
        .collect()
}

/// Looks for fans: reads only, sets nothing. Takes up to a few seconds. Those on the board are
/// reached through its firmware, or, if not and `with_board`, with what the user installed
/// for them ([`crate::Config::board`]).
pub fn find(with_board: bool) -> Found {
    let mut f = Found {
        backends: graphics(),
        ..Found::default()
    };
    let has_nvidia = !f.backends.is_empty();
    let chips = ite::firmware();
    let mut board = !chips.is_empty();
    f.firmware = board;
    f.backends.extend(chips);
    let monitor = match with_board && !board {
        true => monitor::Monitor::open(has_nvidia),
        false => Ok(None),
    };
    match monitor {
        Ok(Some(m)) => {
            board = m.fans().iter().any(|f| f.id.starts_with("lhm-lpc"));
            f.backends.push(Box::new(m));
        }
        Ok(None) => {}
        Err(need) => f.needs.push(need),
    }
    if with_board && !board {
        match ite::open() {
            Ok(chips) => {
                board = !chips.is_empty();
                f.backends.extend(chips);
            }
            Err(need) => f.needs.push(need),
        }
    }
    // Temperatures in any case; fans only where nothing better reads them.
    if let Some(s) = shared::Shared::open(!board, !has_nvidia) {
        f.backends.push(Box::new(s));
    }
    f
}

/// Only what is on the board, which is what other programs' sensors don't already show.
pub fn board() -> Vec<Box<dyn Backend>> {
    let mut out: Vec<Box<dyn Backend>> = Vec::new();
    out.extend(ite::firmware());
    if !out.is_empty() || !crate::Config::load().board {
        return out;
    }
    if let Ok(Some(m)) = monitor::Monitor::open(true)
        && !m.fans().is_empty()
    {
        out.push(Box::new(m));
    } else if let Ok(chips) = ite::open() {
        out.extend(chips);
    }
    out
}

/// The limit of a temperature that is called this; only of those whose meaning is sure.
pub(crate) fn limit_of(name: &str) -> Option<f32> {
    let n = name.to_lowercase();
    if ["limit", "distance", "warning", "critical", "max"]
        .iter()
        .any(|w| n.contains(w))
    {
        return None;
    }
    let gpu = n.contains("gpu");
    if n.contains("hot spot") || n.contains("hotspot") {
        Some(105.0)
    } else if gpu && (n.contains("memory") || n.contains("junction")) {
        Some(106.0)
    } else if gpu {
        Some(90.0)
    } else if n.starts_with("cpu") && !n.contains("socket") || n.contains("tctl") {
        Some(94.0)
    } else if n.contains("vrm") {
        Some(110.0)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits() {
        assert_eq!(limit_of("CPU (Tctl/Tdie)"), Some(94.0));
        assert_eq!(limit_of("GPU Temperature"), Some(90.0));
        assert_eq!(limit_of("GPU Hot Spot Temperature"), Some(105.0));
        assert_eq!(limit_of("GPU Memory Junction Temperature"), Some(106.0));
        assert_eq!(limit_of("VRM MOS"), Some(110.0));
        for none in ["GPU Thermal Limit", "System 1", "Distance to TjMAX", "PCH"] {
            assert_eq!(limit_of(none), None, "{none}");
        }
    }

    /// Looks at this PC's fans; sets nothing.
    #[test]
    #[ignore = "reads this PC's hardware"]
    fn reads_this_pc() {
        let _com = crow_win32::com::init_mta();
        let f = find(true);
        for n in &f.needs {
            eprintln!("{n:?}");
        }
        for mut b in f.backends {
            let r = b.read();
            for (i, fan) in b.fans().iter().enumerate() {
                let now = r.as_ref().ok().and_then(|r| r.fans.get(i));
                eprintln!("{fan:?}\n    {now:?}");
            }
            match r {
                Ok(r) => r.temps.iter().for_each(|t| eprintln!("{t:?}")),
                Err(e) => eprintln!("{e}"),
            }
        }
    }
}
