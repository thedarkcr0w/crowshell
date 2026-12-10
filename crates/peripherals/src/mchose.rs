//! MCHOSE's magnetic keyboards: the Mix 87 III. It is wired, so it has no battery.
//!
//! The commands are those of the maker's public web driver (M HUB, <https://www.mchose.com.cn/>,
//! whose part for these keyboards is under `/cizhou/`); they were read there, and the reading
//! ones were tried on a real keyboard. What the bytes mean is in [`settings`], the packets in
//! `wire`. Nothing here knows how to write a firmware, and nothing ever should.
//!
//! [`Keyboard`] is for the page in Settings with the drawn keyboard; as a [`Peripheral`] it
//! offers what concerns all keys.

pub mod keyboard;
pub mod keys;
pub mod settings;
mod wire;

pub use keyboard::Keyboard;

use crate::{
    Connection, Control, Device, Info, Kind, Peripheral, Result, Section, Setting, Sheet, Value,
    refused,
};
use settings::{EFFECTS, Effect, LOGO_EFFECTS, Light, RATES, Settings, Travel};

/// The collection the keyboard is set up through.
pub fn is_ours(d: &Device) -> bool {
    (d.vendor, d.product) == keyboard::MIX_87_III && (d.usage_page, d.usage) == (1, 0)
}

pub fn find(devices: &[Device]) -> Vec<Box<dyn Peripheral>> {
    let ours = devices.iter().filter(|d| is_ours(d));
    ours.map(|d| Box::new(Mix::new(&d.path)) as Box<dyn Peripheral>)
        .collect()
}

struct Mix {
    info: Info,
    keyboard: Keyboard,
}

impl Mix {
    fn new(path: &str) -> Self {
        let keyboard = Keyboard::new(path);
        let firmware = keyboard.firmware().ok();
        Self {
            info: Info {
                id: path.to_string(),
                name: "Mix 87 III".into(),
                maker: "MCHOSE".into(),
                kind: Kind::Keyboard,
                connection: Connection::Cable,
                usb: keyboard::MIX_87_III,
                facts: firmware
                    .map(|f| ("Firmware".into(), keyboard::version(f)))
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
            keyboard,
        }
    }
}

impl Peripheral for Mix {
    fn info(&self) -> &Info {
        &self.info
    }

    fn sheet(&mut self) -> Result<Sheet> {
        let f = self.keyboard.firmware()?;
        if !keyboard::supported(f) {
            return Ok(Sheet {
                notes: vec![format!(
                    "CrowShell doesn't know firmware {} of this keyboard yet, and leaves it \
                     alone.",
                    keyboard::version(f)
                )],
                ..Default::default()
            });
        }
        let s = self.keyboard.load()?;
        if !s.known() {
            return Ok(Sheet {
                notes: vec![
                    "The keyboard says something we don't understand, so it is left alone.".into(),
                ],
                ..Default::default()
            });
        }
        Ok(sheet(&s))
    }

    fn set(&mut self, id: &str, value: &Value) -> Result<()> {
        let before = self.keyboard.load()?;
        if (id, value) == ("reset", &Value::Press) {
            let p = before.profile().filter(|_| before.known());
            let p = p.ok_or_else(|| refused("what it says isn't what we know"))?;
            return self.keyboard.reset(p).map(|_| ());
        }
        let mut after = before.clone();
        if !change(&mut after, id, value) {
            return Err(refused("it can't be set to that"));
        }
        self.keyboard.save(&before, &after).map(|_| ())
    }
}

/// What is said of what most keys share.
const OTHERS: &str = "Keys you set differently stay as they are";

/// What most keys are set to.
pub fn usual<T: PartialEq + Copy>(all: impl Iterator<Item = T>) -> Option<T> {
    let mut counts: Vec<(T, usize)> = Vec::new();
    for t in all {
        match counts.iter_mut().find(|(x, _)| *x == t) {
            Some((_, n)) => *n += 1,
            None => counts.push((t, 1)),
        }
    }
    // The first of those there are most of.
    counts.iter().rev().max_by_key(|(_, n)| *n).map(|(t, _)| *t)
}

/// The keys with magnets.
fn magnetic(s: &Settings) -> Vec<usize> {
    let keys = s.places().into_iter().filter(|(p, _)| !p.button);
    keys.filter_map(|(_, i)| i).collect()
}

fn setting(id: &str, title: &str, sub: &str, control: Control) -> Setting {
    Setting {
        id: id.into(),
        title: title.into(),
        sub: sub.into(),
        control,
    }
}

fn section(title: &str, settings: Vec<Setting>) -> Section {
    Section {
        title: title.into(),
        settings,
        ..Default::default()
    }
}

fn number(least: i32, most: i32, step: i32, now: u32, unit: &'static str) -> Control {
    Control::Number {
        least,
        most,
        step,
        now: now as i32,
        unit,
    }
}

fn effects(list: &[Effect], now: u8) -> Control {
    Control::Choice {
        options: list.iter().map(|e| e.name.to_string()).collect(),
        now: list.iter().position(|e| e.number == now),
    }
}

fn light(l: &Light, list: &[Effect], at: &str) -> Vec<Setting> {
    let id = |what: &str| format!("{at}.{what}");
    let mut v = vec![setting(
        &id("effect"),
        "Effect",
        "",
        effects(list, l.effect),
    )];
    let Some(e) = list.iter().find(|e| e.number == l.effect) else {
        return v;
    };
    if e.name == "Off" {
        return v;
    }
    v.push(setting(
        &id("brightness"),
        "Brightness",
        "",
        number(0, 100, 1, l.brightness.into(), "%"),
    ));
    if e.speed {
        let speed = number(0, 4, 1, l.speed.into(), "");
        v.push(setting(&id("speed"), "Speed", "", speed));
    }
    if let Some(ways) = e.ways {
        let options = ways.iter().map(|w| w.to_string()).collect();
        let now = Some(usize::from(l.other_way));
        let way = Control::Choice { options, now };
        v.push(setting(&id("way"), "Direction", "", way));
    }
    if e.color {
        let all = Control::Switch(l.rainbow);
        v.push(setting(&id("rainbow"), "All colors", "", all));
        if !l.rainbow {
            let (r, g, b) = l.color;
            v.push(setting(&id("color"), "Color", "", Control::Color(r, g, b)));
        }
    }
    v
}

fn sheet(s: &Settings) -> Sheet {
    let keys = magnetic(s);
    let travel = |f: fn(&Travel) -> u32| usual(keys.iter().map(|k| f(&s.travel(*k)))).unwrap_or(0);
    let rapid = keys.iter().any(|k| s.travel(*k).rapid);
    let (step, least) = s.rapid_step();
    let way = |f| {
        let (least, step) = (least as i32, step as i32);
        number(least, 3400, step, travel(f), "\u{b5}m")
    };
    let mut depth = vec![
        setting(
            "depth",
            "How deep a key goes before it counts",
            "1000 \u{b5}m are a millimeter. Keys you set differently stay as they are",
            number(100, 3400, 10, travel(|t| t.depth), "\u{b5}m"),
        ),
        setting(
            "rapid",
            "Rapid trigger",
            "A key is let go as soon as it moves up, and pressed as soon as it moves down",
            Control::Switch(rapid),
        ),
    ];
    if rapid {
        depth.push(setting("press", "Pressed after", OTHERS, way(|t| t.press)));
        depth.push(setting(
            "release",
            "Let go after",
            OTHERS,
            way(|t| t.release),
        ));
    }
    let dead = |f| number(0, 500, 10, travel(f), "\u{b5}m");
    depth.push(setting(
        "top",
        "Dead zone at the top",
        OTHERS,
        dead(|t| t.top),
    ));
    depth.push(setting(
        "bottom",
        "Dead zone at the bottom",
        OTHERS,
        dead(|t| t.bottom),
    ));
    let whole = vec![
        setting(
            "profile",
            "Profile",
            "Each has settings of its own",
            Control::Choice {
                options: (1..=s.profiles()).map(|n| n.to_string()).collect(),
                now: Some(s.chosen()),
            },
        ),
        setting(
            "rate",
            "Polling rate",
            "How often it tells the PC. The keyboard connects anew when it changes",
            Control::Choice {
                options: RATES.iter().map(|(hz, _)| format!("{hz} Hz")).collect(),
                now: s.rate(),
            },
        ),
        setting(
            "winlock",
            "Turn off the Windows key",
            "For games",
            Control::Switch(s.win_lock()),
        ),
        setting(
            "stable",
            "Keep keys still at the bottom",
            "Shaking doesn't let go of a key",
            Control::Switch(s.stable()),
        ),
        setting(
            "debounce",
            "Wait for a key to settle",
            "Against letters that come twice",
            Control::Switch(s.debounce()),
        ),
        setting(
            "calibrate",
            "Adjust itself",
            "The keyboard measures its keys while one types",
            Control::Switch(s.calibrates()),
        ),
        setting(
            "calm",
            "Calmness of rapid trigger",
            "0 is off, 1 the fastest, 15 the calmest",
            number(0, 15, 1, s.calm().into(), ""),
        ),
    ];
    let reset = setting(
        "reset",
        "Factory settings",
        "Undoes everything in this profile",
        Control::Button {
            label: "Reset".into(),
            twice: true,
        },
    );
    Sheet {
        sections: vec![
            section("Keyboard", whole),
            section("Keys", depth),
            section("Lights", light(&s.lights(), &EFFECTS, "lights")),
            section("Logo", light(&s.logo(), &LOGO_EFFECTS, "logo")),
            section("", vec![reset]),
        ],
        ..Default::default()
    }
}

/// Changes one of the things of [`sheet`]; `false` when there is no such thing.
fn change(s: &mut Settings, id: &str, value: &Value) -> bool {
    match (id, value) {
        ("profile", Value::Choice(n)) if *n < s.profiles() => s.choose(*n),
        ("rate", Value::Choice(n)) if *n < RATES.len() => s.set_rate(*n),
        ("winlock", Value::Switch(on)) => s.set_win_lock(*on),
        ("stable", Value::Switch(on)) => s.set_stable(*on),
        ("debounce", Value::Switch(on)) => s.set_debounce(*on),
        ("calibrate", Value::Switch(on)) => s.set_calibrates(*on),
        ("calm", Value::Number(n)) => s.set_calm((*n).clamp(0, 15) as u8),
        ("rapid", Value::Switch(on)) => all_keys(s, |t| t.rapid = *on),
        (_, Value::Number(n)) if way_of(&mut s.travel(0), id).is_some() => {
            let n = (*n).max(0) as u32;
            let now = |k: usize| way_of(&mut s.travel(k), id).map(|w| *w);
            let usual = usual(magnetic(s).into_iter().filter_map(now));
            all_keys(s, |t| {
                if let Some(w) = way_of(t, id)
                    && Some(*w) == usual
                {
                    *w = n;
                }
            });
        }
        _ => {
            return match id.split_once('.') {
                Some(("lights", what)) => {
                    let mut l = s.lights();
                    let ok = change_light(&mut l, &EFFECTS, what, value);
                    s.set_lights(&l);
                    ok
                }
                Some(("logo", what)) => {
                    let mut l = s.logo();
                    let ok = change_light(&mut l, &LOGO_EFFECTS, what, value);
                    s.set_logo(&l);
                    ok
                }
                _ => false,
            };
        }
    }
    true
}

/// One of the ways a key goes, by its name in [`sheet`].
fn way_of<'a>(t: &'a mut Travel, id: &str) -> Option<&'a mut u32> {
    Some(match id {
        "depth" => &mut t.depth,
        "press" => &mut t.press,
        "release" => &mut t.release,
        "top" => &mut t.top,
        "bottom" => &mut t.bottom,
        _ => return None,
    })
}

fn all_keys(s: &mut Settings, change: impl Fn(&mut Travel)) {
    for k in magnetic(s) {
        let mut t = s.travel(k);
        change(&mut t);
        s.set_travel(k, &t);
    }
}

fn change_light(l: &mut Light, list: &[Effect], what: &str, value: &Value) -> bool {
    match (what, value) {
        ("effect", Value::Choice(n)) if *n < list.len() => {
            l.effect = list[*n].number;
            // As the web driver does: an effect that was chosen is to be seen.
            if l.brightness == 0 {
                l.brightness = 100;
            }
        }
        ("brightness", Value::Number(n)) => l.brightness = (*n).clamp(0, 100) as u8,
        ("speed", Value::Number(n)) => l.speed = (*n).clamp(0, 4) as u8,
        ("way", Value::Choice(n)) => l.other_way = *n == 1,
        ("rainbow", Value::Switch(on)) => l.rainbow = *on,
        ("color", Value::Color(r, g, b)) => l.color = (*r, *g, *b),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_right_collection() {
        let d = |usage_page, usage| Device {
            path: "p".into(),
            vendor: 0x3837,
            product: 0x300D,
            usage_page,
            usage,
            ..Default::default()
        };
        assert!(is_ours(&d(1, 0)));
        assert!(!is_ours(&d(1, 6)));
        // Another thing of the maker's.
        let mouse = Device {
            product: 0x1015,
            ..d(1, 0)
        };
        assert!(!is_ours(&mouse));
    }

    #[test]
    fn all_of_the_sheet_can_be_set() {
        let s = Settings::made_up();
        assert!(s.known());
        for x in sheet(&s).sections.iter().flat_map(|x| &x.settings) {
            let (value, same) = match &x.control {
                Control::Switch(on) => (Value::Switch(!on), Value::Switch(*on)),
                Control::Choice { options, now } => {
                    let now = now.unwrap();
                    (Value::Choice((now + 1) % options.len()), Value::Choice(now))
                }
                Control::Number {
                    least,
                    most,
                    step,
                    now,
                    ..
                } => {
                    assert!((least..=most).contains(&now), "{}", x.id);
                    let n = if now < most { now + step } else { now - step };
                    (Value::Number(n), Value::Number(*now))
                }
                Control::Color(r, g, b) => (Value::Color(*r, *g, b ^ 9), Value::Color(*r, *g, *b)),
                Control::Button { .. } | Control::Fact(_) => continue,
            };
            let mut t = s.clone();
            assert!(change(&mut t, &x.id, &same), "{}", x.id);
            assert_eq!(t, s, "{}", x.id);
            assert!(change(&mut t, &x.id, &value), "{}", x.id);
            assert_ne!(t, s, "{}", x.id);
        }
        let mut t = s.clone();
        assert!(!change(&mut t, "bogus", &Value::Switch(true)));
        assert!(!change(&mut t, "rate", &Value::Choice(9)));
        assert_eq!(t, s);
    }

    #[test]
    fn keys_set_differently_stay() {
        let mut s = Settings::made_up();
        let w = s.key_of(keys::Action::key(0x1A)).unwrap();
        let mut t = s.travel(w);
        t.depth = 100;
        s.set_travel(w, &t);
        assert!(change(&mut s, "depth", &Value::Number(2000)));
        assert_eq!((s.travel(w).depth, s.travel(0).depth), (100, 2000));
        assert!(change(&mut s, "rapid", &Value::Switch(true)));
        assert!(s.travel(w).rapid && s.travel(0).rapid);
    }

    #[test]
    fn what_most_are() {
        assert_eq!(usual([1, 2, 2, 3].into_iter()), Some(2));
        assert_eq!(usual([3, 1].into_iter()), Some(3));
        assert_eq!(usual(std::iter::empty::<u8>()), None);
    }

    /// Asks the real one, and changes nothing.
    #[test]
    #[ignore = "needs the keyboard"]
    fn reads_the_real_one() {
        let devices = crow_win32::hid::devices();
        for d in devices.iter().filter(|d| is_ours(d)) {
            let t = std::time::Instant::now();
            let s = Keyboard::new(&d.path).load().unwrap();
            println!("read in {:?}; known: {}", t.elapsed(), s.known());
            println!("{:?} {:?}", s.profile(), s.rate().map(|r| RATES[r]));
            println!("{:?}\n{:?}", s.lights(), s.logo());
            for (p, i) in s.places() {
                let i = i.unwrap();
                println!("{i} {} {:?}", p.factory.name(), s.travel(i));
            }
            println!("{:#?}", sheet(&s));
        }
    }
}
