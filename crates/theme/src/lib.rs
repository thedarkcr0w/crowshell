//! Visual tokens shared by every CrowShell surface. Values follow Lucent's design (spec §3
//! design direction; Lucent `src/index.css` `:root`), CSS pixels taken as DIPs one to one.
//!
//! Shell surfaces (dock, launcher, menus) use the top-level tokens; app windows over Mica use
//! [`window`], which is a little quieter because Mica already tints the window.

#![forbid(unsafe_code)]

use crow_render::Color;

pub const FONT: &str = "Segoe UI Variable Text";
pub const FONT_DISPLAY: &str = "Segoe UI Variable Display";
/// Windows 11's icon font (falls back through DirectWrite if missing).
pub const FONT_ICONS: &str = "Segoe Fluent Icons";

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
/// What is chosen, switched on or to be clicked: the user's accent color (Settings > Themes),
/// CrowShell's blue if there is none. It is looked up when something is drawn.
pub const ACCENT: Color = Color::accent(1.0);
pub const RED: Color = Color::rgba(255, 69, 58, 1.0);
pub const GREEN: Color = Color::rgba(48, 209, 88, 1.0);
pub const AMBER: Color = Color::rgba(255, 179, 64, 1.0);
pub const PURPLE: Color = Color::rgba(191, 90, 242, 1.0);
pub const MENU: Color = Color::rgba(28, 28, 32, 0.94);
pub const SHADOW: Color = Color::rgba(0, 0, 0, 0.40);

/// Tokens for app windows drawn over a Mica backdrop (Files, Tasks).
pub mod window {
    use crow_render::Color;

    pub const CARD: Color = Color::rgba(255, 255, 255, 0.06);
    pub const CARD_HOVER: Color = Color::rgba(255, 255, 255, 0.10);
    pub const SELECTED: Color = Color::accent(0.28);
    pub const BORDER: Color = Color::rgba(255, 255, 255, 0.10);
    /// Base tint over Mica, and the opaque base when Mica is unavailable.
    pub const BASE_MICA: Color = Color::rgba(20, 20, 24, 0.35);
    pub const BASE_OPAQUE: Color = Color::rgba(28, 28, 32, 1.0);
    /// The window's background over its backdrop: [`BASE_MICA`], or Aero-glass's own tint.
    pub fn base() -> Color {
        crow_render::glass::get().map_or(BASE_MICA, |g| g.window_color())
    }

    pub const SIDEBAR_TINT: Color = Color::rgba(0, 0, 0, 0.18);
}
