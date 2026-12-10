//! What the lights show: an effect with a color, brightness and speed, and the color each
//! light has at a moment (pure; unit tested).

use std::f32::consts::TAU;

use crate::Rgb;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Effect {
    #[default]
    Solid,
    Breathing,
    /// The whole device goes through all colors.
    Cycle,
    /// All colors at once, moving across the device.
    Rainbow,
    /// The chosen color, brighter and darker across the device, moving.
    Wave,
    /// Windows' accent color, following it.
    Accent,
    /// Lights off.
    Dark,
}

impl Effect {
    pub const ALL: [Effect; 7] = [
        Effect::Solid,
        Effect::Breathing,
        Effect::Cycle,
        Effect::Rainbow,
        Effect::Wave,
        Effect::Accent,
        Effect::Dark,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Effect::Solid => "Solid",
            Effect::Breathing => "Breathing",
            Effect::Cycle => "Color cycle",
            Effect::Rainbow => "Rainbow",
            Effect::Wave => "Wave",
            Effect::Accent => "Accent color",
            Effect::Dark => "Lights off",
        }
    }

    /// Its name in the settings file.
    pub fn key(self) -> &'static str {
        match self {
            Effect::Solid => "solid",
            Effect::Breathing => "breathing",
            Effect::Cycle => "cycle",
            Effect::Rainbow => "rainbow",
            Effect::Wave => "wave",
            Effect::Accent => "accent",
            Effect::Dark => "off",
        }
    }

    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.key() == k)
    }

    /// Changes with time.
    pub fn moves(self) -> bool {
        matches!(
            self,
            Effect::Breathing | Effect::Cycle | Effect::Rainbow | Effect::Wave
        )
    }

    pub fn has_color(self) -> bool {
        matches!(self, Effect::Solid | Effect::Breathing | Effect::Wave)
    }
}

/// What a device shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub effect: Effect,
    pub color: Rgb,
    /// 1 to 100.
    pub brightness: u8,
    /// 1 to 100.
    pub speed: u8,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            effect: Effect::Solid,
            color: Rgb(10, 132, 255),
            brightness: 100,
            speed: 50,
        }
    }
}

impl Look {
    /// "solid, #0a84ff, 100, 50"
    pub fn to_text(self) -> String {
        format!(
            "{}, {}, {}, {}",
            self.effect.key(),
            self.color.hex(),
            self.brightness,
            self.speed
        )
    }

    pub fn parse(s: &str) -> Option<Self> {
        let mut p = s.split(',').map(str::trim);
        let level = |v: &str| v.parse::<u8>().ok().filter(|v| (1..=100).contains(v));
        let look = Self {
            effect: Effect::from_key(p.next()?)?,
            color: Rgb::parse(p.next()?)?,
            brightness: level(p.next()?)?,
            speed: level(p.next()?)?,
        };
        p.next().is_none().then_some(look)
    }

    /// The same look with nothing left to look up: the accent color as a solid one.
    pub fn resolved(mut self, accent: Rgb) -> Self {
        if self.effect == Effect::Accent {
            self.effect = Effect::Solid;
            self.color = accent;
        }
        // Settings that don't change what is seen don't make a look another one.
        if !self.effect.has_color() {
            self.color = Rgb::default();
        }
        if !self.effect.moves() {
            self.speed = 50;
        }
        self
    }

    /// Seconds one round of the effect takes: 12 at the slowest, 1.2 at the fastest.
    pub fn period(self) -> f32 {
        12.0 * 0.1f32.powf(f32::from(self.speed) / 100.0)
    }

    /// The color of the light at `pos` (0 to 1 along the device) after `t` seconds.
    pub fn color_at(self, t: f32, pos: f32) -> Rgb {
        let turn = (t / self.period()).fract();
        // 1 at turn 0, 0 half a turn later.
        let swell = |turn: f32| 0.5 + 0.5 * (turn * TAU).cos();
        let c = match self.effect {
            Effect::Solid | Effect::Accent => self.color,
            Effect::Dark => return Rgb::default(),
            Effect::Breathing => self.color.scaled(0.02 + 0.98 * swell(turn).powf(1.5)),
            Effect::Cycle => Rgb::from_hsv(turn, 1.0, 1.0),
            Effect::Rainbow => Rgb::from_hsv(turn - pos, 1.0, 1.0),
            Effect::Wave => self.color.scaled(0.06 + 0.94 * swell(turn - pos).powi(2)),
        };
        // LEDs are linear and eyes are not: the square makes 50 % look half as bright.
        let b = f32::from(self.brightness) / 100.0;
        c.scaled(b * b)
    }

    /// The whole device at once.
    pub fn colors_at(self, t: f32, lights: &[f32]) -> Vec<Rgb> {
        lights.iter().map(|&pos| self.color_at(t, pos)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(effect: Effect) -> Look {
        Look {
            effect,
            color: Rgb(200, 100, 50),
            ..Look::default()
        }
    }

    #[test]
    fn text_round_trips() {
        for e in Effect::ALL {
            let l = Look {
                brightness: 7,
                speed: 93,
                ..look(e)
            };
            assert_eq!(Look::parse(&l.to_text()), Some(l));
        }
        for bad in [
            "",
            "solid",
            "solid, red, 1, 1",
            "solid, #fff, 0, 50",
            "solid, #fff, 50, 101",
            "disco, #fff, 50, 50",
            "solid, #fff, 50, 50, 1",
        ] {
            assert_eq!(Look::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn still_effects_stay() {
        for e in Effect::ALL.into_iter().filter(|e| !e.moves()) {
            assert_eq!(look(e).color_at(0.0, 0.0), look(e).color_at(7.7, 0.9));
        }
        assert_eq!(look(Effect::Solid).color_at(3.0, 0.5), Rgb(200, 100, 50));
        assert_eq!(look(Effect::Dark).color_at(3.0, 0.5), Rgb(0, 0, 0));
    }

    #[test]
    fn breathing_dims_and_returns() {
        let l = look(Effect::Breathing);
        let p = l.period();
        assert_eq!(l.color_at(0.0, 0.0), Rgb(200, 100, 50));
        assert!(l.color_at(p / 2.0, 0.0).0 < 8);
        assert!(l.color_at(p * 0.999, 0.0).0 > 195);
    }

    #[test]
    fn rainbow_spreads_over_the_device() {
        let l = look(Effect::Rainbow);
        let c = l.colors_at(0.0, &[0.0, 1.0 / 3.0, 2.0 / 3.0]);
        assert_eq!(c, [Rgb(255, 0, 0), Rgb(0, 0, 255), Rgb(0, 255, 0)]);
        let c = look(Effect::Cycle).colors_at(1.0, &[0.0, 0.5]);
        assert_eq!(c[0], c[1]);
    }

    #[test]
    fn brightness_and_speed() {
        let dim = Look {
            brightness: 50,
            ..look(Effect::Solid)
        };
        assert_eq!(dim.color_at(0.0, 0.0), Rgb(50, 25, 13));
        let (slow, fast) = (Look { speed: 1, ..dim }, Look { speed: 100, ..dim });
        assert!(slow.period() > 11.0 && fast.period() < 1.3);
    }

    #[test]
    fn looks_that_show_the_same_are_the_same() {
        let accent = Rgb(1, 2, 3);
        let l = look(Effect::Accent).resolved(accent);
        assert_eq!((l.effect, l.color), (Effect::Solid, accent));
        let a = look(Effect::Dark).resolved(accent);
        let b = Look {
            color: Rgb(9, 9, 9),
            speed: 3,
            ..look(Effect::Dark)
        };
        assert_eq!(a, b.resolved(accent));
    }
}
