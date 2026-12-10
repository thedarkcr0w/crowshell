//! The pictures CrowShell's themes come with: no files, shaders that draw them as big as
//! the display.

use crow_render::stage::{Draw, Gpu, Stage};
use crow_render::{Renderer, Result};

use crate::styles::full;

/// Draws the wallpaper of a theme into a file; false when there is none of that name.
pub fn write(name: &str, size: (u32, u32), path: &str) -> Result<bool> {
    let gpu = Gpu::new()?;
    let shader = match name {
        "aero" => full!(gpu, "wall_aero"),
        "luna" => full!(gpu, "wall_luna"),
        "royale" => full!(gpu, "wall_royale"),
        "graphite" => full!(gpu, "wall_graphite"),
        "clear" => full!(gpu, "wall_clear"),
        "midnight" => full!(gpu, "wall_midnight"),
        _ => return Ok(false),
    }?;
    let mut stage = Stage::picture(&gpu, size)?;
    stage.draw(None, |s| {
        let u = [0.0, s.aspect(), size.0 as f32, size.1 as f32];
        let d = Draw {
            uniforms: &u,
            ..Default::default()
        };
        s.draw(&shader, &d);
    });
    Renderer::new()?.save(&stage.pixels()?, path)?;
    Ok(true)
}
