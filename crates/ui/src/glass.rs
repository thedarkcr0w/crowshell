//! Aero-glass in app windows: the user's setting, and the backdrop that goes with it.

use std::cell::Cell;
use std::sync::OnceLock;

use crow_config::{GlassEffect, Settings};
use crow_render::glass::{self, Effect, Glass};
use crow_render::{Canvas, Rect};
use crow_win32::Win;
use crow_win32::dwm::{self, Backdrop};

/// Reads the setting (and the accent color) for everything this process draws from now on.
/// Battery saver turns the glass off, as it does Windows' own transparency.
pub fn load() -> Option<Glass> {
    let s = Settings::load();
    crow_render::accent::set(s.accent);
    let look = (s.aero_glass && !crow_win32::power::status().saver).then_some(Glass {
        effect: match s.glass_effect {
            GlassEffect::Clear => Effect::Clear,
            GlassEffect::Blurry => Effect::Blurry,
            GlassEffect::Frosted => Effect::Frosted,
        },
        tint: s.glass_tint,
        window_tint: s.glass_window_tint,
        shine: s.glass_shine,
        grain: s.glass_grain,
        color: s.glass_color,
    });
    glass::set(look);
    look
}

/// Gives an app window its backdrop: Mica, or glass as set. False when Windows has none, and
/// the window must be drawn solid.
pub fn dress(win: Win) -> bool {
    let kind = match load().map(|g| g.effect) {
        None => Backdrop::Mica,
        Some(Effect::Clear) => Backdrop::Clear,
        Some(Effect::Blurry) => Backdrop::Blur,
        Some(Effect::Frosted) => Backdrop::Acrylic,
    };
    thread_local! {
        static WORN: Cell<Option<(crow_win32::Hwnd, Backdrop, bool)>> = const { Cell::new(None) };
    }
    if let Some((h, k, ok)) = WORN.get()
        && (h, k) == (win.hwnd(), kind)
    {
        return ok; // only the tint changed
    }
    let ok = dwm::set_backdrop(win.hwnd(), kind).is_ok()
        || dwm::set_backdrop(win.hwnd(), Backdrop::Mica).is_ok();
    win.set_look_active(kind == Backdrop::Acrylic);
    WORN.set(Some((win.hwnd(), kind, ok)));
    ok
}

/// The message that says the settings changed, posted to every window of CrowShell's.
pub fn changed() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| crow_win32::msg::register(crow_config::CHANGED_MESSAGE))
}

/// Tells every window of CrowShell's that the settings changed.
pub fn tell() {
    crow_win32::toplevel::tell_crowshell(changed());
}

/// The light along the top of a window of Aero-glass.
pub fn sheen(c: &mut Canvas<'_>) {
    const H: f32 = 44.0;
    if let Some(g) = glass::get() {
        let r = Rect::new(0.0, 0.0, c.size().0, H);
        c.fill_round_rect_vgradient(r, 0.0, g.light(0.12), g.light(0.0));
    }
}
