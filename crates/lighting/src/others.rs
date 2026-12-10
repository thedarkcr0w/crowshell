//! Devices that have (or may have) lights and can't be controlled now, each with the reason
//! and what would make it work.

use crow_win32::cardlights::CardId;
use crow_win32::hid::{self, Device};
use crow_win32::{lamparray, sysinfo};

use crate::backend::cards::{self, Status};
use crate::backend::{Lights, chroma, gamesense, goxlr, openrgb, running};
use crate::{Config, Kind, Offer, Other};

const OPENRGB: Option<(&str, &str)> = Some(("OpenRGB", "https://openrgb.org"));
const GOXLR: Option<(&str, &str)> = Some((
    "GoXLR Utility",
    "https://github.com/GoXLR-on-Linux/goxlr-utility/releases",
));

/// Devices the programs that control lights make themselves, which are not real ones.
const VIRTUAL: [(u16, u16); 2] = [(0x046D, 0xC231), (0x046D, 0xC232)];
const LOGITECH: u16 = 0x046D;
const ITE: u16 = 0x048D;

/// What the reasons depend on besides the devices themselves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Programs {
    /// OpenRGB runs.
    openrgb: bool,
    /// It answers.
    openrgb_answers: bool,
}

impl Programs {
    /// "..., which OpenRGB can do": what to do so that it happens.
    fn openrgb_advice(self) -> &'static str {
        match (self.openrgb, self.openrgb_answers) {
            (_, true) => "OpenRGB runs, but does not list it",
            (true, false) => "in OpenRGB, start the server under \"SDK Server\" to control it here",
            (false, false) => {
                "install OpenRGB and start its SDK server: if it knows the device, it appears here"
            }
        }
    }
}

/// `found` are the devices that can be controlled.
pub fn find(found: &[Box<dyn Lights>]) -> Vec<Other> {
    let running = running();
    let openrgb = running.iter().any(|r| r == "openrgb.exe");
    let programs = Programs {
        openrgb,
        openrgb_answers: openrgb && crate::http::connect(openrgb::PORT).is_ok(),
    };
    let by_openrgb: Vec<Kind> = found
        .iter()
        .filter(|l| l.info().via == "OpenRGB")
        .map(|l| l.info().kind)
        .collect();
    let controls = |id: &str| found.iter().any(|l| l.info().id.starts_with(id));

    let (config, statuses) = (Config::load(), cards::statuses());
    // First what only waits for the user to say yes.
    let mut out = Vec::new();
    let ours = cards::connected();
    for c in &ours {
        let d = Driving {
            controlled: controls(&c.id),
            allowed: config.allowed(&c.id),
            rival: cards::rival(&running),
            status: statuses.get(&c.id),
        };
        out.extend(supported(c, d));
    }
    out.extend(peripherals(&hid::devices(), programs, controls));
    let usb = hid::usb_ids();
    if usb.iter().any(|id| goxlr::USB_IDS.contains(id)) && !controls("goxlr") {
        out.push(Other {
            name: "GoXLR".into(),
            kind: Kind::Mixer,
            reason: "Controlled through GoXLR Utility, which isn't running: start it, then \
                     come back here"
                .into(),
            help: GOXLR,
            offer: None,
        });
    }
    // A DXGI adapter shows up once per driver path; one entry per name is enough.
    for g in sysinfo::gpus() {
        let ids = CardId::new(g.device, g.subsystem);
        if ours.iter().any(|c| c.ids == ids) {
            continue;
        }
        if let Some(o) = card(&g.name, g.maker, g.vram, programs)
            && !out.contains(&o)
        {
            out.push(o);
        }
    }
    out.extend(memory(&sysinfo::memory_modules(), programs));
    // What OpenRGB controls is the same thing seen another way.
    out.retain(|o| !by_openrgb.contains(&o.kind));
    out
}

/// Keyboards, mice and other USB devices (pure; unit tested).
fn peripherals(
    devices: &[Device],
    programs: Programs,
    controls: impl Fn(&str) -> bool,
) -> Vec<Other> {
    let mut out = Vec::new();
    let mut seen: Vec<(u16, u16)> = Vec::new();
    for d in devices {
        let id = (d.vendor, d.product);
        if seen.contains(&id) || VIRTUAL.contains(&id) {
            continue;
        }
        seen.push(id);
        let parts: Vec<&Device> = devices
            .iter()
            .filter(|o| (o.vendor, o.product) == id)
            .collect();
        // It follows the standard: controlled.
        if parts.iter().any(|p| lamparray::is_one(p)) {
            continue;
        }
        let Some(kind) = kind_of(&parts) else {
            continue;
        };
        let name = name_of(d, kind);
        let (reason, help) = match d.vendor {
            chroma::VENDOR if controls("razer") => continue,
            gamesense::VENDOR if controls("steelseries") => continue,
            chroma::VENDOR => (
                "Controlled through Razer Synapse with its Chroma Connect module, which isn't \
                 running"
                    .to_string(),
                Some(("Razer Synapse", "https://www.razer.com/synapse-4")),
            ),
            gamesense::VENDOR => (
                "Controlled through SteelSeries GG, which isn't running".to_string(),
                Some(("SteelSeries GG", "https://steelseries.com/gg")),
            ),
            LOGITECH => (
                "G HUB offers Logitech's lights to Windows, and offers none for this one: \
                 what is connected has no lights, or is turned off"
                    .to_string(),
                None,
            ),
            _ => (
                format!(
                    "Doesn't follow Windows' lighting standard, and its maker doesn't say how \
                     to set its lights; {}",
                    programs.openrgb_advice()
                ),
                if programs.openrgb { None } else { OPENRGB },
            ),
        };
        out.push(Other {
            name,
            kind,
            reason,
            help,
            offer: None,
        });
    }
    out
}

/// What sort of device has these parts; `None`: not one with lights worth telling about.
fn kind_of(parts: &[&Device]) -> Option<Kind> {
    // The first interface is what the device mainly is: gaming keyboards have a mouse part
    // and gaming mice a keyboard part.
    let mut first: Vec<&&Device> = parts.iter().collect();
    first.sort_by_cached_key(|d| d.path.to_lowercase());
    let main = first.iter().find_map(|d| match (d.usage_page, d.usage) {
        (1, 2) => Some(Kind::Mouse),
        (1, 6) => Some(Kind::Keyboard),
        _ => None,
    });
    // Something to set it up with: plain office devices have no such part.
    let configurable = parts
        .iter()
        .any(|d| d.usage_page >= 0xFF00 || (d.usage_page, d.usage) == (1, 0));
    if main.is_some() && configurable {
        return main;
    }
    // Lighting chips that are no keyboard or mouse.
    parts
        .iter()
        .any(|d| d.vendor == ITE)
        .then_some(Kind::Motherboard)
}

fn name_of(d: &Device, kind: Kind) -> String {
    let sort = match kind {
        Kind::Keyboard => "keyboard",
        Kind::Mouse => "mouse",
        _ => "lighting chip",
    };
    let name = match (d.vendor, d.name.as_str()) {
        (LOGITECH, "USB Receiver") => "Logitech wireless receiver".to_string(),
        (_, "") => format!("Unnamed {sort}"),
        (_, n) if d.maker.is_empty() || n.starts_with(&d.maker) => n.to_string(),
        (_, n) => format!("{} {n}", d.maker),
    };
    if name.to_lowercase().contains(sort) || d.vendor == LOGITECH {
        name
    } else {
        format!("{name} ({sort})")
    }
}

/// How it stands with a graphics card whose lights can be set.
#[derive(Clone, Copy, Debug)]
struct Driving<'a> {
    /// It is among the devices that are controlled.
    controlled: bool,
    /// The user said yes to it.
    allowed: bool,
    /// A program that sets the same lights.
    rival: Option<&'static str>,
    status: Option<&'a Status>,
}

/// A graphics card whose lights can be set, and aren't (pure; unit tested).
fn supported(c: &cards::Card, d: Driving<'_>) -> Option<Other> {
    let offer = |label| {
        Some(Offer {
            label,
            id: c.id.clone(),
        })
    };
    let trouble = d.status.and_then(Status::trouble);
    let (reason, offer) = match (d.rival, trouble) {
        _ if d.controlled => return None,
        (Some(program), _) => (
            format!(
                "{program} is running, which sets these lights too: close it, then come back here"
            ),
            None,
        ),
        _ if !d.allowed => (
            "CrowShell can set its lights through NVIDIA's driver, over the card's own inner \
             wiring (I2C): it only sends colors, and saves nothing in the card"
                .to_string(),
            offer("Control this card's lights"),
        ),
        (_, Some(why)) => (
            format!("CrowShell left its lights alone: {why}"),
            offer("Try again"),
        ),
        // Just now, between one look and the next.
        (None, None) => return None,
    };
    Some(Other {
        name: c.name.clone(),
        kind: Kind::Gpu,
        reason,
        help: None,
        offer,
    })
}

/// Another graphics card (pure; unit tested). `maker` is the card's PCI vendor.
fn card(name: &str, maker: u32, vram: u64, programs: Programs) -> Option<Other> {
    // Graphics inside the processor have no lights.
    if vram < 2 << 30 {
        return None;
    }
    let maker = match maker {
        0x1043 => "ASUS",
        0x1458 => "Gigabyte",
        0x1462 => "MSI",
        0x3842 => "EVGA",
        0x19DA => "Zotac",
        0x1569 => "Palit",
        0x10B0 => "Gainward",
        0x196E => "PNY",
        0x7377 => "Colorful",
        0x1DA2 => "Sapphire",
        0x1EAE => "XFX",
        0x148C => "PowerColor",
        0x1849 => "ASRock",
        _ => "",
    };
    let name = name
        .trim_start_matches("NVIDIA ")
        .trim_start_matches("AMD ");
    Some(Other {
        name: format!("{maker} {name}").trim().to_string(),
        kind: Kind::Gpu,
        reason: format!(
            "Its lights are set over the card's inner wiring (I2C), and where isn't known for \
             sure for this one, so CrowShell stays away from it; {}",
            programs.openrgb_advice()
        ),
        help: if programs.openrgb { None } else { OPENRGB },
        offer: None,
    })
}

/// The memory modules (pure; unit tested).
fn memory(modules: &[(String, String)], programs: Programs) -> Vec<Other> {
    let mut kinds: Vec<(&(String, String), usize)> = Vec::new();
    for m in modules {
        match kinds.iter_mut().find(|(k, _)| *k == m) {
            Some((_, n)) => *n += 1,
            None => kinds.push((m, 1)),
        }
    }
    kinds
        .into_iter()
        .filter(|((maker, part), _)| may_have_lights(maker, part))
        .map(|((maker, part), n)| Other {
            name: format!("{n} × {maker} {part} memory"),
            kind: Kind::Memory,
            reason: format!(
                "If these modules have lights, they are set over the board's SMBus, which \
                 CrowShell stays away from; {}",
                programs.openrgb_advice()
            ),
            help: if programs.openrgb { None } else { OPENRGB },
            offer: None,
        })
        .collect()
}

/// Memory for gaming PCs, some of which is lit: the part number doesn't say which.
fn may_have_lights(maker: &str, part: &str) -> bool {
    let (maker, part) = (maker.to_lowercase(), part.to_uppercase());
    let starts = |p: &[&str]| p.iter().any(|p| part.starts_with(p));
    maker.contains("g.skill")
        || maker.contains("g skill")
        || maker.contains("corsair")
        || maker.contains("team")
        || maker.contains("patriot")
        || maker.contains("adata")
        || (maker.contains("kingston") && starts(&["KF", "HX"]))
        || (maker.contains("crucial") && starts(&["BL"]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(vendor: u16, product: u16, path: &str, usage: (u16, u16), name: &str) -> Device {
        Device {
            path: path.into(),
            vendor,
            product,
            usage_page: usage.0,
            usage: usage.1,
            maker: if vendor == 0x3837 { "MCHOSE" } else { "" }.into(),
            name: name.into(),
        }
    }

    /// The HID devices of the PC this was written on.
    fn this_pc() -> Vec<Device> {
        vec![
            part(0x3837, 0x300D, "mi_00", (1, 6), "Mix 87-III"),
            part(0x3837, 0x300D, "mi_01", (1, 0), "Mix 87-III"),
            part(0x3837, 0x300D, "mi_02&col02", (1, 2), "Mix 87-III"),
            part(0x3151, 0x5007, "mi_01&col03", (1, 6), "AJAZZ 2.4G 8K"),
            part(0x3151, 0x5007, "mi_00", (1, 2), "AJAZZ 2.4G 8K"),
            part(0x3151, 0x5007, "mi_02", (0xFFFF, 2), "AJAZZ 2.4G 8K"),
            part(0x046D, 0xC232, "x", (1, 6), ""),
            part(0x046D, 0xC54D, "mi_00", (1, 2), "USB Receiver"),
            part(0x046D, 0xC54D, "mi_02&col01", (0xFF00, 1), "USB Receiver"),
            part(0x048D, 0x5711, "mi_00", (0x59, 1), "GIGABYTE Device"),
            part(0x048D, 0x5711, "mi_01", (0xFF89, 0xCC), "GIGABYTE Device"),
            // A plain keyboard.
            part(0x413C, 0x2113, "mi_00", (1, 6), "Dell Keyboard"),
        ]
    }

    #[test]
    fn keyboards_and_mice() {
        let o = peripherals(&this_pc(), Programs::default(), |_| false);
        let names: Vec<_> = o.iter().map(|o| (o.name.as_str(), o.kind)).collect();
        assert_eq!(
            names,
            [
                ("MCHOSE Mix 87-III (keyboard)", Kind::Keyboard),
                ("AJAZZ 2.4G 8K (mouse)", Kind::Mouse),
                ("Logitech wireless receiver", Kind::Mouse),
            ]
        );
        assert!(o[0].reason.contains("install OpenRGB"));
        assert!(o[0].help.is_some() && o[2].help.is_none());
    }

    #[test]
    fn programs_that_run_are_not_asked_for() {
        let razer = [
            part(0x1532, 1, "mi_00", (1, 2), "Razer Viper"),
            part(0x1532, 1, "mi_01", (0xFF00, 2), "Razer Viper"),
        ];
        assert!(peripherals(&razer, Programs::default(), |id| id == "razer").is_empty());
        let o = peripherals(&razer, Programs::default(), |_| false);
        assert!(o[0].reason.contains("Synapse"));
        let on = Programs {
            openrgb: true,
            openrgb_answers: false,
        };
        let o = peripherals(&this_pc(), on, |_| false);
        assert!(o[0].reason.contains("SDK Server"));
        assert_eq!(o[0].help, None);
    }

    #[test]
    fn a_card_that_can_be_controlled() {
        let c = cards::Card {
            ids: CardId::new(0x2684_10DE, 0x889C_1043),
            id: "gpu-x".into(),
            name: "ASUS ROG Strix GeForce RTX 4090".into(),
        };
        let off = Driving {
            controlled: false,
            allowed: false,
            rival: None,
            status: None,
        };
        let o = supported(&c, off).unwrap();
        let offer = o.offer.unwrap();
        assert_eq!(offer.id, "gpu-x");
        assert_eq!(offer.label, "Control this card's lights");
        let on = Driving {
            controlled: true,
            allowed: true,
            ..off
        };
        assert_eq!(supported(&c, on), None);
        // A program that does the same, and nothing to click while it runs.
        let rival = Driving {
            rival: Some("SignalRGB"),
            allowed: true,
            ..off
        };
        let o = supported(&c, rival).unwrap();
        assert!(o.reason.starts_with("SignalRGB is running") && o.offer.is_none());
        // It didn't work.
        let why = Status::Refused("it isn't known".into());
        let refused = Driving {
            allowed: true,
            status: Some(&why),
            ..off
        };
        let o = supported(&c, refused).unwrap();
        assert!(o.reason.ends_with("it isn't known"));
        assert_eq!(o.offer.unwrap().label, "Try again");
        // Taken back by the user since: the first question again.
        let o = supported(
            &c,
            Driving {
                allowed: false,
                ..refused
            },
        );
        assert!(o.unwrap().offer.unwrap().label.starts_with("Control"));
    }

    #[test]
    fn cards_and_memory() {
        let p = Programs::default();
        let c = card("NVIDIA GeForce RTX 4090", 0x1043, 24 << 30, p).unwrap();
        assert_eq!(c.name, "ASUS GeForce RTX 4090");
        assert_eq!(card("AMD Radeon(TM) Graphics", 0x1458, 512 << 20, p), None);
        let m = |a: &str, b: &str| (a.to_string(), b.to_string());
        let o = memory(
            &[m("Kingston", "KF564C32-16"), m("Kingston", "KF564C32-16")],
            p,
        );
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].name, "2 × Kingston KF564C32-16 memory");
        assert!(memory(&[m("Samsung", "M471A1G44AB0")], p).is_empty());
    }
}
