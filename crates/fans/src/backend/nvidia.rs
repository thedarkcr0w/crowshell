//! The fans of NVIDIA's graphics cards, through the driver's management library (NVML). What
//! is set stays until it is given back or the driver loads again, so giving back matters.
//!
//! <https://docs.nvidia.com/deploy/nvml-api/api/group__nvmlDeviceCommands.html>

use crow_win32::hw::gpu::Nvml;

use super::{Backend, Result};
use crate::{Can, FLOOR, Fan, Now, Reading, Temp, plausible};

const VIA: &str = "NVIDIA's driver";

pub struct Nvidia {
    nvml: Nvml,
    fans: Vec<Fan>,
    /// Card and fan of each of `fans`.
    places: Vec<(usize, u32)>,
    names: Vec<String>,
}

/// "NVIDIA GeForce RTX 4090" in short.
fn short(name: &str) -> String {
    name.replace("NVIDIA ", "").replace("GeForce ", "")
}

/// The slowest a card's fans are set to, and whether they may stand still, from the range
/// the driver allows.
fn floor(range: Option<(u32, u32)>) -> (u8, bool) {
    match range {
        Some((low, _)) => (
            u8::try_from(low.min(100)).unwrap_or(100).max(FLOOR),
            low == 0,
        ),
        None => (30, false),
    }
}

impl Nvidia {
    pub fn open() -> Option<Self> {
        let nvml = Nvml::open()?;
        let names: Vec<String> = nvml.cards().map(|c| short(&c.name)).collect();
        let can = match (nvml.sets_fans(), crow_win32::elevation::elevated()) {
            (false, _) => Can::No("This graphics driver doesn't let programs set fans".into()),
            (_, false) => Can::Admin,
            _ => Can::Yes,
        };
        let (mut fans, mut places) = (Vec::new(), Vec::new());
        for (i, card) in names.iter().enumerate() {
            let n = nvml.cooling(i).map_or(0, |c| c.fans.len());
            let (floor, may_stop) = floor(nvml.fan_range(i));
            for k in 0..n {
                let name = match n {
                    1 => format!("{card} fan"),
                    _ => format!("{card} fan {}", k + 1),
                };
                fans.push(Fan {
                    id: format!("gpu{i}-fan{k}"),
                    name,
                    via: VIA,
                    can: can.clone(),
                    floor,
                    may_stop,
                });
                places.push((i, k as u32));
            }
        }
        (!names.is_empty()).then_some(Self {
            nvml,
            fans,
            places,
            names,
        })
    }
}

impl Backend for Nvidia {
    fn fans(&self) -> &[Fan] {
        &self.fans
    }

    fn read(&mut self) -> Result<Reading> {
        let mut out = Reading::default();
        let several = self.names.len() > 1;
        for (i, card) in self.names.iter().enumerate() {
            let c = self.nvml.cooling(i).unwrap_or_default();
            let mut temp = |what: &str, name: &str, v: Option<u32>, limit| {
                out.temps.push(Temp {
                    id: format!("gpu{i}-{what}"),
                    name: match several {
                        true => format!("{card} {name}"),
                        false => format!("Graphics card {name}"),
                    },
                    value: v.and_then(|v| plausible(v as f32)),
                    limit: Some(limit),
                });
            };
            temp("core", "core", c.core_c, 90.0);
            if c.memory_c.is_some() {
                temp("memory", "memory", c.memory_c, 106.0);
            }
            let here = self.places.iter().filter(|p| p.0 == i);
            for (_, k) in here {
                let f = c.fans.get(*k as usize).copied().unwrap_or_default();
                out.fans.push(Now {
                    rpm: f.rpm,
                    percent: f.percent.map(|p| p.min(255) as u8),
                    manual: f.manual,
                });
            }
        }
        let silent = out.temps.iter().all(|t| t.value.is_none());
        match silent {
            true => Err("the graphics card doesn't answer".into()),
            false => Ok(out),
        }
    }

    fn set(&mut self, i: usize, percent: u8) -> Result<()> {
        let &(card, fan) = self.places.get(i).ok_or("no such fan")?;
        Ok(self.nvml.set_fan(card, fan, u32::from(percent))?)
    }

    fn give_back(&mut self, i: usize) -> Result<()> {
        let &(card, fan) = self.places.get(i).ok_or("no such fan")?;
        Ok(self.nvml.automatic_fan(card, fan)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floors_from_the_driver() {
        assert_eq!(floor(Some((30, 100))), (30, false));
        assert_eq!(floor(Some((0, 100))), (FLOOR, true));
        assert_eq!(floor(Some((10, 100))), (FLOOR, false));
        assert_eq!(floor(None), (30, false));
        assert_eq!(short("NVIDIA GeForce RTX 4090"), "RTX 4090");
    }
}
