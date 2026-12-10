//! Aero-glass: whether surfaces are see-through, and how. One setting for the whole process
//! (`crow_ui::glass` reads it from the user's settings).

use core::sync::atomic::{AtomicU64, Ordering};

use crate::Color;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    /// What is behind shows as it is.
    Clear,
    /// What is behind is blurred.
    Blurry,
    /// Blurred under a milky, grainy pane.
    Frosted,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Glass {
    pub effect: Effect,
    /// How solid the tint of shell surfaces is, in percent.
    pub tint: u8,
    /// The same for app windows.
    pub window_tint: u8,
    /// How much light there is on it: 50 is normal, 0 none, 100 twice that.
    pub shine: u8,
    /// How much grain frosted glass has, likewise.
    pub grain: u8,
    /// The tint's color; `None` is the effect's own.
    pub color: Option<(u8, u8, u8)>,
}

/// The tint when no color was chosen.
pub const TINT: (u8, u8, u8) = (14, 20, 30);
pub const FROSTED_TINT: (u8, u8, u8) = (50, 55, 66);

/// The look, packed: 2 bits of effect (0 is off), four percentages of 7 bits, 25 of color.
static LOOK: AtomicU64 = AtomicU64::new(0);

pub fn set(look: Option<Glass>) {
    let v = look.map_or(0, |g| {
        let e = match g.effect {
            Effect::Clear => 1,
            Effect::Blurry => 2,
            Effect::Frosted => 3,
        };
        let percents = [g.tint, g.window_tint, g.shine, g.grain];
        let percents = percents
            .iter()
            .rev()
            .fold(0, |v, p| v << 7 | u64::from((*p).min(100)));
        let color = g.color.map_or(0, |(r, g, b)| {
            1 << 24 | u64::from(r) << 16 | u64::from(g) << 8 | u64::from(b)
        });
        e | percents << 2 | color << 30
    });
    LOOK.store(v, Ordering::Relaxed);
}

pub fn get() -> Option<Glass> {
    let v = LOOK.load(Ordering::Relaxed);
    let effect = match v & 3 {
        1 => Effect::Clear,
        2 => Effect::Blurry,
        3 => Effect::Frosted,
        _ => return None,
    };
    let percent = |i: u64| (v >> (2 + 7 * i) & 0x7F) as u8;
    let color = v >> 30;
    Some(Glass {
        effect,
        tint: percent(0),
        window_tint: percent(1),
        shine: percent(2),
        grain: percent(3),
        color: (color >> 24 & 1 == 1).then_some((
            (color >> 16) as u8,
            (color >> 8) as u8,
            color as u8,
        )),
    })
}

impl Glass {
    fn tinted(self, percent: u8) -> Color {
        let (r, g, b) = self.color.unwrap_or(match self.effect {
            Effect::Frosted => FROSTED_TINT,
            _ => TINT,
        });
        // Never quite nothing: clicks go through what is.
        Color::rgba(r, g, b, (f32::from(percent) / 100.0).max(0.012))
    }

    /// The pane's own color over what is behind it.
    pub fn color(self) -> Color {
        self.tinted(self.tint)
    }

    /// The same for an app window.
    pub fn window_color(self) -> Color {
        self.tinted(self.window_tint)
    }

    /// `a` white, as strong as the shine is set.
    pub fn light(self, a: f32) -> Color {
        Color::rgba(255, 255, 255, a * f32::from(self.shine) / 50.0)
    }

    pub fn blurs(self) -> bool {
        self.effect != Effect::Clear
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_the_look() {
        assert_eq!(get(), None);
        let g = Glass {
            effect: Effect::Frosted,
            tint: 70,
            window_tint: 100,
            shine: 0,
            grain: 50,
            color: Some((255, 1, 128)),
        };
        for g in [g, Glass { color: None, ..g }] {
            set(Some(g));
            assert_eq!(get(), Some(g));
        }
        set(None);
        assert_eq!(get(), None);
    }
}
