//! The screen savers, each a [`Style`] that draws one frame after the other on a stage.

use std::rc::Rc;

use crow_config::saver::Saver;
use crow_render::stage::{Draw, Gpu, Shader, Stage};
use crow_render::{Color, Pixels, Renderer, Result};

use crate::math::Dice;
use crate::{bubbles, photos, pipes, ribbons, stars, text};

/// What a style is made for.
pub struct World<'a> {
    pub gpu: &'a Rc<Gpu>,
    pub renderer: &'a Renderer,
    pub saver: &'a Saver,
    /// Where chance begins: another place for each display and each time.
    pub seed: u64,
    /// The screen, in pixels.
    pub size: (u32, u32),
    /// What was on it.
    pub behind: Option<Pixels>,
}

impl World<'_> {
    /// Usually 1; from a quarter to three times as fast.
    pub fn speed(&self) -> f32 {
        2f32.powf((f32::from(self.saver.speed) - 50.0) / 28.0)
    }

    /// From `few` to `many`, as many as the user wants.
    pub fn amount(&self, few: f32, many: f32) -> f32 {
        few + (many - few) * f32::from(self.saver.amount) / 100.0
    }

    pub fn dice(&self) -> Dice {
        Dice::new(self.seed)
    }
}

pub trait Style {
    /// Draws the frame `t` seconds after the beginning, `dt` after the last one.
    fn frame(&mut self, stage: &mut Stage, t: f32, dt: f32);
}

/// How many pixels of the screen's a style draws, by width: the soft ones need few.
pub fn scale(style: &str) -> f32 {
    match style {
        "aurora" => 0.6,
        _ => 1.0,
    }
}

pub fn make(w: &World<'_>) -> Result<Box<dyn Style>> {
    Ok(match w.saver.style.as_str() {
        "bubbles" => Box::new(bubbles::Bubbles::new(w)?),
        "ribbons" => Box::new(ribbons::Ribbons::new(w)?),
        "pipes" => Box::new(pipes::Pipes::new(w)?),
        "starfield" => Box::new(stars::Stars::new(w)?),
        "mystify" => Box::new(stars::Mystify::new(w)?),
        "text" => Box::new(text::Text::new(w)?),
        "photos" => Box::new(photos::Photos::new(w)?),
        "blank" => Box::new(Blank),
        _ => Box::new(Aurora::new(w)?),
    })
}

/// A shader of a file in `hlsl`, over everything.
macro_rules! full {
    ($gpu:expr, $file:literal) => {
        $gpu.shader(
            concat!(
                include_str!("hlsl/common.hlsl"),
                include_str!("hlsl/full.hlsl"),
                include_str!(concat!("hlsl/", $file, ".hlsl"))
            ),
            &[],
        )
    };
}
/// A shader of a file in `hlsl`, for triangles.
macro_rules! solid {
    ($gpu:expr, $file:literal, $attributes:expr) => {
        $gpu.shader(
            concat!(
                include_str!("hlsl/common.hlsl"),
                include_str!(concat!("hlsl/", $file, ".hlsl"))
            ),
            $attributes,
        )
    };
}
pub(crate) use {full, solid};

struct Aurora {
    shader: Shader,
    start: f32,
    speed: f32,
    strong: f32,
}

impl Aurora {
    fn new(w: &World<'_>) -> Result<Self> {
        Ok(Self {
            shader: full!(w.gpu, "aurora")?,
            start: w.dice().range(0.0, 300.0),
            speed: w.speed(),
            strong: w.amount(0.4, 1.6),
        })
    }
}

impl Style for Aurora {
    fn frame(&mut self, stage: &mut Stage, t: f32, _: f32) {
        let light = self.strong * (t / 2.0).min(1.0);
        stage.draw(None, |s| {
            let u = [self.start + t * self.speed, s.aspect(), light];
            let d = Draw {
                uniforms: &u,
                ..Default::default()
            };
            s.draw(&self.shader, &d);
        });
    }
}

/// Nothing at all.
struct Blank;

impl Style for Blank {
    fn frame(&mut self, stage: &mut Stage, _: f32, _: f32) {
        stage.draw(Some(Color::rgba(0, 0, 0, 1.0)), |_| ());
    }
}

/// Corners of two triangles that fill a quad: top left, top right, bottom left, bottom right.
pub fn quad<const N: usize>(out: &mut Vec<f32>, c: [[f32; N]; 4]) {
    for i in [0, 1, 2, 2, 1, 3] {
        out.extend(c[i]);
    }
}
