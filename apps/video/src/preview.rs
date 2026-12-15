//! The little pictures over the seek bar: a thread of its own with a second reader of the
//! film, which decodes only key frames, in memory, near the time asked for. Only the last
//! wish counts; asleep when nothing is asked.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use crow_render::Pixels;
use crow_render::ffmpeg::{Accel, Decoder, Frame, Got, Input, Media, Scaler, Seek};
use crow_win32::Win;

/// How wide a picture is.
pub const WIDTH: u32 = 192;

#[derive(Default)]
struct Wanted {
    at: Option<f64>,
    end: bool,
    /// What was made, for the window to take.
    made: Option<(f64, Pixels)>,
}

pub struct Previews {
    slot: Arc<(Mutex<Wanted>, Condvar)>,
    stop: Arc<AtomicBool>,
}

impl Previews {
    /// For a film; `msg` is posted to `win` when a picture is made.
    pub fn new(url: &str, win: Win, msg: u32) -> Self {
        let slot: Arc<(Mutex<Wanted>, Condvar)> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (s, st, url) = (slot.clone(), stop.clone(), url.to_string());
        let _ = std::thread::Builder::new()
            .name("film previews".into())
            .spawn(move || work(&url, &s, &st, win, msg));
        Self { slot, stop }
    }

    pub fn ask(&self, at: f64) {
        let (m, cv) = &*self.slot;
        m.lock().unwrap_or_else(PoisonError::into_inner).at = Some(at);
        cv.notify_all();
    }

    pub fn take(&self) -> Option<(f64, Pixels)> {
        let (m, _) = &*self.slot;
        m.lock().unwrap_or_else(PoisonError::into_inner).made.take()
    }
}

impl Drop for Previews {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        let (m, cv) = &*self.slot;
        m.lock().unwrap_or_else(PoisonError::into_inner).end = true;
        cv.notify_all();
    }
}

fn work(url: &str, slot: &(Mutex<Wanted>, Condvar), stop: &Arc<AtomicBool>, win: Win, msg: u32) {
    let (m, cv) = slot;
    let mut opened: Option<(Input, Decoder, usize, f64, f64, f32)> = None;
    let mut scaler = Scaler::default();
    let mut frame = match Frame::new() {
        Ok(f) => f,
        Err(_) => return,
    };
    loop {
        let at = {
            let mut w = m.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if w.end {
                    return;
                }
                if let Some(a) = w.at.take() {
                    break a;
                }
                w = cv.wait(w).unwrap_or_else(PoisonError::into_inner);
            }
        };
        if opened.is_none() {
            let Ok(input) = Input::open(url, stop.clone()) else {
                return;
            };
            let Some(v) = input
                .streams()
                .into_iter()
                .find(|s| s.media == Some(Media::Video) && !s.picture)
            else {
                return;
            };
            let Ok(mut d) = Decoder::open(&input, v.index, Accel::Software { threads: 2 }) else {
                return;
            };
            d.key_frames_only();
            let sar = v.sar.map_or(1.0, |(n, d)| n as f32 / d as f32);
            let aspect = v.width.max(1) as f32 * sar / v.height.max(1) as f32;
            let (tb, start) = (input.time_base(v.index), input.start());
            opened = Some((input, d, v.index, tb, start, aspect));
        }
        let Some((input, dec, index, tb, start, aspect)) = &mut opened else {
            return;
        };
        if input.seek(at, Seek::Before).is_err() {
            continue;
        }
        dec.flush();
        let mut got = None;
        let mut packets = 0;
        while got.is_none() && packets < 600 && !stop.load(Relaxed) {
            let Ok(Some(p)) = input.read() else { break };
            if p.stream() != *index {
                continue;
            }
            packets += 1;
            if dec.send(Some(&p)).is_err() {
                continue;
            }
            if let Ok(Got::Frame) = dec.receive(&mut frame) {
                let t = frame.pts().map_or(at, |p| p as f64 * *tb - *start);
                let h = ((WIDTH as f32 / *aspect).round() as u32).clamp(16, 400);
                got = scaler.bgra(&frame, WIDTH, h).ok().map(|px| (t, px));
                frame.clear();
            }
        }
        if let Some(g) = got {
            m.lock().unwrap_or_else(PoisonError::into_inner).made = Some(g);
            win.post(msg, 0, 0);
        }
    }
}
