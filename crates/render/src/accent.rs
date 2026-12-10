//! The user's accent color, for the whole process (`crow_ui::glass::load` reads it from the
//! settings). [`Color::accent`](crate::Color::accent) stands for it until something is drawn,
//! so constants made of it follow when it changes.

use core::sync::atomic::{AtomicU32, Ordering};

/// CrowShell's blue.
pub const DEFAULT: (u8, u8, u8) = (10, 132, 255);

/// The red of a color that is the accent color.
pub(crate) const MARK: f32 = -1.0;

static NOW: AtomicU32 = AtomicU32::new(pack(DEFAULT));

const fn pack((r, g, b): (u8, u8, u8)) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

/// Dark enough for white text on it, and light enough to be seen on the dark of a window: a
/// switch that is on, a slider, the frame of what is typed in.
fn readable((r, g, b): (u8, u8, u8)) -> (u8, u8, u8) {
    const LEAST: f32 = 96.0;
    const MOST: f32 = 168.0;
    let light = 0.30 * f32::from(r) + 0.59 * f32::from(g) + 0.11 * f32::from(b);
    if light < LEAST {
        let k = (LEAST - light) / (255.0 - light);
        let part = |v: u8| (f32::from(v) + (255.0 - f32::from(v)) * k) as u8;
        return (part(r), part(g), part(b));
    }
    let k = (MOST / light.max(1.0)).min(1.0);
    let part = |v: u8| (f32::from(v) * k) as u8;
    (part(r), part(g), part(b))
}

/// `None`: CrowShell's own.
pub fn set(color: Option<(u8, u8, u8)>) {
    let c = color.map_or(DEFAULT, readable);
    NOW.store(pack(c), Ordering::Relaxed);
}

pub fn get() -> (u8, u8, u8) {
    let v = NOW.load(Ordering::Relaxed);
    ((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;

    #[test]
    fn constants_follow_it() {
        const HALF: Color = Color::accent(1.0).with_alpha(0.5);
        assert_eq!(HALF.resolved(), Color::rgba(10, 132, 255, 0.5));
        set(Some((235, 61, 61)));
        assert_eq!(HALF.resolved(), Color::rgba(235, 61, 61, 0.5));
        assert_eq!(get(), (235, 61, 61));
        let white = Color::rgba(255, 255, 255, 1.0);
        let mixed = HALF.over(white);
        assert!(mixed.r > 0.85 && mixed.g < 0.7 && mixed.a == 1.0);
        // White text is read on any.
        set(Some((255, 255, 0)));
        assert!(get().0 < 200);
        // And none is lost in the dark.
        set(Some((0, 0, 0)));
        assert!(get().0 > 90 && get().0 == get().2);
        set(Some((0, 0, 255)));
        assert!(get().2 == 255 && get().0 < 90);
        set(None);
        assert_eq!(get(), DEFAULT);
        assert_eq!(white.resolved(), white);
    }
}
