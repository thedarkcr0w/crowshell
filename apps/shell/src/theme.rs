//! Visual tokens. Values follow Lucent's dock design (spec §3 design direction; Lucent
//! `src/index.css` `:root`), translated from CSS pixels to DIPs one to one.

use crow_render::Color;

pub const FONT: &str = "Segoe UI Variable Text";
pub const FONT_DISPLAY: &str = "Segoe UI Variable Display";
/// Windows 11's icon font (falls back through DirectWrite if missing).
pub const FONT_ICONS: &str = "Segoe Fluent Icons";

/// Bar height and inner padding: tiles are `BAR_H - 2 * PAD_Y` tall.
pub const BAR_H: f32 = 48.0;
pub const PAD_Y: f32 = 5.0;
pub const PAD_X: f32 = 5.0;
pub const GAP: f32 = 6.0;
pub const TILE: f32 = BAR_H - 2.0 * PAD_Y;
pub const ICON: f32 = 28.0;
pub const RADIUS: f32 = 22.0;
pub const CARD_RADIUS: f32 = 15.0;
pub const TILE_RADIUS: f32 = 12.0;

/// Space between the bar and its reserved band's edges; the band is `BAR_H + 2 * EDGE`.
pub const EDGE: f32 = 8.0;
/// Room left and right of the bar for its shadow (the window is wider than the bar).
pub const SHADOW_X: f32 = 24.0;

pub const SURFACE: Color = Color::rgba(22, 22, 26, 0.72);
/// Surface when no glass backdrop is available: denser, so busy content behind stays calm.
pub const SURFACE_SOLID: Color = Color::rgba(24, 24, 28, 0.94);
pub const HIGHLIGHT: Color = Color::rgba(255, 255, 255, 0.06);
pub const BORDER: Color = Color::rgba(255, 255, 255, 0.14);
pub const CARD: Color = Color::rgba(255, 255, 255, 0.07);
pub const CARD_HOVER: Color = Color::rgba(255, 255, 255, 0.12);
pub const CARD_PRESSED: Color = Color::rgba(255, 255, 255, 0.05);
pub const TEXT: Color = Color::rgba(245, 245, 247, 1.0);
pub const MUTED: Color = Color::rgba(235, 235, 245, 0.62);
pub const FAINT: Color = Color::rgba(235, 235, 245, 0.34);
pub const ACCENT: Color = Color::rgba(10, 132, 255, 1.0);
pub const RED: Color = Color::rgba(255, 69, 58, 1.0);
pub const MENU: Color = Color::rgba(28, 28, 32, 0.94);
pub const SHADOW: Color = Color::rgba(0, 0, 0, 0.40);

/// Start tile logo: the Windows 11 mark, four squares under one diagonal blue gradient,
/// sized like the stock taskbar's Start button glyph.
pub const START_LOGO_SQUARE: f32 = 9.0;
pub const START_LOGO_GAP: f32 = 2.0;
pub const START_LOGO_LIGHT: Color = Color::rgba(93, 206, 255, 1.0);
pub const START_LOGO_DARK: Color = Color::rgba(0, 104, 212, 1.0);

/// Gaussian blur of the glass, in DIPs (Lucent: `blur(28px) saturate(180%)`; a little less
/// blur reads better without its live refraction).
pub const GLASS_BLUR: f32 = 20.0;
pub const GLASS_SATURATION: f32 = 1.8;
