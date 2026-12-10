//! Aero-glass: whether surfaces are see-through, and how. One setting for the whole process
//! (`crow_ui::glass` reads it from the user's settings).

use core::sync::atomic::{AtomicU16, Ordering};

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
    /// How much the pane is tinted, in percent: 0 is nearly invisible, 100 nearly solid.
    pub tint: u8,
}

/// 0 is off; otherwise the effect in the low byte and the tint in the high one.
static LOOK: AtomicU16 = AtomicU16::new(0);

pub fn set(look: Option<Glass>) {
    let v = look.map_or(0, |g| {
        let e = match g.effect {
            Effect::Clear => 1,
            Effect::Blurry => 2,
            Effect::Frosted => 3,
        };
        e | u16::from(g.tint.min(100)) << 8
    });
    LOOK.store(v, Ordering::Relaxed);
}

pub fn get() -> Option<Glass> {
    let v = LOOK.load(Ordering::Relaxed);
    let effect = match v & 0xFF {
        1 => Effect::Clear,
        2 => Effect::Blurry,
        3 => Effect::Frosted,
        _ => return None,
    };
    Some(Glass {
        effect,
        tint: (v >> 8) as u8,
    })
}

impl Glass {
    /// The pane's own color over what is behind it.
    pub fn color(self) -> Color {
        let a = 0.06 + 0.86 * f32::from(self.tint) / 100.0;
        match self.effect {
            Effect::Frosted => Color::rgba(50, 55, 66, a),
            _ => Color::rgba(14, 20, 30, a),
        }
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
        };
        set(Some(g));
        assert_eq!(get(), Some(g));
        set(None);
        assert_eq!(get(), None);
    }
}
