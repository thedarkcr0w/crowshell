//! The models we know, and which of them suits a PC.
//!
//! To bring the list up to date: change the table [`MODELS`] (names, sizes and SHA-256 of the
//! files as <https://huggingface.co/api/models/OWNER/NAME?blobs=true> gives them, at the
//! commit it calls `sha`) and [`ENGINE`] (a release of
//! <https://github.com/ggml-org/llama.cpp/releases>, with the `digest` of its files). Only
//! models that are good at calling tools, with a licence that lets anybody use them.
//!
//! As of December 2026.

use crate::hardware::{Hardware, NVIDIA};

/// A file to download.
#[derive(Clone, Copy, Debug)]
pub struct File {
    /// Its path in the repository or release.
    pub path: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

impl File {
    /// What it is called on this PC.
    pub fn name(&self) -> &'static str {
        self.path.rsplit('/').next().unwrap_or(self.path)
    }
}

#[derive(Debug)]
pub struct Model {
    pub id: &'static str,
    /// What it is called here.
    pub name: &'static str,
    pub maker: &'static str,
    /// What it is, in a line for people.
    pub about: &'static str,
    pub repo: &'static str,
    pub commit: &'static str,
    pub files: &'static [File],
    pub licence: &'static str,
    /// What of it has to be in memory, GB.
    pub memory: f32,
    /// What of it is read for each word, GB: less than `memory` when it is made of experts.
    pub active: f32,
    /// What it remembers of a conversation, MB for each thousand tokens.
    pub talk: f32,
    /// How good it is at helping, from 1 to 10.
    pub good: f32,
    /// Too young, or too large a download, to be recommended by itself.
    pub aside: bool,
}

impl Model {
    /// All of its download.
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    pub fn url(&self, f: &File) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo, self.commit, f.path
        )
    }
}

/// From small to large.
pub static MODELS: &[Model] = &[
    Model {
        id: "qwen3.5-2b",
        name: "Qwen 3.5 mini",
        maker: "Alibaba",
        about: "For small laptops: simple questions, not much patience",
        repo: "unsloth/Qwen3.5-2B-GGUF",
        commit: "f6d5376be1edb4d416d56da11e5397a961aca8ae",
        files: &[File {
            path: "Qwen3.5-2B-Q4_K_M.gguf",
            size: 1_280_835_840,
            sha256: "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223",
        }],
        licence: "Apache 2.0",
        memory: 1.3,
        active: 1.3,
        talk: 20.0,
        good: 2.0,
        aside: false,
    },
    Model {
        id: "llama3.2-3b",
        name: "Llama 3.2 small",
        maker: "Meta",
        about: "The Llama for small PCs. From 2024: newer models know more",
        repo: "bartowski/Llama-3.2-3B-Instruct-GGUF",
        commit: "5ab33fa94d1d04e903623ae72c95d1696f09f9e8",
        files: &[File {
            path: "Llama-3.2-3B-Instruct-Q4_K_M.gguf",
            size: 2_019_377_696,
            sha256: "6c1a2b41161032677be168d354123594c0e6e67d2b9227c84f296ad037c728ff",
        }],
        licence: "Llama 3.2 licence",
        memory: 2.0,
        active: 2.0,
        talk: 115.0,
        good: 1.5,
        aside: true,
    },
    Model {
        id: "qwen3.5-4b",
        name: "Qwen 3.5 small",
        maker: "Alibaba",
        about: "Quick, and good enough for everyday questions",
        repo: "unsloth/Qwen3.5-4B-GGUF",
        commit: "e87f176479d0855a907a41277aca2f8ee7a09523",
        files: &[File {
            path: "Qwen3.5-4B-UD-Q4_K_XL.gguf",
            size: 2_912_109_728,
            sha256: "b252c5610a42ca82d20fe2a12813e9d069eed89292907e26c783eeb0bc961bc7",
        }],
        licence: "Apache 2.0",
        memory: 2.9,
        active: 2.9,
        talk: 33.0,
        good: 4.0,
        aside: false,
    },
    Model {
        id: "llama3.1-8b",
        name: "Llama 3.1",
        maker: "Meta",
        about: "The best known Llama. From 2024: newer models know more",
        repo: "bartowski/Meta-Llama-3.1-8B-Instruct-GGUF",
        commit: "bf5b95e96dac0462e2a09145ec66cae9a3f12067",
        files: &[File {
            path: "Meta-Llama-3.1-8B-Instruct-Q4_K_M.gguf",
            size: 4_920_739_232,
            sha256: "7b064f5842bf9532c91456deda288a1b672397a54fa729aa665952863033557c",
        }],
        licence: "Llama 3.1 licence",
        memory: 4.9,
        active: 4.9,
        talk: 131.0,
        good: 3.0,
        aside: true,
    },
    Model {
        id: "qwen3.5-9b",
        name: "Qwen 3.5 medium",
        maker: "Alibaba",
        about: "Sensible answers, and still quick",
        repo: "unsloth/Qwen3.5-9B-GGUF",
        commit: "3885219b6810b007914f3a7950a8d1b469d598a5",
        files: &[File {
            path: "Qwen3.5-9B-UD-Q4_K_XL.gguf",
            size: 5_966_095_584,
            sha256: "6f5d30666c2d8ae16a306e616d95341dcf3cc46810df84d7e6f5a7d1e4c1b293",
        }],
        licence: "Apache 2.0",
        memory: 6.0,
        active: 6.0,
        talk: 35.0,
        good: 6.0,
        aside: false,
    },
    Model {
        id: "gemma4-12b",
        name: "Gemma 4 medium",
        maker: "Google",
        about: "Clear, friendly explanations in many languages",
        repo: "unsloth/gemma-4-12b-it-GGUF",
        commit: "fc034cfff751157913579611efad8462ac1be606",
        files: &[File {
            path: "gemma-4-12b-it-UD-Q4_K_XL.gguf",
            size: 7_366_423_360,
            sha256: "90fd944d227e9d9b68e7e2c7d5b57b79d4c66ed521b0919fbbd932cf834f6f8e",
        }],
        licence: "Apache 2.0",
        memory: 7.4,
        active: 7.4,
        talk: 60.0,
        good: 7.0,
        aside: false,
    },
    Model {
        id: "muse-glimmer-30b",
        name: "Muse Glimmer",
        maker: "Meta",
        about: "The successor to Llama",
        repo: "unsloth/Muse-Glimmer-30B-GGUF",
        commit: "faa5b025c584459c13febfa5c59883516710ae39",
        files: &[File {
            path: "Muse-Glimmer-30B-UD-Q4_K_XL.gguf",
            size: 15_878_222_368,
            sha256: "82bece304887a313ece08400bc030f6066c7bff5b906b0cd40308ec8a409fd38",
        }],
        licence: "Apache 2.0",
        memory: 15.9,
        active: 15.9,
        talk: 80.0,
        good: 7.5,
        aside: true,
    },
    Model {
        id: "gemma4-26b",
        name: "Gemma 4 large",
        maker: "Google",
        about: "Made of experts: quick for its size, even partly without a graphics card",
        repo: "unsloth/gemma-4-26B-A4B-it-GGUF",
        commit: "c099eb48e663fd284577b04978a94ffccb261841",
        files: &[File {
            path: "gemma-4-26B-A4B-it-UD-Q4_K_M.gguf",
            size: 16_947_541_728,
            sha256: "f2c28b3dc4776931ac6f879e11f203dec637ea0f14267a86ec8f6165f63f293f",
        }],
        licence: "Apache 2.0",
        memory: 16.9,
        active: 3.4,
        talk: 60.0,
        good: 8.0,
        aside: false,
    },
    Model {
        id: "qwen3.6-35b",
        name: "Qwen 3.6 large",
        maker: "Alibaba",
        about: "The fastest of the large ones, a little less careful",
        repo: "unsloth/Qwen3.6-35B-A3B-GGUF",
        commit: "a483e9e6cbd595906af30beda3187c2663a1118c",
        files: &[File {
            path: "Qwen3.6-35B-A3B-UD-Q4_K_S.gguf",
            size: 20_893_015_008,
            sha256: "a8138f183e3993f12cdc23afd2babb8cdb084e64088ce4a256d49101d47b949c",
        }],
        licence: "Apache 2.0",
        memory: 20.9,
        active: 3.0,
        talk: 25.0,
        good: 8.5,
        aside: false,
    },
    Model {
        id: "qwen3.8-27b",
        name: "Qwen 3.8",
        maker: "Alibaba",
        about: "The most reliable one at looking things up and finding what is wrong",
        repo: "unsloth/Qwen3.8-27B-GGUF",
        commit: "4af51b3542f775b0a8e4b310bfb3f17e01c306c9",
        files: &[File {
            path: "Qwen3.8-27B-UD-Q4_K_M.gguf",
            size: 16_564_259_744,
            sha256: "1bce504dfecd84153666928a41d8a66706f0158d3a317bc5196b72819d7dc529",
        }],
        licence: "Apache 2.0",
        memory: 16.6,
        active: 16.6,
        talk: 65.0,
        good: 10.0,
        aside: false,
    },
    // A third of it is a table that stays on the drive.
    Model {
        id: "qwen4-35b",
        name: "Qwen 4",
        maker: "Alibaba",
        about: "The newest and cleverest, out since December 3: twice the download",
        repo: "unsloth/Qwen4-35B-A3B-GGUF",
        commit: "3260a77d6f04ad2a5b227b1915b6a1d148140fad",
        files: &[
            File {
                path: "UD-IQ4_XS/Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf",
                size: 20_516_282_464,
                sha256: "9ac1d6d207656af457571f7acd06896f0af1a71c40cd14ea1c99d2c1d2bd1832",
            },
            File {
                path: "UD-IQ4_XS/Qwen4-35B-A3B-UD-IQ4_XS-00002-of-00002.gguf",
                size: 11_520_258_240,
                sha256: "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4",
            },
        ],
        licence: "Apache 2.0",
        memory: 20.5,
        active: 4.0,
        talk: 30.0,
        good: 10.5,
        aside: true,
    },
];

pub fn model(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.id == id)
}

// --- The engine ------------------------------------------------------------------------------

/// How the program is built that runs a model.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Engine {
    /// For NVIDIA's cards since the RTX 20 and GTX 16, with a driver of 2025 or later.
    Cuda13,
    /// For NVIDIA's older ones.
    Cuda12,
    /// For all others.
    Vulkan,
    /// Without a graphics card.
    Processor,
}

/// llama.cpp 1.1.1, as of December 4, 2026.
pub const ENGINE: &str = "b12977";

const CUDA13: [File; 2] = [
    File {
        path: "llama-b12977-bin-win-cuda-13.5-x64.zip",
        size: 234_761_095,
        sha256: "9498ee96fc0f1864422d0d9cc82edb0d5e604e3dc1b4dc80560d356a5d623a6e",
    },
    File {
        path: "cudart-llama-bin-win-cuda-13.5-x64.zip",
        size: 426_314_199,
        sha256: "c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba",
    },
];
const CUDA12: [File; 2] = [
    File {
        path: "llama-b12977-bin-win-cuda-12.4-x64.zip",
        size: 375_547_503,
        sha256: "0a95aeee1a1289fb88b982f40885d9a404a5d924d127c8f8b75e6242a24a9591",
    },
    File {
        path: "cudart-llama-bin-win-cuda-12.4-x64.zip",
        size: 391_443_627,
        sha256: "8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6",
    },
];
const VULKAN: [File; 1] = [File {
    path: "llama-b12977-bin-win-vulkan-x64.zip",
    size: 38_599_391,
    sha256: "7eb25d19b6279242eadcd6bca45a1ffb2660b7de7fe074014ae6e2dc739c511f",
}];
const PROCESSOR: [File; 1] = [File {
    path: "llama-b12977-bin-win-cpu-x64.zip",
    size: 25_598_865,
    sha256: "1c61e1b217253870cd32b1f8b066c8d9873776b30a3f26720f33468361dd78f8",
}];

impl Engine {
    /// The right one for a PC (pure; unit tested).
    pub fn of(h: &Hardware) -> Self {
        let Some(g) = &h.gpu else {
            return Engine::Processor;
        };
        let recent = g.name.contains("RTX") || g.name.contains("GTX 16");
        match g.driver {
            // <https://docs.nvidia.com/deploy/cuda-compatibility/minor-version-compatibility.html>
            Some(d) if g.vendor == NVIDIA && d >= 580.0 && recent => Engine::Cuda13,
            Some(d) if g.vendor == NVIDIA && d >= 551.0 => Engine::Cuda12,
            _ => Engine::Vulkan,
        }
    }

    pub fn files(self) -> &'static [File] {
        match self {
            Engine::Cuda13 => &CUDA13,
            Engine::Cuda12 => &CUDA12,
            Engine::Vulkan => &VULKAN,
            Engine::Processor => &PROCESSOR,
        }
    }

    pub fn size(self) -> u64 {
        self.files().iter().map(|f| f.size).sum()
    }

    /// The folder it is kept in.
    pub fn folder(self) -> String {
        let kind = match self {
            Engine::Cuda13 => "cuda13",
            Engine::Cuda12 => "cuda12",
            Engine::Vulkan => "vulkan",
            Engine::Processor => "cpu",
        };
        format!("llama-{ENGINE}-{kind}")
    }

    pub fn url(f: &File) -> String {
        format!(
            "https://github.com/ggml-org/llama.cpp/releases/download/{ENGINE}/{}",
            f.path
        )
    }

    /// "llama.cpp b12977 for NVIDIA cards".
    pub fn text(self) -> String {
        let what = match self {
            Engine::Cuda13 | Engine::Cuda12 => "for NVIDIA cards",
            Engine::Vulkan => "for any graphics card",
            Engine::Processor => "without a graphics card",
        };
        format!("llama.cpp {ENGINE} {what}")
    }
}

// --- What suits a PC --------------------------------------------------------------------------

/// How a model runs on a PC.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fit {
    /// Tokens a second, roughly. A token is three quarters of a word.
    pub speed: f32,
    /// All of it is on the graphics card.
    pub on_card: bool,
    /// How long a conversation it keeps in mind, tokens.
    pub context: u32,
    /// How much of it is on the graphics card, 0 to 1.
    share: f32,
}

impl Fit {
    /// How much memory a model needs like this, GB.
    pub fn needs(&self, m: &Model) -> f32 {
        m.memory + BESIDES + m.talk * self.context as f32 / 1e6
    }

    /// How it feels.
    pub fn words(&self) -> String {
        let n = (self.speed * 0.75).round();
        match self.speed {
            s if s >= 25.0 => format!("Fast: about {n} words a second"),
            s if s >= 10.0 => format!("Quick: about {n} words a second"),
            s if s >= 5.0 => "About as fast as you read".into(),
            _ => "Slow: you wait for it".into(),
        }
    }
}

/// How many GB a second a graphics card reads from its memory.
/// <https://www.techpowerup.com/gpu-specs/>
fn card_speed(name: &str, vram: f32) -> f32 {
    const KNOWN: [(&str, f32); 24] = [
        ("5090", 1792.0),
        ("5080", 960.0),
        ("5070 Ti", 896.0),
        ("5070", 672.0),
        ("5060", 448.0),
        ("4090", 1008.0),
        ("4080", 720.0),
        ("4070 Ti SUPER", 672.0),
        ("4070", 504.0),
        ("4060", 272.0),
        ("4050", 192.0),
        ("3090", 936.0),
        ("3080", 760.0),
        ("3070", 448.0),
        ("3060", 360.0),
        ("3050", 224.0),
        ("2080", 448.0),
        ("2070", 448.0),
        ("2060", 336.0),
        ("9070", 645.0),
        ("7900", 800.0),
        ("7800", 624.0),
        ("6900", 512.0),
        ("6800", 512.0),
    ];
    let laptop = if name.contains("Laptop") { 0.7 } else { 1.0 };
    let known = KNOWN.iter().find(|(n, _)| name.contains(n));
    match (known, vram) {
        (Some((_, s)), _) => s * laptop,
        (_, v) if v >= 20.0 => 800.0,
        (_, v) if v >= 12.0 => 450.0,
        (_, v) if v >= 8.0 => 300.0,
        (_, v) if v >= 4.0 => 170.0,
        _ => 80.0,
    }
}

/// What the parts of a PC really do of what they could.
const REAL: f32 = 0.6;
/// What reads the memory of a PC, GB a second: two sticks of DDR4 or DDR5.
const MEMORY_SPEED: f32 = 50.0;
/// Nothing is faster than this: there is more to do than reading memory.
const FASTEST: f32 = 150.0;
/// What a model needs besides itself, GB.
const BESIDES: f32 = 0.7;

/// Whether and how a model runs on a PC; or why it doesn't, in words (pure; unit tested).
pub fn fit(m: &Model, h: &Hardware) -> Result<Fit, String> {
    let gb = |b: u64| b as f32 / 1e9;
    let vram = h.gpu.as_ref().map_or(0.0, |g| gb(g.vram));
    // Windows, the screen and open programs need some of it.
    let card = (vram - if vram > 7.0 { 1.4 } else { 1.0 }).max(0.0);
    let ram = (gb(h.ram) * 0.75 - 2.0).max(0.0);
    let talk = |context: u32| m.talk * context as f32 / 1000.0 / 1000.0;
    let needs = |context: u32| m.memory + BESIDES + talk(context);
    let context = match () {
        () if needs(32_768) <= card => 32_768,
        () if needs(16_384) <= card.max(card + ram - 2.0) => 16_384,
        () => 8192,
    };
    if needs(context) > card + ram {
        let least = needs(8192).ceil();
        return Err(match card > 0.0 {
            true => format!("Needs about {least:.0} GB of memory, the graphics card's included"),
            false => format!("Needs about {least:.0} GB of free memory, or a graphics card"),
        });
    }
    let share = match card > 0.0 {
        true => ((card - BESIDES - talk(context)) / m.memory).clamp(0.0, 1.0),
        false => 0.0,
    };
    let reads = card_speed(h.gpu.as_ref().map_or("", |g| &g.name), vram);
    let seconds = m.active * (share / reads + (1.0 - share) / MEMORY_SPEED) / REAL;
    let speed = (1.0 / seconds).min(FASTEST);
    if speed < 4.0 {
        return Err("It would answer far too slowly".into());
    }
    Ok(Fit {
        speed,
        on_card: share >= 1.0,
        context,
        share,
    })
}

/// The one model to recommend for a PC, and how it runs (pure; unit tested).
pub fn recommend(h: &Hardware) -> Option<(&'static Model, Fit)> {
    let good = |m: &&'static Model| -> Option<Fit> {
        let f = fit(m, h).ok().filter(|_| !m.aside)?;
        // Reading the question is slow work without a graphics card: small ones only.
        let comfortable = match h.gpu.is_some() {
            true => f.share >= 0.8 && f.speed >= 10.0,
            false => m.memory <= 6.0 && f.speed >= 8.0,
        };
        comfortable.then_some(f)
    };
    MODELS
        .iter()
        .filter_map(|m| Some((m, good(&m)?)))
        .max_by(|(a, _), (b, _)| a.good.total_cmp(&b.good))
        .or_else(|| {
            // A slow one is better than none.
            let m = &MODELS[0];
            Some((m, fit(m, h).ok()?))
        })
}

/// Where it runs, and how fast, in a line: "Fits on your graphics card. Fast: ...".
pub fn runs(f: &Fit) -> String {
    let at = match f.on_card {
        true => "Fits on your graphics card",
        false if f.share > 0.0 => "Runs partly on your graphics card",
        false => "Runs on this PC's processor",
    };
    format!("{at}. {}", f.words())
}

/// A few others worth a look beside the one that is recommended, and why (pure; unit
/// tested).
pub fn choices(h: &Hardware) -> Vec<(&'static str, &'static Model, Fit)> {
    let Some((best, how)) = recommend(h) else {
        return Vec::new();
    };
    let mut out: Vec<(&'static str, &'static Model, Fit)> = Vec::new();
    let mut pick = |why, f: &dyn Fn(&Model, &Fit) -> bool| {
        let found = MODELS
            .iter()
            .filter_map(|m| Some((m, fit(m, h).ok()?)))
            .filter(|(m, x)| m.id != best.id && x.speed >= 6.0 && f(m, x))
            .filter(|(m, _)| !out.iter().any(|o| o.1.id == m.id))
            .max_by(|a, b| a.0.good.total_cmp(&b.0.good));
        if let Some((m, x)) = found {
            out.push((why, m, x));
        }
    };
    pick("Smarter", &|m, _| m.good > best.good);
    pick("Faster", &|m, x| {
        !m.aside && m.good < best.good && x.speed > how.speed * 1.3
    });
    pick("Smaller", &|m, _| !m.aside && m.size() < best.size() / 2);
    pick("Meta's Llama", &|m, _| m.name.starts_with("Llama"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::Gpu;

    fn pc(card: Option<(&str, u64, u32)>, ram: u64) -> Hardware {
        Hardware {
            gpu: card.map(|(name, gb, vendor)| Gpu {
                name: name.into(),
                vendor,
                vram: gb << 30,
                driver: (vendor == NVIDIA).then_some(600.0),
            }),
            cpu: "CPU".into(),
            cores: 8,
            ram: ram << 30,
        }
    }

    fn choice(card: Option<(&str, u64, u32)>, ram: u64) -> Option<&'static str> {
        recommend(&pc(card, ram)).map(|(m, _)| m.id)
    }

    #[test]
    fn recommends_what_runs_well() {
        let nv = |n: &'static str, gb| Some((n, gb, NVIDIA));
        // This one, and other big ones.
        assert_eq!(choice(nv("RTX 4090", 24), 32), Some("qwen3.8-27b"));
        assert_eq!(choice(nv("RTX 5090", 32), 64), Some("qwen3.8-27b"));
        assert_eq!(
            choice(Some(("Radeon RX 7900 XTX", 24, 0x1002)), 32),
            Some("qwen3.8-27b")
        );
        assert_eq!(choice(nv("RTX 4080", 16), 32), Some("gemma4-26b"));
        assert_eq!(choice(nv("RTX 3060", 12), 16), Some("gemma4-12b"));
        assert_eq!(choice(nv("RTX 4060", 8), 16), Some("qwen3.5-9b"));
        assert_eq!(choice(nv("RTX 4050 Laptop", 6), 16), Some("qwen3.5-4b"));
        assert_eq!(choice(nv("GTX 1650", 4), 8), Some("qwen3.5-2b"));
        // Laptops without a card.
        assert_eq!(choice(None, 32), Some("qwen3.5-4b"));
        assert_eq!(choice(None, 16), Some("qwen3.5-4b"));
        assert_eq!(choice(None, 8), Some("qwen3.5-4b"));
        assert_eq!(choice(None, 6), Some("qwen3.5-2b"));
        assert_eq!(choice(None, 4), None);
    }

    #[test]
    fn offers_a_few_others() {
        let of = |h: &Hardware| -> Vec<(&str, &str)> {
            choices(h).iter().map(|c| (c.0, c.1.id)).collect()
        };
        assert_eq!(
            of(&pc(Some(("RTX 4090", 24, NVIDIA)), 32)),
            [
                ("Smarter", "qwen4-35b"),
                ("Faster", "qwen3.6-35b"),
                ("Smaller", "gemma4-12b"),
                ("Meta's Llama", "llama3.1-8b"),
            ]
        );
        let small = of(&pc(None, 8));
        assert!(
            small.contains(&("Meta's Llama", "llama3.2-3b")),
            "{small:?}"
        );
        assert!(of(&Hardware::default()).is_empty());
    }

    #[test]
    fn says_what_does_not_fit() {
        let h = pc(Some(("RTX 4060", 8, NVIDIA)), 16);
        let why = fit(model("qwen3.8-27b").unwrap(), &h).unwrap_err();
        assert!(why.contains("slowly"), "{why}");
        let h = pc(None, 16);
        let why = fit(model("qwen3.8-27b").unwrap(), &h).unwrap_err();
        assert!(why.starts_with("Needs about"), "{why}");
        let h = pc(Some(("RTX 4090", 24, NVIDIA)), 32);
        for m in MODELS {
            let f = fit(m, &h).unwrap_or_else(|e| panic!("{}: {e}", m.id));
            assert!(f.on_card, "{}: {f:?}", m.id);
            assert!(f.context >= 16_384, "{}: {f:?}", m.id);
        }
        // What a 4090 really does with the one recommended: 35 to 45.
        let f = fit(model("qwen3.8-27b").unwrap(), &h).unwrap();
        assert!((30.0..50.0).contains(&f.speed), "{f:?}");
        assert_eq!(f.context, 32_768);
    }

    #[test]
    fn engines() {
        let of = |n, v| Engine::of(&pc(Some((n, 8, v)), 16));
        assert_eq!(of("NVIDIA GeForce RTX 4090", NVIDIA), Engine::Cuda13);
        assert_eq!(of("NVIDIA GeForce GTX 1080", NVIDIA), Engine::Cuda12);
        assert_eq!(of("AMD Radeon RX 7800", 0x1002), Engine::Vulkan);
        assert_eq!(Engine::of(&pc(None, 16)), Engine::Processor);
        let mut old = pc(Some(("RTX 2060", 6, NVIDIA)), 16);
        old.gpu.as_mut().unwrap().driver = Some(472.1);
        assert_eq!(Engine::of(&old), Engine::Vulkan);
    }

    /// Whether everything on the list can be had, at the sizes we know: only asks, and
    /// downloads nothing. `cargo test -p crow-agent everything_is_there -- --ignored`
    #[test]
    #[ignore = "asks the internet"]
    fn everything_is_there() {
        use crow_win32::http::{Request, Url, request};
        let mut all: Vec<(String, u64)> = Vec::new();
        for m in MODELS {
            all.extend(m.files.iter().map(|f| (m.url(f), f.size)));
        }
        for f in CUDA13
            .iter()
            .chain(&CUDA12)
            .chain(&VULKAN)
            .chain(&PROCESSOR)
        {
            all.push((Engine::url(f), f.size));
        }
        for (address, size) in all {
            let url = Url::parse(&address).unwrap();
            let r = Request {
                method: "HEAD",
                url: &url,
                headers: &[],
                body: &[],
                patience: std::time::Duration::from_secs(20),
            };
            let mut seen = (0, None);
            let r = request(&r, |h, _| {
                seen = (h.status, h.length);
                true
            });
            println!("{address}: {seen:?} {r:?}");
            assert_eq!(seen, (200, Some(size)), "{address}");
        }
    }

    #[test]
    fn the_table_is_sound() {
        let hex = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        let mut names = Vec::new();
        for m in MODELS {
            assert_eq!(m.commit.len(), 40, "{}", m.id);
            assert!(m.active <= m.memory && m.memory <= m.size() as f32 / 1e9 + 0.1);
            for f in m.files {
                assert!(hex(f.sha256) && f.name().ends_with(".gguf"), "{}", f.path);
                names.push(f.name());
            }
        }
        for e in [
            Engine::Cuda13,
            Engine::Cuda12,
            Engine::Vulkan,
            Engine::Processor,
        ] {
            for f in e.files() {
                assert!(hex(f.sha256) && f.name().ends_with(".zip"));
                names.push(f.name());
            }
        }
        let n = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(n, names.len());
        assert!(MODELS.iter().any(|m| m.name.contains("Llama")));
    }
}
