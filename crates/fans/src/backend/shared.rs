//! Fans and temperatures another program has read and shows to others (HWiNFO with "Shared
//! Memory Support" on, MSI Afterburner, Core Temp, AIDA64). Only read: none of them lets
//! others set a fan.

use crow_win32::hw::shared::{self, Reading as Item};

use super::{Backend, Result, limit_of};
use crate::{Can, FLOOR, Fan, Now, Reading, Temp, plausible, slug};

pub struct Shared {
    fans: Vec<Fan>,
    /// Which fans and temperatures are left out, as something else reads them.
    board: bool,
    gpu: bool,
}

/// What something is called in the settings file.
fn id(r: &Item) -> String {
    format!(
        "{}-{}",
        slug(r.source),
        slug(&format!("{} {}", r.device, r.name))
    )
}

fn of_gpu(r: &Item) -> bool {
    let has = |s: &str| s.to_lowercase().contains("gpu");
    has(&r.device) || has(&r.name)
}

fn rpm(r: &Item) -> bool {
    // A fan's own figure, not a drive's or a limit.
    r.unit.eq_ignore_ascii_case("rpm")
}

impl Shared {
    /// With fans of the board, of the graphics card; `None` when nothing is published.
    pub fn open(board: bool, gpu: bool) -> Option<Self> {
        let all = shared::read_all();
        if all.is_empty() {
            return None;
        }
        let mut s = Self {
            fans: Vec::new(),
            board,
            gpu,
        };
        s.fans = s.list(&all);
        Some(s)
    }

    fn wants(&self, r: &Item) -> bool {
        rpm(r) && if of_gpu(r) { self.gpu } else { self.board }
    }

    fn list(&self, all: &[Item]) -> Vec<Fan> {
        let mut out: Vec<Fan> = Vec::new();
        for r in all.iter().filter(|r| self.wants(r)) {
            let id = id(r);
            if out.iter().any(|f| f.id == id) {
                continue;
            }
            out.push(Fan {
                id,
                name: r.name.clone(),
                via: r.source,
                can: Can::No(format!("{} only shows it", r.source)),
                floor: FLOOR,
                may_stop: false,
            });
        }
        out
    }

    fn reading(&self, all: &[Item]) -> Reading {
        let fans = self
            .fans
            .iter()
            .map(|f| Now {
                rpm: all
                    .iter()
                    .find(|r| rpm(r) && id(r) == f.id)
                    .filter(|r| (0.0..100_000.0).contains(&r.value))
                    .map(|r| r.value.round() as u32),
                ..Now::default()
            })
            .collect();
        let mut temps: Vec<Temp> = Vec::new();
        for r in all.iter().filter(|r| r.unit.ends_with('C')) {
            let id = id(r);
            if temps.iter().any(|t| t.id == id) {
                continue;
            }
            let of = if of_gpu(r) { "GPU " } else { "" };
            temps.push(Temp {
                id,
                name: format!("{} ({})", r.name, r.source),
                value: plausible(r.value as f32),
                // A graphics card's "Hot Spot" or "Memory" has its device's name only.
                limit: limit_of(&r.name).or_else(|| limit_of(&format!("{of}{}", r.name))),
            });
        }
        Reading { fans, temps }
    }
}

impl Backend for Shared {
    fn fans(&self) -> &[Fan] {
        &self.fans
    }

    fn read(&mut self) -> Result<Reading> {
        let all = shared::read_all();
        match all.is_empty() {
            true => Err("the program that read it is not running".into()),
            false => Ok(self.reading(&all)),
        }
    }

    fn set(&mut self, _: usize, _: u8) -> Result<()> {
        Err("it can only be read".into())
    }

    fn give_back(&mut self, _: usize) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(device: &str, name: &str, unit: &str, value: f64) -> Item {
        Item {
            source: "HWiNFO",
            device: device.into(),
            name: name.into(),
            unit: unit.into(),
            value,
        }
    }

    #[test]
    fn reads_whats_published() {
        let all = [
            item(
                "GIGABYTE X870E AORUS PRO ICE (ITE IT8696E)",
                "CPU",
                "RPM",
                1012.4,
            ),
            item(
                "GIGABYTE X870E AORUS PRO ICE (ITE IT8696E)",
                "System 1",
                "RPM",
                0.0,
            ),
            item(
                "GPU [#0]: NVIDIA GeForce RTX 4090",
                "GPU Fan1",
                "RPM",
                900.0,
            ),
            item(
                "CPU [#0]: AMD Ryzen 7 9800X3D",
                "CPU (Tctl/Tdie)",
                "\u{B0}C",
                61.5,
            ),
            item(
                "GPU [#0]: NVIDIA GeForce RTX 4090",
                "GPU Thermal Limit",
                "\u{B0}C",
                83.0,
            ),
            item("Board", "PCH", "\u{B0}C", 255.0),
            item(
                "CPU [#0]: AMD Ryzen 7 9800X3D",
                "CPU Package Power",
                "W",
                60.0,
            ),
        ];
        let mut s = Shared {
            fans: Vec::new(),
            board: true,
            gpu: false,
        };
        s.fans = s.list(&all);
        let names: Vec<&str> = s.fans.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["CPU", "System 1"]);
        assert!(matches!(s.fans[0].can, Can::No(_)));
        let r = s.reading(&all);
        assert_eq!((r.fans[0].rpm, r.fans[1].rpm), (Some(1012), Some(0)));
        assert_eq!(r.temps.len(), 3);
        assert_eq!(
            (r.temps[0].value, r.temps[0].limit),
            (Some(61.5), Some(94.0))
        );
        assert_eq!(r.temps[1].limit, None, "a limit, not a temperature");
        assert_eq!(r.temps[2].value, None);
        // A fan the program no longer tells about.
        assert_eq!(s.reading(&all[1..]).fans[0].rpm, None);
    }
}
