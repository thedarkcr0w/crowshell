//! What this PC has for running a language model. Reading it takes a moment: worker threads
//! only.

use crow_win32::{hw, procs, sysinfo};

/// Vendors of graphics cards (PCI).
pub const NVIDIA: u32 = 0x10DE;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub vendor: u32,
    /// Memory of its own, bytes.
    pub vram: u64,
    /// The driver's version, when it is NVIDIA's.
    pub driver: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hardware {
    /// The card with the most memory of its own; graphics in the processor don't count.
    pub gpu: Option<Gpu>,
    pub cpu: String,
    pub cores: u32,
    /// Bytes.
    pub ram: u64,
}

/// Less is graphics in a processor.
const LEAST_VRAM: u64 = 1_900_000_000;

impl Hardware {
    pub fn read() -> Self {
        let best = sysinfo::gpus()
            .into_iter()
            .filter(|g| g.vram >= LEAST_VRAM)
            .max_by_key(|g| g.vram);
        let gpu = best.map(|g| {
            let driver = (g.vendor == NVIDIA)
                .then(hw::gpu::Nvml::open)
                .flatten()
                .and_then(|n| n.cards().find_map(|c| c.driver.clone()))
                .and_then(|d| d.parse().ok());
            Gpu {
                name: g.name,
                vendor: g.vendor,
                vram: g.vram,
                driver,
            }
        });
        let cpu = sysinfo::cpu();
        Self {
            gpu,
            cpu: cpu.name,
            cores: cpu.cores,
            ram: procs::memory().map_or(0, |m| m.total),
        }
    }

    /// "RTX 4090 with 24 GB".
    pub fn graphics_text(&self) -> String {
        match &self.gpu {
            Some(g) => format!("{} with {} GB", short(&g.name), gib(g.vram)),
            None => "No graphics card of its own".into(),
        }
    }

    /// "RTX 4090 with 24 GB, 32 GB of memory, Ryzen 7 9800X3D".
    pub fn text(&self) -> String {
        format!(
            "{}, {} GB of memory, {}",
            self.graphics_text(),
            gib(self.ram),
            short(&self.cpu)
        )
    }

    /// What it is good for, in a few words.
    pub fn verdict(&self) -> &'static str {
        match self.gpu.as_ref().map_or(0, |g| gib(g.vram)) {
            20.. => "Runs large models fast",
            11.. => "Runs medium models fast",
            7.. => "Runs good small models fast",
            4.. => "Runs small models fast",
            _ => match gib(self.ram) {
                15.. => "Runs small models, at reading speed",
                7.. => "Runs very small models",
                _ => "Too small for a model of its own: ask one on another PC",
            },
        }
    }
}

/// Whole GiB, as they are sold: what is set aside doesn't count.
pub fn gib(bytes: u64) -> u64 {
    let g = bytes as f64 / f64::from(1 << 30);
    // Windows keeps some of the memory to itself: 31.2 are 32.
    let near = [
        4.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 24.0, 32.0, 48.0, 64.0, 96.0, 128.0,
    ]
    .into_iter()
    .find(|n| g <= *n && g > n * 0.93);
    near.unwrap_or(g).round() as u64
}

/// A name without the maker's decoration.
fn short(name: &str) -> String {
    let mut s = name
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("NVIDIA GeForce ", "")
        .replace("NVIDIA ", "")
        .replace("AMD ", "")
        .replace("Intel ", "");
    if let Some(i) = s.find('@') {
        s.truncate(i);
    }
    let drop = |w: &&str| !matches!(*w, "Processor" | "CPU") && !w.ends_with("-Core");
    s.split_whitespace()
        .filter(drop)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_words() {
        let h = Hardware {
            gpu: Some(Gpu {
                name: "NVIDIA GeForce RTX 4090".into(),
                vendor: NVIDIA,
                vram: 25_757_220_864,
                driver: Some(610.62),
            }),
            cpu: "AMD Ryzen 7 9800X3D 8-Core Processor".into(),
            cores: 8,
            ram: 33_400_000_000,
        };
        assert_eq!(
            h.text(),
            "RTX 4090 with 24 GB, 32 GB of memory, Ryzen 7 9800X3D"
        );
        assert_eq!(h.verdict(), "Runs large models fast");
        let i = "Intel(R) Core(TM) i5-8250U CPU @ 1.60GHz";
        assert_eq!(short(i), "Core i5-8250U");
        assert!(Hardware::default().verdict().starts_with("Too small"));
        assert_eq!(gib(16_900_000_000), 16);
        assert_eq!(gib(2 << 30), 2);
    }
}
