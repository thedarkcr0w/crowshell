//! What is behind the gadgets on a USB screen ([`crow_config::usbscreen::Backdrop`]): a
//! color, a picture (scaled, cut and darkened once, when it is chosen), or an animated GIF
//! or a film, which a thread of their own reads one picture at a time, already at the size
//! and in the part that is seen ([`crow_win32::stills`], [`crow_render::Gif`]).
//!
//! The thread and the screen's window share one picture ([`Shared`]): the thread makes the
//! next one in a buffer of its own and swaps it in; the window draws from the one that is
//! there. Two pictures at most, whatever the film. One that comes while the window is still
//! busy with the last replaces it (it is skipped), and the thread itself skips the film's
//! pictures that come sooner than the speed allows or later than they are due ([`Pace`]).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crow_config::usbscreen::{Backdrop, Fitted, Kind, fit};
use crow_render::{Pixels, Renderer};
use crow_win32::Win;
use crow_win32::stills::{Stills, Wanted};

/// A picture behind the gadgets: opaque BGRA rows of `size`, its top left corner `at` on the
/// screen (upright, as the user sees it). What is outside it is the color.
#[derive(Default)]
pub struct Frame {
    pub data: Vec<u8>,
    pub size: (u32, u32),
    pub at: (u32, u32),
}

/// What the thread of a moving background is told.
pub enum Tell {
    /// Stop on the picture that is shown (the displays sleep), or go on.
    Pause(bool),
    Quit,
}

/// The picture a thread and the window share.
pub struct Shared {
    frame: Mutex<Frame>,
    /// A picture came that the window has not drawn yet.
    fresh: AtomicBool,
}

/// The background of one screen.
pub enum Back {
    Color,
    Still(Frame),
    Moving {
        shared: Arc<Shared>,
        tx: Sender<Tell>,
    },
}

impl Drop for Back {
    fn drop(&mut self) {
        if let Back::Moving { tx, .. } = self {
            let _ = tx.send(Tell::Quit);
        }
    }
}

/// Darkens opaque BGRA pixels by `dim` percent, and makes premultiplied ones opaque over
/// `color` (`0xRRGGBB`).
pub fn settle(data: &mut [u8], color: u32, dim: u32) {
    let keep = 100 - dim.min(100);
    let c = [color as u8, (color >> 8) as u8, (color >> 16) as u8];
    let darker: [u8; 256] = std::array::from_fn(|v| (v as u32 * keep / 100) as u8);
    for p in data.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a < 255 {
            for i in 0..3 {
                p[i] = (u32::from(p[i]) + (u32::from(c[i]) * (255 - a) + 127) / 255).min(255) as u8;
            }
            p[3] = 255;
        }
        if keep < 100 {
            for v in &mut p[..3] {
                *v = darker[*v as usize];
            }
        }
    }
}

impl Back {
    /// The background `b` on a screen of `size` (upright). `post`: the window, message and
    /// `wparam` posted when a moving one has a new picture. A file that can't be read is the
    /// color, and why is said.
    pub fn load(
        r: &Renderer,
        b: &Backdrop,
        size: (u32, u32),
        post: Option<(Win, u32, usize)>,
    ) -> (Self, Option<String>) {
        let Some(kind) = b.kind() else {
            return (Back::Color, None);
        };
        if !Path::new(&b.file).is_file() {
            return (
                Back::Color,
                Some(format!("Background not found: {}", b.file)),
            );
        }
        let still = |r: &Renderer| -> crow_render::Result<Frame> {
            let full = r.file_image_size(&b.file)?;
            let f = fit(full, size, b.fit);
            let photo = r.decode_photo(&b.file, f.scaled, 0)?;
            let mut data = Vec::new();
            r.resized_part(&photo.pixels, f.scaled, f.crop, &mut data)?;
            settle(&mut data, b.color, b.dim);
            Ok(Frame {
                data,
                size: (f.crop.2, f.crop.3),
                at: f.at,
            })
        };
        let moving = match kind {
            Kind::Picture => false,
            Kind::Film => true,
            Kind::Gif => r.open_gif(&b.file).is_ok_and(|g| g.frames() > 1),
        };
        if !moving {
            return match still(r) {
                Ok(f) => (Back::Still(f), None),
                Err(e) => (
                    Back::Color,
                    Some(format!("Background not read: {}", e.message())),
                ),
            };
        }
        let shared = Arc::new(Shared {
            frame: Mutex::new(Frame::default()),
            fresh: AtomicBool::new(false),
        });
        let (tx, rx) = channel();
        let (b, s) = (b.clone(), shared.clone());
        let spawned = std::thread::Builder::new()
            .name("usb-screen-background".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta();
                let tell = |s: &Shared| {
                    if !s.fresh.swap(true, Ordering::AcqRel)
                        && let Some((win, msg, w)) = post
                    {
                        win.post(msg, w, 0);
                    }
                };
                let r = match kind {
                    Kind::Film => film(&b, size, &s, &rx, tell),
                    _ => gif(&b, size, &s, &rx, tell),
                };
                if let Err(e) = r {
                    eprintln!("USB screen background stopped: {e}");
                }
            });
        match spawned {
            Ok(_) => (Back::Moving { shared, tx }, None),
            Err(e) => (Back::Color, Some(format!("Background not started: {e}"))),
        }
    }

    /// Whether it moves.
    pub fn moves(&self) -> bool {
        matches!(self, Back::Moving { .. })
    }

    /// A new picture came since the last time this was asked.
    pub fn fresh(&self) -> bool {
        match self {
            Back::Moving { shared, .. } => shared.fresh.swap(false, Ordering::AcqRel),
            _ => false,
        }
    }

    /// Stops on the picture that is shown, or goes on.
    pub fn pause(&self, p: bool) {
        if let Back::Moving { tx, .. } = self {
            let _ = tx.send(Tell::Pause(p));
        }
    }

    /// Lets `f` draw with the picture there is (none: the color alone).
    pub fn with<R>(&self, f: impl FnOnce(Option<&Frame>) -> R) -> R {
        match self {
            Back::Color => f(None),
            Back::Still(frame) => f(Some(frame)),
            Back::Moving { shared, .. } => {
                let held = shared.frame.lock().unwrap_or_else(|p| p.into_inner());
                f((!held.data.is_empty()).then_some(&*held))
            }
        }
    }
}

/// Which of a film's pictures are shown, by the clock: none sooner than `fps` allows, none that
/// is late already (a newer one is due); when the film can't be read as fast as it plays, it
/// goes on more slowly from where it is rather than showing nothing (pure).
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    gap: f64,
    /// The film's time from which the next may be shown.
    next: f64,
    /// Wall-clock seconds at the film's start.
    offset: f64,
}

/// More behind than this, the film goes on from where it is.
const LATE: f64 = 0.5;

impl Pace {
    pub fn new(fps: u32) -> Self {
        Self {
            gap: 1.0 / f64::from(fps.clamp(1, 60)),
            next: 0.0,
            offset: 0.0,
        }
    }

    /// The film begins (again) now, at `wall` seconds.
    pub fn start(&mut self, wall: f64) {
        self.offset = wall;
        self.next = 0.0;
    }

    /// Goes on at the film's `at` after a pause, now at `wall`.
    pub fn resume(&mut self, at: f64, wall: f64) {
        self.offset = wall - at;
    }

    /// A picture at `at` seconds of the film, read at `wall`: shown or skipped.
    pub fn show(&mut self, at: f64, wall: f64) -> bool {
        if wall - self.offset - at > LATE {
            self.offset = wall - at;
        }
        let clock = wall - self.offset;
        if at + 1e-4 < self.next || at + self.gap <= clock {
            return false;
        }
        self.next = at + self.gap;
        true
    }

    /// How long to wait at `wall` before the picture at `at` is due.
    pub fn wait(&self, at: f64, wall: f64) -> Duration {
        Duration::from_secs_f64((at + self.offset - wall).clamp(0.0, 10.0))
    }
}

/// What the thread does between pictures: waits `d`, while it hears what it is told; false
/// when it is to end.
fn wait(rx: &Receiver<Tell>, d: Duration, paused: &mut bool) -> bool {
    let mut until = Instant::now() + d;
    loop {
        let now = Instant::now();
        let r = if *paused {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else if now >= until {
            return true;
        } else {
            rx.recv_timeout(until - now)
        };
        match r {
            Ok(Tell::Quit) | Err(RecvTimeoutError::Disconnected) => return false,
            Ok(Tell::Pause(p)) => {
                if *paused && !p {
                    until = Instant::now();
                }
                *paused = p;
            }
            Err(RecvTimeoutError::Timeout) => return true,
        }
    }
}

/// Swaps a new picture in; the one it replaces is the next buffer.
fn publish(s: &Shared, work: &mut Frame, tell: &impl Fn(&Shared)) {
    {
        let mut held = s.frame.lock().unwrap_or_else(|p| p.into_inner());
        std::mem::swap(&mut *held, work);
    }
    tell(s);
}

/// Whether to decode with the graphics card where Windows can without a device of ours.
fn hardware() -> bool {
    std::env::var_os("CROWSHELL_USBSCREEN_SOFTWARE").is_none()
}

fn film(
    b: &Backdrop,
    size: (u32, u32),
    s: &Shared,
    rx: &Receiver<Tell>,
    tell: impl Fn(&Shared),
) -> crow_win32::Result<()> {
    let mut placed = None::<Fitted>;
    let mut stills = Stills::open(Path::new(&b.file), hardware(), |src| {
        let f = fit(src, size, b.fit);
        placed = Some(f);
        Wanted {
            scaled: f.scaled,
            crop: f.crop,
        }
    })?;
    let at = placed.map_or((0, 0), |f| f.at);
    let mut work = Frame::default();
    let begun = Instant::now();
    let wall = || begun.elapsed().as_secs_f64();
    let mut pace = Pace::new(b.fps);
    pace.start(wall());
    let (mut paused, mut last) = (false, 0.0);
    loop {
        let Some(t) = stills.next()? else {
            if !b.looped {
                // It stays on its last picture.
                while wait(rx, Duration::from_secs(3600), &mut paused) {}
                return Ok(());
            }
            stills.rewind()?;
            pace.start(wall());
            continue;
        };
        if !pace.show(t, wall()) {
            continue;
        }
        stills.copy(&mut work.data)?;
        settle(&mut work.data, b.color, b.dim);
        (work.size, work.at) = (stills.size, at);
        let was_paused = paused;
        if !wait(rx, pace.wait(t, wall()), &mut paused) {
            return Ok(());
        }
        if was_paused || paused {
            pace.resume(last, wall());
        }
        publish(s, &mut work, &tell);
        last = t;
        if paused && !wait(rx, Duration::ZERO, &mut paused) {
            return Ok(());
        }
    }
}

fn gif(
    b: &Backdrop,
    size: (u32, u32),
    s: &Shared,
    rx: &Receiver<Tell>,
    tell: impl Fn(&Shared),
) -> crow_render::Result<()> {
    let r = Renderer::new()?;
    let mut g = r.open_gif(&b.file)?;
    let f = fit(g.size(), size, b.fit);
    let mut work = Frame::default();
    let begun = Instant::now();
    let wall = || begun.elapsed().as_secs_f64();
    let mut pace = Pace::new(b.fps);
    pace.start(wall());
    let (mut at, mut paused) = (0.0, false);
    loop {
        let Some(ms) = g.step(&r)? else {
            if !b.looped {
                while wait(rx, Duration::from_secs(3600), &mut paused) {}
                return Ok(());
            }
            g.rewind();
            at = 0.0;
            pace.start(wall());
            continue;
        };
        let t = at;
        at += f64::from(ms) / 1000.0;
        if !pace.show(t, wall()) {
            continue;
        }
        r.resized_part(g.canvas(), f.scaled, f.crop, &mut work.data)?;
        settle(&mut work.data, b.color, b.dim);
        (work.size, work.at) = ((f.crop.2, f.crop.3), f.at);
        let was_paused = paused;
        if !wait(rx, pace.wait(t, wall()), &mut paused) {
            return Ok(());
        }
        if was_paused || paused {
            pace.resume(t, wall());
        }
        publish(s, &mut work, &tell);
    }
}

/// The background as it is on a screen of `size` (upright), the first picture of one that
/// moves: Settings' preview. Why it is the color alone, when it is.
pub fn still_of(r: &Renderer, b: &Backdrop, size: (u32, u32)) -> (Pixels, Option<String>) {
    let (back, why) = Back::load(r, b, size, None);
    let mut first = None;
    for _ in 0..40 {
        back.with(|f| {
            first = f.map(|f| (f.data.clone(), f.size, f.at));
        });
        if first.is_some() || !back.moves() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut out = vec![0u8; size.0 as usize * size.1 as usize * 4];
    let c = b.color;
    for p in out.as_chunks_mut::<4>().0 {
        *p = [c as u8, (c >> 8) as u8, (c >> 16) as u8, 255];
    }
    if let Some((data, (w, h), (x, y))) = first {
        for row in 0..h.min(size.1.saturating_sub(y)) {
            let n = w.min(size.0.saturating_sub(x)) as usize * 4;
            let d = ((row + y) * size.0 + x) as usize * 4;
            let s = (row * w) as usize * 4;
            out[d..d + n].copy_from_slice(&data[s..s + n]);
        }
    }
    let p = Pixels {
        width: size.0,
        height: size.1,
        data: out,
    };
    (p, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn films_keep_their_pace() {
        // A film of 30 pictures a second, shown at 15, read as fast as it is due.
        let mut p = Pace::new(15);
        p.start(0.0);
        let shown: Vec<bool> = (0..30)
            .map(|i| p.show(i as f64 / 30.0, i as f64 / 30.0))
            .collect();
        assert_eq!(shown.iter().filter(|s| **s).count(), 15);
        assert!(shown[0] && !shown[1] && shown[2]);
        // Read ahead of the clock: shown, and waited for.
        let mut p = Pace::new(15);
        p.start(10.0);
        assert!(p.show(0.5, 10.1));
        assert!((p.wait(0.5, 10.1).as_secs_f64() - 0.4).abs() < 1e-6);
        // Late by more than a picture: skipped, a newer one is due.
        let mut p = Pace::new(10);
        p.start(0.0);
        assert!(p.show(0.0, 0.0));
        assert!(!p.show(0.1, 0.35));
        assert!(p.show(0.3, 0.35));
    }

    #[test]
    fn a_slow_film_goes_on_from_where_it_is() {
        // Every picture takes 0.2 s to read, the film has 25 a second: nothing would ever be
        // on time; it goes on from where it is instead.
        let mut p = Pace::new(15);
        p.start(0.0);
        let mut shown = 0;
        for i in 0..100 {
            if p.show(i as f64 / 25.0, i as f64 * 0.2) {
                shown += 1;
            }
        }
        assert!(shown >= 3, "{shown}");
        // After a pause it goes on where it stopped.
        let mut p = Pace::new(15);
        p.start(0.0);
        assert!(p.show(1.0, 1.0));
        p.resume(1.0, 100.0);
        assert!(p.show(1.1, 100.1));
        assert!(p.wait(1.2, 100.1) > Duration::from_millis(50));
    }

    /// The first picture of a background, waited for (a moving one's comes from its thread).
    fn first(back: &Back) -> Option<((u32, u32), (u32, u32), usize)> {
        for _ in 0..100 {
            let got = back.with(|f| f.map(|f| (f.size, f.at, f.data.len())));
            if got.is_some() {
                return got;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    #[test]
    fn backgrounds_come_at_the_screens_size() {
        let _com = crow_win32::com::init_mta();
        let r = Renderer::new().unwrap();
        let dir = std::env::temp_dir().join(format!("crow-backdrop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = |n: &str| dir.join(n).to_string_lossy().into_owned();
        let solid = |w: u32, h: u32, c: [u8; 4]| Pixels {
            width: w,
            height: h,
            data: c.repeat((w * h) as usize),
        };
        let screen = (100, 30);
        // A picture, fit: bars beside it.
        r.save(&solid(40, 40, [0, 0, 255, 255]), &path("p.png"))
            .unwrap();
        let b = Backdrop {
            file: path("p.png"),
            fit: crow_config::usbscreen::Fit::Fit,
            ..Default::default()
        };
        let (back, why) = Back::load(&r, &b, screen, None);
        assert!(why.is_none() && !back.moves());
        assert_eq!(first(&back), Some(((30, 30), (35, 0), 30 * 30 * 4)));
        // A GIF that moves, filling the screen.
        r.write_gif(
            &[
                solid(40, 20, [0, 0, 255, 255]),
                solid(40, 20, [255, 0, 0, 255]),
            ],
            &path("g.gif"),
        )
        .unwrap();
        let b = Backdrop {
            file: path("g.gif"),
            ..Default::default()
        };
        let (back, why) = Back::load(&r, &b, screen, None);
        assert!(why.is_none() && back.moves());
        assert_eq!(first(&back), Some(((100, 30), (0, 0), 100 * 30 * 4)));
        back.pause(true);
        drop(back);
        // A film, where Windows can make one.
        let film = dir.join("f.mp4");
        let made = crow_win32::stills::write_film(&film, (64, 48), 30, 30, |_| {
            [0, 160, 0, 255].repeat(64 * 48)
        });
        if made.is_ok() {
            let b = Backdrop {
                file: film.to_string_lossy().into_owned(),
                dim: 50,
                ..Default::default()
            };
            let (back, why) = Back::load(&r, &b, screen, None);
            assert!(why.is_none() && back.moves());
            assert_eq!(first(&back), Some(((100, 30), (0, 0), 100 * 30 * 4)));
            // Darkened by half: green near 80, never above.
            let g = back.with(|f| f.map(|f| f.data[1])).unwrap();
            assert!((60..=90).contains(&g), "{g}");
        }
        // A file that isn't there is the color, and it is said.
        let b = Backdrop {
            file: path("none.png"),
            ..Default::default()
        };
        let (back, why) = Back::load(&r, &b, screen, None);
        assert!(matches!(back, Back::Color) && why.is_some_and(|w| w.contains("not found")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backgrounds_settle_over_the_color() {
        // See-through red over blue, then a third darker.
        let mut px = vec![0, 0, 128, 128, 10, 20, 30, 255];
        settle(&mut px, 0x0000FF, 0);
        assert_eq!(px[..4], [127, 0, 128, 255]);
        settle(&mut px, 0, 50);
        assert_eq!(px[..4], [63, 0, 64, 255]);
        assert_eq!(px[4..], [5, 10, 15, 255]);
    }
}
