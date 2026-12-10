//! The appear animation of the shell's pop-up panels: a short fade in while the panel rises a
//! few pixels into place, as macOS and Windows 11 flyouts do.
//!
//! It changes only the layered window's opacity and position ([`LayeredSurface::present`]),
//! so a step costs one `UpdateLayeredWindow` and no drawing. A one-shot animation timer runs
//! for [`DURATION`] and is killed when the panel settles or hides (AGENTS.md: bounded timers).

use std::time::{Duration, Instant};

use crow_render::LayeredSurface;
use crow_win32::{Win, dpi};

/// Timer id for the animation; distinct from the panels' own timers.
pub const TIMER: usize = 0xA77E;
const DURATION: Duration = Duration::from_millis(180);
/// Steps a little faster than a 60 Hz frame; Windows rounds timers to its tick anyway.
const STEP_MS: u32 = 10;
/// How far below its place the panel starts, in DIPs.
const RISE: f32 = 10.0;

#[derive(Default)]
pub struct Appear {
    start: Option<Instant>,
    /// The dock is at the top: the panel comes down from it.
    down: bool,
}

/// Ease-out cubic: fast at first, settling gently.
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Opacity and downward offset (physical pixels) at `t` (0..=1) of the animation.
fn at(t: f32, dpi: u32) -> (u8, i32) {
    let e = ease(t);
    let alpha = (e * 255.0).round().clamp(0.0, 255.0) as u8;
    let dy = dpi::to_px(RISE * (1.0 - e), dpi);
    (alpha, dy)
}

impl Appear {
    /// Starts the animation; call right before the first frame is drawn and the window shown.
    /// Turned off with the user's "Animation effects" setting off (SPI_GETCLIENTAREAANIMATION).
    pub fn begin(&mut self, win: Win, edge: crow_config::Edge) {
        self.down = edge == crow_config::Edge::Top;
        if !crow_win32::access::animations() {
            self.start = None;
            return;
        }
        self.start = Some(Instant::now());
        win.set_timer(TIMER, STEP_MS);
    }

    /// Stops it (the panel hid); the next frame is fully opaque and in place.
    pub fn stop(&mut self, win: Win) {
        if self.start.take().is_some() {
            win.kill_timer(TIMER);
        }
    }

    /// The opacity and offset to present with now.
    pub fn state(&self, dpi: u32) -> (u8, i32) {
        match self.start {
            Some(s) => {
                let (alpha, dy) = at(s.elapsed().as_secs_f32() / DURATION.as_secs_f32(), dpi);
                (alpha, if self.down { -dy } else { dy })
            }
            None => (255, 0),
        }
    }

    /// One animation step (on [`TIMER`]): presents the last frame with the new opacity and
    /// offset; at the end, settles and kills the timer.
    pub fn tick(&mut self, win: Win, surface: Option<&mut LayeredSurface>) {
        let done = self.start.is_none_or(|s| s.elapsed() >= DURATION);
        if done {
            self.stop(win);
        }
        if let Some(s) = surface {
            let (alpha, dy) = self.state(win.dpi());
            s.set_presentation(alpha, dy);
            if let Err(e) = s.present() {
                eprintln!("appear: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_clear_and_low_and_ends_opaque_in_place() {
        assert_eq!(at(0.0, 96), (0, 10));
        assert_eq!(at(1.0, 96), (255, 0));
        let (a, dy) = at(0.5, 96);
        assert!(
            a > 200 && dy <= 2,
            "ease-out is mostly there by half time: {a} {dy}"
        );
        assert_eq!(at(2.0, 96), (255, 0));
    }
}
