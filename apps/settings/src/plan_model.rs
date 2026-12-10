//! What the power plan maker knows ([`crate::plans_page`] shows it): the plans to begin with,
//! what the processor's settings do in plain words, which values make a PC hard to use, how
//! plans differ, and [`Power`], Windows' power plans, which the tests do without.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/customize/power-settings/configure-power-settings>
//! - <https://learn.microsoft.com/en-us/windows-hardware/customize/power-settings/options-for-perf-state-engine-perfautonomousmode>
//! - <https://learn.microsoft.com/en-us/windows-server/administration/performance-tuning/hardware/power/power-performance-tuning>

use std::path::{Path, PathBuf};

use crow_win32::power::{self, Plan};
use crow_win32::powerplan::{self, GUID, Item, Section, Value};
use crow_win32::{Result, elevated};

use crate::page::Note;

/// A setting: its group and itself.
pub type Key = (GUID, GUID);

pub fn key(i: &Item) -> Key {
    (i.group, i.id)
}

pub const PROCESSOR: GUID = GUID::from_u128(CPU);

const CPU: u128 = 0x54533251_82be_4824_96c1_47b60b740d00;
const DISK: u128 = 0x0012ee47_9041_4b5d_9b77_535fba8b1442;
const SLEEP: u128 = 0x238c9fa8_0aad_41ed_83f4_97be242c8f20;
const USB: u128 = 0x2a737441_1930_4402_8d77_b2bebba308a3;
const BUTTONS: u128 = 0x4f971e89_eebd_4455_a8de_9e59040e7347;
const PCIE: u128 = 0x501a4d13_42af_4429_9fd1_a8218c268e20;
const VIDEO: u128 = 0x7516b95f_f776_4464_8c53_06167f40cc99;
const WIRELESS: u128 = 0x19cbb8fa_5279_450e_9fac_8a3d5fedd0c1;
const MEDIA: u128 = 0x9596fb26_9850_41fd_ac3e_f7c3c00afd4b;
const BATTERY: u128 = 0xe73a048d_bf27_4f12_9731_8b2076e8891f;

const LEAST: u128 = 0x893dee8e_2bef_41e0_89c6_b55d0929964c;
const MOST: u128 = 0xbc5038f7_23e0_4960_96da_33abaf5935ec;
const FREQUENCY: u128 = 0x75b0ae3f_bce0_45a7_8c89_c9611c25e100;
const BOOST: u128 = 0xbe337238_0d82_4146_a960_4f3749d470c7;
const BOOST_POLICY: u128 = 0x45bcc044_d885_43e2_8605_ee0ec6e96b59;
const EPP: u128 = 0x36687f9e_e3a5_4dbf_b1dc_15eb381c6863;
const PARK_LEAST: u128 = 0x0cc5b647_c1df_4637_891a_dec35c318583;
const PARK_MOST: u128 = 0xea062031_0e34_4ff1_9b6d_eb1059334028;
const COOLING: u128 = 0x94d3a615_a899_4ac5_ae2b_e4d8f634367f;
const IDLE_DISABLE: u128 = 0x5d76a2ca_e8c0_402f_a133_2158492d58ad;
const HETERO: u128 = 0x7f2f5cfa_f10c_4823_b5e1_e93ae85f46b5;
const SCHEDULING: u128 = 0x93b8b6dc_0698_4d1c_9ee4_0644e900c85d;
const SCHEDULING_SHORT: u128 = 0xbae08b81_2d5e_4688_ad6a_13243356654b;
const PROMOTE: u128 = 0x7b224883_b3cc_4d79_819f_8374152cbe7c;
const DEMOTE: u128 = 0x4b92d758_5a24_4851_a470_815d78aee119;
const HINT_SPEED: u128 = 0x619b7505_003b_4e82_b7a6_4dd29c300971;
const HINT_EPP: u128 = 0x4b70f900_cdd9_4e66_aa26_ae8417f98173;
const HINT_UNPARK: u128 = 0x616cdaa5_695e_4545_97ad_97dc2d1bdd88;
const AUTONOMOUS: u128 = 0x8baa4a8a_14c6_4451_8e8b_14bdbd197537;
const AUTONOMOUS_WINDOW: u128 = 0xcfeda3d0_7697_4566_a922_a9086cd49dfa;
const UP_AT: u128 = 0x06cadf0e_64ed_448a_8927_ce7bf90eb35d;
const DOWN_AT: u128 = 0x12a0ab44_fe28_4fa9_b3bd_4b64f44960a6;
const UP_HOW: u128 = 0x465e1f50_b610_473a_ab58_00d1077dc418;
const DOWN_HOW: u128 = 0x40fbefc7_2e9d_4d25_a185_0cfd8574bac6;
const CHECK: u128 = 0x4d2b0152_7d5c_498b_88e2_34345392a2c5;
const DUTY: u128 = 0x4e4450b3_6179_4e91_b8f1_5bb9938f81a1;
const THROTTLING: u128 = 0x3b04d4fd_1cc7_4f23_ab1c_d1337819c4bb;

const SCREEN_OFF: u128 = 0x3c0bc021_c8a8_4e07_a973_6b14cbcb2b7e;
const BRIGHTNESS: u128 = 0xaded5e82_b909_4619_9949_f5d71dac0bcb;
const SLEEP_AFTER: u128 = 0x29f6c1db_86da_48c5_9fdb_f2b67b1f44da;
const SLEEP_UNATTENDED: u128 = 0x7bc4a2f9_d8fc_4469_b07b_33eb785aaca0;
const HIBERNATE_AFTER: u128 = 0x9d7815a6_7ee4_497e_8888_515a05f02364;
const DISK_OFF: u128 = 0x6738e2c4_e8a5_4a42_b16a_e040e769756e;
const AHCI: u128 = 0x0b2d69d7_a2a1_449c_9680_f91c70521c60;
const ASPM: u128 = 0xee12f906_d277_404b_b6da_e5fa1a576df5;
const USB_SLEEP: u128 = 0x48e6b7a6_50f5_4782_a5d4_53bb8f07e226;
const USB3_LINK: u128 = 0xd4e98f31_5ffe_4ce1_be31_1b38b384c009;
const WIRELESS_MODE: u128 = 0x12bbebe6_58d6_4636_95bb_3217ef867c1a;
const VIDEO_QUALITY: u128 = 0x10778347_1370_4ee0_8bbd_33bdacaade49;
const PASSWORD: u128 = 0x0e796bdb_100d_47d6_a2d5_f7d2daa51f51;
const PLAN_TYPE: u128 = 0x245d8541_3943_4422_b025_13a784f679b7;
const POWER_BUTTON: u128 = 0x7648efa3_dd9c_4e3e_b566_50f929386280;
const SLEEP_BUTTON: u128 = 0x96996bc0_ad50_47ec_923b_6f41874dd9eb;
const LID: u128 = 0x5ca83367_6e45_459f_a27b_476b1d01c936;
const FORCED: u128 = 0x833a6b62_dfa4_46d1_82f8_e09e34d029d6;
const BATTERY_EMPTY: u128 = 0x637ea02f_bbcb_4015_8e2c_a1c7b9c0b546;

// --- Plans to begin with ----------------------------------------------------------------------

/// A plan to begin with: a copy of Windows' "Balanced" with these set.
pub struct Preset {
    pub name: &'static str,
    pub glyph: char,
    /// What it is for, one line; also what the plan says about itself.
    pub about: &'static str,
    /// Group, setting, plugged in, on battery.
    values: &'static [(u128, u128, u32, u32)],
}

pub const PRESETS: [Preset; 5] = [
    Preset {
        name: "Max performance",
        glyph: '\u{E945}',
        about: "Everything awake and fast, whatever it uses. Warm and loud",
        values: &[
            (CPU, LEAST, 100, 5),
            (CPU, MOST, 100, 100),
            (CPU, BOOST, 2, 2),
            (CPU, EPP, 0, 25),
            (CPU, PARK_LEAST, 100, 50),
            (CPU, COOLING, 1, 1),
            (PCIE, ASPM, 0, 1),
            (USB, USB_SLEEP, 0, 1),
            (USB, USB3_LINK, 0, 1),
            (DISK, DISK_OFF, 0, 1200),
            (DISK, AHCI, 0, 1),
            (WIRELESS, WIRELESS_MODE, 0, 1),
            (MEDIA, VIDEO_QUALITY, 1, 0),
            (SLEEP, SLEEP_AFTER, 0, 1800),
            (VIDEO, SCREEN_OFF, 1800, 600),
        ],
    },
    Preset {
        name: "Gaming",
        glyph: '\u{E7FC}',
        about: "Fast at once when it matters, nothing dozes off, and cool while idle",
        values: &[
            (CPU, LEAST, 5, 5),
            (CPU, MOST, 100, 100),
            (CPU, BOOST, 2, 2),
            (CPU, EPP, 10, 33),
            (CPU, PARK_LEAST, 100, 10),
            (CPU, COOLING, 1, 1),
            (PCIE, ASPM, 0, 1),
            (USB, USB_SLEEP, 0, 1),
            (USB, USB3_LINK, 0, 1),
            (DISK, DISK_OFF, 0, 1200),
            (DISK, AHCI, 0, 1),
            (WIRELESS, WIRELESS_MODE, 0, 2),
            (MEDIA, VIDEO_QUALITY, 1, 0),
            (SLEEP, SLEEP_AFTER, 0, 1200),
            (VIDEO, SCREEN_OFF, 900, 300),
        ],
    },
    Preset {
        name: "Quiet and cool",
        glyph: '\u{E9CA}',
        about: "No boosting, so the fans stay slow. Up to a third slower under load",
        values: &[
            (CPU, LEAST, 5, 5),
            (CPU, MOST, 100, 99),
            (CPU, BOOST, 0, 0),
            (CPU, EPP, 60, 80),
            (CPU, PARK_LEAST, 10, 10),
            (CPU, COOLING, 0, 0),
            (PCIE, ASPM, 1, 2),
            (USB, USB_SLEEP, 1, 1),
            (DISK, DISK_OFF, 600, 300),
            (DISK, AHCI, 1, 2),
            (WIRELESS, WIRELESS_MODE, 1, 2),
            (SLEEP, SLEEP_AFTER, 1800, 900),
            (VIDEO, SCREEN_OFF, 600, 180),
        ],
    },
    Preset {
        name: "Balanced",
        glyph: '\u{E9E9}',
        about: "As Windows has it: fast when there is work, sleeping when there is none",
        values: &[
            (CPU, LEAST, 5, 5),
            (CPU, MOST, 100, 100),
            (CPU, EPP, 33, 50),
            (CPU, COOLING, 1, 0),
            (PCIE, ASPM, 1, 2),
            (USB, USB_SLEEP, 1, 1),
            (DISK, DISK_OFF, 1200, 600),
            (SLEEP, SLEEP_AFTER, 1800, 900),
            (VIDEO, SCREEN_OFF, 600, 300),
        ],
    },
    Preset {
        name: "Saving",
        glyph: '\u{E83E}',
        about: "Uses as little as it can: slower, and asleep soon",
        values: &[
            (CPU, LEAST, 5, 5),
            (CPU, MOST, 80, 70),
            (CPU, BOOST, 0, 0),
            (CPU, EPP, 85, 100),
            (CPU, PARK_LEAST, 5, 5),
            (CPU, COOLING, 0, 0),
            (PCIE, ASPM, 2, 2),
            (USB, USB_SLEEP, 1, 1),
            (USB, USB3_LINK, 2, 2),
            (DISK, DISK_OFF, 300, 180),
            (DISK, AHCI, 2, 2),
            (WIRELESS, WIRELESS_MODE, 2, 3),
            (MEDIA, VIDEO_QUALITY, 0, 0),
            (SLEEP, SLEEP_AFTER, 900, 600),
            (VIDEO, SCREEN_OFF, 180, 120),
        ],
    },
];

impl Preset {
    /// Its values, of the settings that are among `sections` (not every PC has all).
    pub fn values<'a>(&self, sections: &'a [Section]) -> Vec<(&'a Section, &'a Item, u32, u32)> {
        let find = |group: u128, id: u128| {
            let k = (GUID::from_u128(group), GUID::from_u128(id));
            let all = sections
                .iter()
                .flat_map(|s| s.items.iter().map(move |i| (s, i)));
            all.into_iter().find(|(_, i)| key(i) == k)
        };
        self.values
            .iter()
            .filter_map(|&(g, id, ac, dc)| {
                let (s, i) = find(g, id)?;
                Some((s, i, fit(i, ac), fit(i, dc)))
            })
            .collect()
    }

    /// What to set in a copy of "Balanced".
    pub fn write(&self, sections: &[Section]) -> Vec<Value> {
        let all = self.values(sections);
        let both = |(_, i, ac, dc): (&Section, &Item, u32, u32)| {
            [(false, ac), (true, dc)].map(|(battery, value)| Value {
                group: i.group,
                id: i.id,
                battery,
                value,
            })
        };
        all.into_iter().flat_map(both).collect()
    }
}

/// A value as a setting can have it.
fn fit(i: &Item, v: u32) -> u32 {
    match &i.kind {
        powerplan::Kind::Choices(all) => v.min(all.len().saturating_sub(1) as u32),
        powerplan::Kind::Range { least, most, .. } => v.clamp(*least, (*most).max(*least)),
    }
}

// --- In plain words ---------------------------------------------------------------------------

/// What a setting does, what to have for games and for quiet, and whether it does anything.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Plain {
    pub what: &'static str,
    pub gaming: &'static str,
    pub quiet: &'static str,
    /// Where it may do nothing.
    pub note: &'static str,
}

const SELF_PACED: &str =
    "Processors that choose their own speed (Intel since 2016, Ryzen) hardly look at this.";
const TWO_KINDS: &str = "Does nothing on a processor whose cores are all alike.";

/// The settings of the processor worth knowing, in the order they matter.
const PLAIN: [(u128, Plain); 26] = [
    (
        BOOST,
        Plain {
            what: "Whether the processor goes above its base speed when it is cool enough to.",
            gaming: "Aggressive",
            quiet: "Disabled: much cooler, up to a third slower",
            note: "",
        },
    ),
    (
        EPP,
        Plain {
            what: "What the processor leans to by itself: 0% is speed, 100% is saving.",
            gaming: "0 to 25%",
            quiet: "60 to 80%",
            note: "Only processors that choose their own speed look at it.",
        },
    ),
    (
        MOST,
        Plain {
            what: "The fastest the processor may go. Anything under 100% also ends boosting.",
            gaming: "100%",
            quiet: "99% (no boosting), or 80% in a hot laptop",
            note: "",
        },
    ),
    (
        LEAST,
        Plain {
            what: "The slowest the processor goes while there is little to do.",
            gaming: "5%: it speeds up at once anyway, and 100% only heats it up",
            quiet: "5%",
            note: SELF_PACED,
        },
    ),
    (
        PARK_LEAST,
        Plain {
            what: "How many of the cores stay awake. The others may be parked: they sleep until \
                   they are needed.",
            gaming: "100%. But leave it on a Ryzen X3D with two halves (7950X3D, 9950X3D), \
                     where games should stay on the one with the cache",
            quiet: "10%",
            note: "",
        },
    ),
    (
        PARK_MOST,
        Plain {
            what: "How many of the cores may be awake at most.",
            gaming: "100%",
            quiet: "100%: fewer cores work longer for the same",
            note: "",
        },
    ),
    (
        COOLING,
        Plain {
            what: "When it gets hot: active turns the fans faster first, passive slows the \
                   processor down first.",
            gaming: "Active",
            quiet: "Passive",
            note: "Desktop boards that run their fans by themselves don't ask Windows.",
        },
    ),
    (
        HETERO,
        Plain {
            what: "How work is spread over fast and efficient cores.",
            gaming: "As it is",
            quiet: "As it is",
            note: TWO_KINDS,
        },
    ),
    (
        SCHEDULING,
        Plain {
            what: "Which cores get threads that run for long: the fast ones or the efficient ones.",
            gaming: "Automatic, or Prefer performant processors",
            quiet: "Prefer efficient processors",
            note: TWO_KINDS,
        },
    ),
    (
        SCHEDULING_SHORT,
        Plain {
            what: "Which cores get threads that only run for a moment.",
            gaming: "Automatic, or Prefer performant processors",
            quiet: "Prefer efficient processors",
            note: TWO_KINDS,
        },
    ),
    (
        PROMOTE,
        Plain {
            what: "How idle a core has to be until it sleeps more deeply. Higher: later.",
            gaming: "As it is, or 10 to 20% more for less waking up",
            quiet: "As it is, or lower",
            note: "Hardly felt either way.",
        },
    ),
    (
        DEMOTE,
        Plain {
            what: "How idle a core has to be to stay in deep sleep. Under it, it sleeps lighter.",
            gaming: "As it is",
            quiet: "As it is, or lower",
            note: "Hardly felt either way.",
        },
    ),
    (
        HINT_SPEED,
        Plain {
            what: "The speed the processor jumps to when an app asks for a quick answer, as a \
                   press of a key does.",
            gaming: "99 or 100%",
            quiet: "As it is",
            note: "",
        },
    ),
    (
        HINT_EPP,
        Plain {
            what: "What the processor leans to while an app asks for a quick answer: 0% is speed.",
            gaming: "0%",
            quiet: "As it is",
            note: "Only processors that choose their own speed look at it.",
        },
    ),
    (
        HINT_UNPARK,
        Plain {
            what: "How many cores are woken when an app asks for a quick answer.",
            gaming: "50 to 100%",
            quiet: "As it is",
            note: "Does nothing where no core is ever parked.",
        },
    ),
    (
        IDLE_DISABLE,
        Plain {
            what: "Whether idle cores may sleep. With idle disabled they run hot, doing nothing.",
            gaming: "Enable idle: cores that never sleep leave the busy ones no room to boost",
            quiet: "Enable idle",
            note: "",
        },
    ),
    (
        FREQUENCY,
        Plain {
            what: "The fastest the processor may go, in MHz. 0: no limit.",
            gaming: "0",
            quiet: "Its base speed, for example 3500",
            note: "",
        },
    ),
    (
        BOOST_POLICY,
        Plain {
            what: "How readily the processor boosts: 100% whenever it can.",
            gaming: "100%",
            quiet: "40% or less",
            note: SELF_PACED,
        },
    ),
    (
        AUTONOMOUS,
        Plain {
            what: "The processor chooses its own speed, a thousand times a second, instead of \
                   Windows every 15 to 30 ms.",
            gaming: "Enabled",
            quiet: "Enabled",
            note: "Where the processor can't, it does nothing.",
        },
    ),
    (
        AUTONOMOUS_WINDOW,
        Plain {
            what: "Over how long the processor looks back when it chooses its own speed.",
            gaming: "As it is",
            quiet: "As it is",
            note: "Only processors that choose their own speed look at it.",
        },
    ),
    (
        UP_AT,
        Plain {
            what: "How busy a core has to be until it is sped up.",
            gaming: "10 to 30%",
            quiet: "60 to 90%",
            note: SELF_PACED,
        },
    ),
    (
        DOWN_AT,
        Plain {
            what: "How idle a core has to be until it is slowed down.",
            gaming: "8 to 10%",
            quiet: "30 to 60%",
            note: SELF_PACED,
        },
    ),
    (
        UP_HOW,
        Plain {
            what: "How it is sped up: a step at a time, or to full speed at once (Rocket).",
            gaming: "Rocket",
            quiet: "Single",
            note: SELF_PACED,
        },
    ),
    (
        DOWN_HOW,
        Plain {
            what: "How it is slowed down: a step at a time, or at once (Rocket).",
            gaming: "Single",
            quiet: "Rocket",
            note: SELF_PACED,
        },
    ),
    (
        CHECK,
        Plain {
            what: "How often Windows looks whether a core should be faster or slower, or be \
                   parked.",
            gaming: "15 to 30 ms",
            quiet: "As it is",
            note: SELF_PACED,
        },
    ),
    (
        DUTY,
        Plain {
            what: "Cores may be stopped for moments to save power.",
            gaming: "Disabled",
            quiet: "As it is",
            note: "Most processors don't do it.",
        },
    ),
];

/// What a setting does, and before it what it is about, when it is one for a kind of cores.
pub fn plain(i: &Item) -> Option<(&'static str, &'static Plain)> {
    if i.group != PROCESSOR {
        return None;
    }
    let id = i.id.to_u128();
    let find = |id: u128| PLAIN.iter().find(|p| p.0 == id).map(|p| &p.1);
    if let Some(p) = find(id) {
        return Some(("", p));
    }
    // The same for another kind of cores is the next id.
    let (class, p) = [(1, "1"), (2, "2")]
        .into_iter()
        .filter(|(_, n)| i.name.ends_with(&format!("Class {n}")))
        .find_map(|(n, _)| Some((n, find(id.checked_sub(n)?)?)))?;
    let what = match class {
        1 => "For the fast cores of a processor with two kinds; nothing elsewhere. ",
        _ => "For the third kind of cores of a processor that has three; nothing elsewhere. ",
    };
    Some((what, p))
}

/// Why a value is a bad idea, when it makes the PC hard to use.
pub fn warning(k: Key, battery: bool, v: u32) -> Option<&'static str> {
    let soon = |least: u32| v > 0 && v < least;
    let (group, id) = (k.0.to_u128(), k.1.to_u128());
    Some(match (group, id) {
        (CPU, MOST | 0xbc5038f7_23e0_4960_96da_33abaf5935ed) if v < 30 => {
            "Under 30% the PC gets so slow that it's hard to set this back."
        }
        (CPU, FREQUENCY) if soon(800) => {
            "Under 800 MHz the PC gets so slow that it's hard to set this back."
        }
        (CPU, PARK_MOST) if v < 25 => "Most of the processor would stay asleep.",
        (CPU, IDLE_DISABLE) if v == 1 => {
            "The processor would run hot all the time, and games not a bit faster."
        }
        (CPU, THROTTLING) if v == 1 => "The processor would be slowed down step by step.",
        (VIDEO, SCREEN_OFF) if soon(60) => "The screen would go off after less than a minute.",
        (VIDEO, BRIGHTNESS) if v < 10 => "The screen may be too dark to read.",
        (SLEEP, SLEEP_AFTER | HIBERNATE_AFTER) if soon(120) => {
            "The PC would sleep within two minutes, whatever you read or watch."
        }
        (SLEEP, SLEEP_UNATTENDED) if soon(60) => "The PC would sleep again as soon as it woke up.",
        (_, PASSWORD) if v == 0 => "Anyone could use the PC after it slept.",
        (_, PLAN_TYPE) => "Windows goes by this in places you don't see here.",
        (BUTTONS, POWER_BUTTON) if v == 0 => {
            "The power button would do nothing; holding it still turns the PC off."
        }
        (BUTTONS, SLEEP_BUTTON) if v == 3 => "One wrong key would shut the PC down.",
        (BUTTONS, LID) if v == 3 => "Closing the lid would shut the PC down.",
        (BUTTONS, LID) if v == 0 && battery => {
            "The PC would go on in a bag, and get hot, when its lid is closed."
        }
        (BUTTONS, FORCED) if v == 1 => "The button would shut down at once: unsaved work is lost.",
        (BATTERY, BATTERY_EMPTY) if v == 0 => "The PC would just go out when the battery is empty.",
        _ => return None,
    })
}

// --- What to show -----------------------------------------------------------------------------

/// A name as it is read in a list.
pub fn short(i: &Item) -> String {
    let name = i.name.trim_end_matches('.');
    let name = name.replace(" for Processor Power Efficiency Class ", ", class ");
    if i.group != PROCESSOR {
        return name;
    }
    let rest = ["Processor performance ", "Processor "]
        .iter()
        .find_map(|p| name.strip_prefix(p));
    match rest {
        Some(r) => {
            let mut c = r.chars();
            let first = c.next().map(|f| f.to_uppercase().to_string());
            first.unwrap_or_default() + c.as_str()
        }
        None => name,
    }
}

/// It isn't as Windows has it.
pub fn changed(i: &Item, battery: bool) -> bool {
    i.usual
        .is_some_and(|(ac, dc)| ac != i.ac || battery && dc != i.dc)
}

/// Which settings are shown.
#[derive(Clone, Default)]
pub struct Filter {
    pub words: String,
    pub changed: bool,
    /// The ones Windows hides, too.
    pub hidden: bool,
    pub group: Option<GUID>,
}

impl Filter {
    pub fn lets(&self, section: &Section, i: &Item, battery: bool) -> bool {
        if self.group.is_some_and(|g| g != i.group)
            || i.hidden && !self.hidden
            || self.changed && !changed(i, battery)
        {
            return false;
        }
        let words = self.words.to_lowercase();
        if words.trim().is_empty() {
            return true;
        }
        let id = powerplan::id_text(&i.id);
        let text = format!("{} {} {} {id}", section.name, i.name, i.about).to_lowercase();
        words.split_whitespace().all(|w| text.contains(w))
    }
}

pub fn find(sections: &[Section], k: Key) -> Option<&Item> {
    let mut all = sections.iter().flat_map(|s| &s.items);
    all.find(|i| key(i) == k)
}

pub fn find_mut(sections: &mut [Section], k: Key) -> Option<&mut Item> {
    let mut all = sections.iter_mut().flat_map(|s| &mut s.items);
    all.find(|i| key(i) == k)
}

/// The values of a setting differ between plans.
pub fn differs(plans: &[&[Section]], k: Key, battery: bool) -> bool {
    let values = |s: &&[Section]| find(s, k).map(|i| (i.ac, if battery { i.dc } else { 0 }));
    let mut all = plans.iter().map(values);
    let first = all.next();
    all.any(|v| Some(v) != first)
}

/// What to set in a plan so that one setting, or a group, is as in another.
pub fn copying(from: &[Section], to: &[Section], of: impl Fn(&Item) -> bool) -> Vec<Value> {
    let mut out = Vec::new();
    for i in from.iter().flat_map(|s| &s.items).filter(|i| of(i)) {
        let Some(there) = find(to, key(i)) else {
            continue;
        };
        for (battery, now, value) in [(false, there.ac, i.ac), (true, there.dc, i.dc)] {
            if now != value {
                out.push(Value {
                    group: i.group,
                    id: i.id,
                    battery,
                    value,
                });
            }
        }
    }
    out
}

// --- Changes ----------------------------------------------------------------------------------

/// Values of a plan that were set together, and what there was before.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub plan: GUID,
    /// What it was, in words.
    pub what: String,
    pub before: Vec<Value>,
}

/// Sets values in what was read of a plan; returns what they were.
pub fn put(sections: &mut [Section], values: &[Value]) -> Vec<Value> {
    let mut before = Vec::new();
    for v in values {
        let Some(i) = find_mut(sections, (v.group, v.id)) else {
            continue;
        };
        let now = if v.battery { &mut i.dc } else { &mut i.ac };
        before.push(Value { value: *now, ..*v });
        *now = v.value;
    }
    before
}

/// All values of a plan as text, to put them back some day.
pub fn to_text(name: &str, sections: &[Section]) -> String {
    let mut out = format!("{name}\n");
    for i in sections.iter().flat_map(|s| &s.items) {
        let (g, id) = (powerplan::id_text(&i.group), powerplan::id_text(&i.id));
        out.push_str(&format!("{g} {id} {} {}\n", i.ac, i.dc));
    }
    out
}

/// The values that differ now from what [`to_text`] wrote.
pub fn from_text(text: &str, now: &[Section]) -> Vec<Value> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let mut it = line.split_whitespace();
        let mut id = || powerplan::parse_id(it.next()?);
        let (Some(group), Some(id)) = (id(), id()) else {
            continue;
        };
        let mut n = || it.next()?.parse::<u32>().ok();
        let (Some(ac), Some(dc), Some(i)) = (n(), n(), find(now, (group, id))) else {
            continue;
        };
        for (battery, is, value) in [(false, i.ac, ac), (true, i.dc, dc)] {
            if is != value {
                out.push(Value {
                    group,
                    id,
                    battery,
                    value,
                });
            }
        }
    }
    out
}

// --- Windows' plans ---------------------------------------------------------------------------

/// Windows' power plans; the tests have some of their own. May take a moment: for workers,
/// except the plans themselves.
pub trait Power: Send + Sync {
    fn plans(&self) -> Vec<Plan>;
    fn about(&self, plan: &GUID) -> String;
    fn settings(&self, plan: &GUID) -> Vec<Section>;
    fn set(&self, plan: &GUID, values: &[Value]) -> Result<()>;
    fn activate(&self, plan: &GUID) -> Result<()>;
    fn name(&self, plan: &GUID, name: &str, about: &str) -> Result<()>;
    fn copy(&self, plan: &GUID, name: &str) -> Result<GUID>;
    fn delete(&self, plan: &GUID) -> Result<()>;
    fn reset(&self, plan: &GUID) -> Result<()>;
    fn import(&self, file: &Path) -> Result<GUID>;
    fn export(&self, plan: &GUID, file: &Path) -> Result<()>;
    /// Windows' own window shows a setting, or doesn't.
    fn hide(&self, k: Key, hidden: bool) -> Note;
    /// What was kept of a plan before it was first changed ([`to_text`]).
    fn kept(&self, plan: &GUID) -> Option<String>;
    /// Keeps it, if nothing is kept yet.
    fn keep(&self, plan: &GUID, text: &str);
    /// It is as it was again.
    fn forget(&self, plan: &GUID);
}

pub struct Windows;

/// `%LOCALAPPDATA%\CrowShell\power`.
pub fn folder() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join("power"))
}

fn kept_file(plan: &GUID) -> Option<PathBuf> {
    Some(folder()?.join(format!("{}.txt", powerplan::id_text(plan))))
}

/// A file name of a plan's name.
pub fn file_name(name: &str) -> String {
    let ok = |c: char| !c.is_control() && !"<>:\"/\\|?*".contains(c);
    let s: String = name.chars().filter(|c| ok(*c)).collect();
    match s.trim().trim_end_matches('.') {
        "" => "Power plan.pow".into(),
        s => format!("{s}.pow"),
    }
}

/// A file of this name in `dir` that isn't there yet: numbered, when there is one already.
pub fn free_file(dir: &Path, name: &str) -> PathBuf {
    let stem = name.strip_suffix(".pow").unwrap_or(name);
    let mut all = (1..).map(|n| match n {
        1 => dir.join(format!("{stem}.pow")),
        n => dir.join(format!("{stem} ({n}).pow")),
    });
    all.find(|f| !f.exists()).unwrap_or_default()
}

impl Power for Windows {
    fn plans(&self) -> Vec<Plan> {
        power::plans()
    }

    fn about(&self, plan: &GUID) -> String {
        powerplan::about(plan)
    }

    fn settings(&self, plan: &GUID) -> Vec<Section> {
        powerplan::settings(plan)
    }

    fn set(&self, plan: &GUID, values: &[Value]) -> Result<()> {
        powerplan::set_all(plan, values)
    }

    fn activate(&self, plan: &GUID) -> Result<()> {
        power::set_plan(plan)
    }

    fn name(&self, plan: &GUID, name: &str, about: &str) -> Result<()> {
        powerplan::rename(plan, name)?;
        powerplan::set_about(plan, about)
    }

    fn copy(&self, plan: &GUID, name: &str) -> Result<GUID> {
        powerplan::duplicate(plan, name)
    }

    fn delete(&self, plan: &GUID) -> Result<()> {
        powerplan::delete(plan)
    }

    fn reset(&self, plan: &GUID) -> Result<()> {
        powerplan::reset(plan)
    }

    fn import(&self, file: &Path) -> Result<GUID> {
        powerplan::import(file)
    }

    fn export(&self, plan: &GUID, file: &Path) -> Result<()> {
        powerplan::export(plan, file)
    }

    fn hide(&self, k: Key, hidden: bool) -> Note {
        let id = format!("{}/{}", powerplan::id_text(&k.0), powerplan::id_text(&k.1));
        let to = if hidden { "on" } else { "off" };
        let args = format!("--power hide {} {to}", elevated::quoted(&id));
        let good = match hidden {
            true => "Windows' own window hides it now",
            false => "Windows' own window shows it now",
        };
        crate::page::as_administrator(&args, good)
    }

    fn kept(&self, plan: &GUID) -> Option<String> {
        std::fs::read_to_string(kept_file(plan)?).ok()
    }

    fn keep(&self, plan: &GUID, text: &str) {
        let Some(file) = kept_file(plan).filter(|f| !f.exists()) else {
            return;
        };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // As a plan of Windows' too, which other programs read.
        let pow = file.with_extension("pow");
        let _ = std::fs::remove_file(&pow); // powercfg asks before it writes over one
        if let Err(e) = powerplan::export(plan, &pow) {
            eprintln!("no copy of the power plan: {}", e.message());
        }
        if let Err(e) = std::fs::write(&file, text) {
            eprintln!("the power plan was not kept: {e}");
        }
    }

    fn forget(&self, plan: &GUID) {
        if let Some(file) = kept_file(plan) {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// What `--power hide` does, as an administrator: "group/setting".
pub fn hide_command(id: &str, hidden: bool) -> Option<Result<()>> {
    let (group, id) = id.split_once('/')?;
    let (group, id) = (powerplan::parse_id(group)?, powerplan::parse_id(id)?);
    Some(powerplan::set_hidden(&group, &id, hidden))
}

#[cfg(test)]
pub mod fake {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use crow_win32::powerplan::Kind;

    use super::*;

    /// Two plans, or more, that are nowhere but here.
    pub struct Fake {
        pub plans: Mutex<Vec<(Plan, String, Vec<Section>)>>,
        pub kept: Mutex<HashMap<GUID, String>>,
    }

    pub const A: GUID = GUID::from_u128(0xA);
    pub const B: GUID = power::BALANCED;

    pub fn item(group: u128, id: u128, name: &str, ac: u32, usual: u32, hidden: bool) -> Item {
        Item {
            group: GUID::from_u128(group),
            id: GUID::from_u128(id),
            name: name.into(),
            about: "About it.".into(),
            hidden,
            kind: Kind::Range {
                least: 0,
                most: 100,
                step: 1,
                unit: "%".into(),
            },
            ac,
            dc: ac,
            usual: Some((usual, usual)),
        }
    }

    pub fn sections() -> Vec<Section> {
        let mut boost = item(CPU, BOOST, "Processor performance boost mode", 1, 2, true);
        let all = ["Disabled", "Enabled", "Aggressive"];
        boost.kind = Kind::Choices(all.map(String::from).to_vec());
        vec![
            Section {
                name: "Processor".into(),
                items: vec![
                    item(CPU, MOST, "Maximum processor state", 100, 100, false),
                    item(CPU, LEAST, "Minimum processor state", 5, 5, false),
                    boost,
                ],
            },
            Section {
                name: "USB settings".into(),
                items: vec![item(USB, USB_SLEEP, "USB selective suspend", 1, 1, false)],
            },
        ]
    }

    impl Fake {
        pub fn new() -> Self {
            let plan = |guid, name: &str, active| Plan {
                guid,
                name: name.into(),
                active,
            };
            let mut second = sections();
            second[0].items[0].ac = 80;
            Self {
                plans: Mutex::new(vec![
                    (plan(A, "Mine", true), "Of mine.".into(), sections()),
                    (plan(B, "Balanced", false), String::new(), second),
                ]),
                kept: Mutex::default(),
            }
        }

        fn with<T>(
            &self,
            plan: &GUID,
            f: impl FnOnce(&mut (Plan, String, Vec<Section>)) -> T,
        ) -> Result<T> {
            let mut all = self.plans.lock().unwrap();
            let one = all.iter_mut().find(|p| p.0.guid == *plan);
            one.map(f).ok_or_else(crow_win32::Error::empty)
        }

        pub fn value(&self, plan: &GUID, name: &str) -> u32 {
            self.with(plan, |p| {
                let mut all = p.2.iter().flat_map(|s| &s.items);
                all.find(|i| i.name.contains(name)).unwrap().ac
            })
            .unwrap()
        }
    }

    impl Power for Fake {
        fn plans(&self) -> Vec<Plan> {
            let all = self.plans.lock().unwrap();
            all.iter().map(|p| p.0.clone()).collect()
        }
        fn about(&self, plan: &GUID) -> String {
            self.with(plan, |p| p.1.clone()).unwrap_or_default()
        }
        fn settings(&self, plan: &GUID) -> Vec<Section> {
            self.with(plan, |p| p.2.clone()).unwrap_or_default()
        }
        fn set(&self, plan: &GUID, values: &[Value]) -> Result<()> {
            self.with(plan, |p| {
                put(&mut p.2, values);
            })
        }
        fn activate(&self, plan: &GUID) -> Result<()> {
            let mut all = self.plans.lock().unwrap();
            all.iter_mut().for_each(|p| p.0.active = p.0.guid == *plan);
            Ok(())
        }
        fn name(&self, plan: &GUID, name: &str, about: &str) -> Result<()> {
            self.with(plan, |p| {
                p.0.name = name.into();
                p.1 = about.into();
            })
        }
        fn copy(&self, plan: &GUID, name: &str) -> Result<GUID> {
            let (about, all) = self.with(plan, |p| (p.1.clone(), p.2.clone()))?;
            let mut plans = self.plans.lock().unwrap();
            let guid = GUID::from_u128(0x100 + plans.len() as u128);
            let plan = Plan {
                guid,
                name: name.into(),
                active: false,
            };
            plans.push((plan, about, all));
            Ok(guid)
        }
        fn delete(&self, plan: &GUID) -> Result<()> {
            let mut all = self.plans.lock().unwrap();
            all.retain(|p| p.0.guid != *plan);
            Ok(())
        }
        fn reset(&self, _: &GUID) -> Result<()> {
            Ok(())
        }
        fn import(&self, _: &Path) -> Result<GUID> {
            Err(crow_win32::Error::empty())
        }
        fn export(&self, _: &GUID, _: &Path) -> Result<()> {
            Ok(())
        }
        fn hide(&self, _: Key, _: bool) -> Note {
            None
        }
        fn kept(&self, plan: &GUID) -> Option<String> {
            self.kept.lock().unwrap().get(plan).cloned()
        }
        fn keep(&self, plan: &GUID, text: &str) {
            let mut all = self.kept.lock().unwrap();
            all.entry(*plan).or_insert_with(|| text.into());
        }
        fn forget(&self, plan: &GUID) {
            self.kept.lock().unwrap().remove(plan);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{item, sections};
    use super::*;

    #[test]
    fn only_what_is_there_is_set() {
        let all = sections();
        for p in &PRESETS {
            let v = p.write(&all);
            // Both sides of every setting this PC has.
            assert_eq!(v.len(), p.values(&all).len() * 2, "{}", p.name);
            assert!(v.len() >= 6, "{}", p.name);
            assert!(
                v.iter()
                    .all(|v| warning((v.group, v.id), v.battery, v.value).is_none()),
                "{}",
                p.name
            );
            // Nothing is there twice.
            let mut ids: Vec<u128> = p.values.iter().map(|v| v.1).collect();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), p.values.len(), "{}", p.name);
        }
        let quiet = PRESETS[2].write(&all);
        let boost = quiet.iter().find(|v| v.id.to_u128() == BOOST).unwrap();
        assert_eq!(boost.value, 0);
        let i = item(1, 2, "x", 0, 0, false);
        assert_eq!(fit(&i, 900), 100);
    }

    #[test]
    fn filters() {
        let all = sections();
        let shown = |f: &Filter| {
            let of = all
                .iter()
                .flat_map(|s| s.items.iter().map(move |i| (s, i)))
                .filter(|(s, i)| f.lets(s, i, true));
            of.count()
        };
        let mut f = Filter::default();
        assert_eq!(shown(&f), 3); // one is hidden
        f.hidden = true;
        assert_eq!(shown(&f), 4);
        f.words = "processor STATE".into();
        assert_eq!(shown(&f), 2);
        f.words = "be337238".into();
        assert_eq!(shown(&f), 1);
        f.words.clear();
        f.changed = true;
        assert_eq!(shown(&f), 1);
        f.group = Some(GUID::from_u128(USB));
        assert_eq!(shown(&f), 0);
    }

    #[test]
    fn plans_are_compared_and_copied() {
        let (a, mut b) = (sections(), sections());
        let most = (PROCESSOR, GUID::from_u128(MOST));
        assert!(!differs(&[&a, &b], most, true));
        let set = Value {
            group: most.0,
            id: most.1,
            battery: true,
            value: 80,
        };
        let before = put(&mut b, &[set]);
        assert_eq!(before[0].value, 100);
        assert!(differs(&[&a, &b], most, true) && !differs(&[&a, &b], most, false));
        assert_eq!(copying(&a, &b, |_| true), before);
        assert!(copying(&a, &b, |i| i.group != PROCESSOR).is_empty());
        // And back from a file.
        let text = to_text("Mine", &a);
        assert_eq!(from_text(&text, &b), before);
        assert!(from_text(&text, &a).is_empty());
        assert!(from_text("Mine\nx y 1 2\n", &a).is_empty());
    }

    #[test]
    fn warns_of_what_is_hard_to_undo() {
        let k = |g, id| (GUID::from_u128(g), GUID::from_u128(id));
        assert!(warning(k(CPU, MOST), false, 20).is_some());
        assert!(warning(k(CPU, MOST), false, 99).is_none());
        assert!(warning(k(VIDEO, SCREEN_OFF), false, 5).is_some());
        assert!(warning(k(VIDEO, SCREEN_OFF), false, 0).is_none()); // never
        assert!(warning(k(BUTTONS, LID), false, 0).is_none());
        assert!(warning(k(BUTTONS, LID), true, 0).is_some());
        assert!(warning(k(0, PASSWORD), false, 0).is_some());
    }

    #[test]
    fn says_it_plainly() {
        let i = item(CPU, EPP, "x", 0, 0, false);
        assert!(plain(&i).is_some_and(|p| p.0.is_empty()));
        let name = "Processor energy performance preference policy for Processor Power Efficiency \
                    Class 1";
        let i = item(CPU, EPP + 1, name, 0, 0, false);
        assert!(plain(&i).is_some_and(|p| !p.0.is_empty()));
        assert_eq!(short(&i), "Energy performance preference policy, class 1");
        assert!(plain(&item(CPU, 77, "x", 0, 0, false)).is_none());
        assert_eq!(file_name("a/b: c."), "ab c.pow");
        assert_eq!(file_name("?"), "Power plan.pow");
        // A copy takes no other one's place.
        let dir = std::env::temp_dir().join(format!("crow-plans-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let free = || {
            let f = free_file(&dir, "Mine.pow");
            std::fs::write(&f, "").unwrap();
            f.file_name().unwrap().to_string_lossy().into_owned()
        };
        let names = [free(), free(), free()];
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names, ["Mine.pow", "Mine (2).pow", "Mine (3).pow"]);
    }
}
