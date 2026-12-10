//! What variables say about a `--snapshot` of Settings, Tasks or Manage.

use std::env;

/// `CROWSHELL_SNAPSHOT_SIZE=900x500`: how big the window is (DIPs), if not `usual`.
pub fn size(usual: (f32, f32)) -> (f32, f32) {
    env::var("CROWSHELL_SNAPSHOT_SIZE")
        .ok()
        .and_then(|v| size_of(&v))
        .unwrap_or(usual)
}

fn size_of(v: &str) -> Option<(f32, f32)> {
    let (w, h) = v.split_once('x')?;
    let one = |s: &str| s.parse().ok().filter(|n| (1.0..=8000.0).contains(n));
    Some((one(w)?, one(h)?))
}

/// The user's accent color (or `CROWSHELL_SNAPSHOT_ACCENT=ff8800`). Whether the window is drawn
/// solid: not with `CROWSHELL_SNAPSHOT_GLASS`.
pub fn looks() -> bool {
    crate::glass::load();
    if let Ok(v) = env::var("CROWSHELL_SNAPSHOT_ACCENT")
        && let Ok(n) = u32::from_str_radix(&v, 16)
    {
        crow_render::accent::set(Some(((n >> 16) as u8, (n >> 8) as u8, n as u8)));
    }
    env::var_os("CROWSHELL_SNAPSHOT_GLASS").is_none()
}

#[cfg(test)]
mod tests {
    use super::size_of;

    #[test]
    fn sizes() {
        assert_eq!(size_of("900x500"), Some((900.0, 500.0)));
        for bad in ["", "900", "x", "0x5", "ax5", "1e9x5", "NaNx5"] {
            assert_eq!(size_of(bad), None, "{bad}");
        }
    }
}
