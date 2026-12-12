//! Workers that decode pictures and make thumbnails. The window says what it wants now; that
//! replaces whatever had not been started, so flipping through a folder never waits for the
//! pictures already passed.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex};

use crow_render::{AnimationFrame, Photo, Pixels, Renderer};
use crow_win32::shell::Bgra;
use crow_win32::{Win, files};

/// A picture to decode: no larger than `max`, turned by `turns` quarter turns.
#[derive(Clone, PartialEq, Debug)]
pub struct Job {
    pub path: PathBuf,
    pub max: (u32, u32),
    pub turns: u8,
    /// Which page of a file with several.
    pub page: u32,
    /// The full-size copy for zooming in, not the one that fits the display.
    pub sharp: bool,
}

pub struct Decoded {
    pub photo: Photo,
    pub frames: Vec<AnimationFrame>,
    /// How many pages the file has.
    pub pages: u32,
}

pub struct Done {
    pub job: Job,
    pub result: Result<Decoded, String>,
}

struct State<J> {
    waiting: VecDeque<J>,
    running: Option<J>,
    quit: bool,
}

struct Queue<J> {
    state: Mutex<State<J>>,
    wake: Condvar,
}

impl<J: Clone + PartialEq> Queue<J> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                waiting: VecDeque::new(),
                running: None,
                quit: false,
            }),
            wake: Condvar::new(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State<J>> {
        // A worker that panicked aborts the process, so the lock is never poisoned for long.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn want(&self, jobs: Vec<J>) {
        let mut s = self.lock();
        s.waiting = jobs
            .into_iter()
            .filter(|j| s.running.as_ref() != Some(j))
            .collect();
        drop(s);
        self.wake.notify_one();
    }

    /// The next job, or `None` when the window is gone.
    fn next(&self) -> Option<J> {
        let mut s = self.lock();
        s.running = None;
        loop {
            if s.quit {
                return None;
            }
            if let Some(j) = s.waiting.pop_front() {
                s.running = Some(j.clone());
                return Some(j);
            }
            s = self.wake.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn quit(&self) {
        self.lock().quit = true;
        self.wake.notify_one();
    }
}

pub struct Loader {
    pictures: Arc<Queue<Job>>,
    thumbs: Arc<Queue<(PathBuf, u32)>>,
    done: Receiver<Done>,
    made: Receiver<(PathBuf, Option<Bgra>)>,
}

impl Loader {
    /// `msg` is posted to `win` after each finished picture or thumbnail.
    pub fn start(win: Win, msg: u32) -> Self {
        let pictures = Queue::<Job>::new();
        let thumbs = Queue::<(PathBuf, u32)>::new();
        let (done_tx, done) = channel();
        let (made_tx, made) = channel();
        let q = pictures.clone();
        spawn("pictures", move || {
            let _com = crow_win32::com::init_mta();
            let renderer = match Renderer::new() {
                Ok(r) => r,
                Err(e) => return eprintln!("no picture decoder: {e}"),
            };
            while let Some(job) = q.next() {
                let result = decode(&renderer, &job);
                if done_tx.send(Done { job, result }).is_err() {
                    break;
                }
                win.post(msg, 0, 0);
            }
        });
        let q = thumbs.clone();
        spawn("thumbnails", move || {
            let _com = crow_win32::com::init_sta();
            while let Some((path, px)) = q.next() {
                let t = files::thumbnail(&path.to_string_lossy(), px);
                if made_tx.send((path, t)).is_err() {
                    break;
                }
                win.post(msg, 0, 0);
            }
        });
        Self {
            pictures,
            thumbs,
            done,
            made,
        }
    }

    /// The pictures wanted now, most wanted first.
    pub fn want(&self, jobs: Vec<Job>) {
        self.pictures.want(jobs);
    }

    pub fn want_thumbs(&self, jobs: Vec<(PathBuf, u32)>) {
        self.thumbs.want(jobs);
    }

    pub fn take(&self) -> Vec<Done> {
        self.done.try_iter().collect()
    }

    pub fn take_thumbs(&self) -> Vec<(PathBuf, Option<Bgra>)> {
        self.made.try_iter().collect()
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.pictures.quit();
        self.thumbs.quit();
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        eprintln!("{name} worker not started: {e}");
    }
}

/// Why a picture can't be read. Some kinds need an extension of Windows' that not every PC has.
fn unreadable(path: &std::path::Path) -> &'static str {
    let ext = path.extension().unwrap_or_default().to_string_lossy();
    match ext.to_lowercase().as_str() {
        "heic" | "heif" => {
            "It is damaged, or Windows' HEIF and HEVC extensions (Microsoft Store) are missing."
        }
        "avif" => "It is damaged, or Windows' AV1 extension (Microsoft Store) is missing.",
        "webp" => "It is damaged, or Windows' WebP extension (Microsoft Store) is missing.",
        "jxl" => "It is damaged, or Windows' JPEG XL extension (Microsoft Store) is missing.",
        "cr2" | "cr3" | "nef" | "arw" | "dng" | "orf" | "rw2" => {
            "It is damaged, or Windows' Raw Image extension (Microsoft Store) is missing."
        }
        _ => "It is damaged, or of a kind Windows can't read.",
    }
}

pub fn decode(r: &Renderer, job: &Job) -> Result<Decoded, String> {
    let path = job.path.to_string_lossy();
    // Of a film, the picture Windows makes of it.
    if crate::model::is_film(&job.path) {
        let px = job.max.0.max(job.max.1).min(1920);
        let b = files::picture_in(&path, px).ok_or("Windows has no picture of this film")?;
        let full = (b.width, b.height);
        let pixels = Pixels {
            width: b.width,
            height: b.height,
            data: b.data,
        };
        let photo = Photo { pixels, full };
        return Ok(Decoded {
            photo,
            frames: Vec::new(),
            pages: 1,
        });
    }
    let photo = r
        .decode_page(&path, job.page, job.max, job.turns)
        .map_err(|e| match e.code().0 as u32 {
            // WINCODEC_ERR_COMPONENTNOTFOUND, _UNKNOWNIMAGEFORMAT, _BADIMAGE
            0x8898_2F50 | 0x8898_2F07 | 0x8898_2F60 => unreadable(&job.path).into(),
            _ => e.message(),
        })?;
    let mut frames = Vec::new();
    if !job.sharp {
        for f in r.decode_animation(&path).ok().flatten().unwrap_or_default() {
            let turn = crow_render::Orientation::UPRIGHT.turned(job.turns);
            frames.push(AnimationFrame {
                pixels: turn.apply(f.pixels),
                ms: f.ms,
            });
        }
    }
    let ext = job.path.extension().unwrap_or_default();
    let paged = ["tif", "tiff"].iter().any(|e| ext.eq_ignore_ascii_case(e));
    Ok(Decoded {
        photo,
        frames,
        pages: if paged { r.pages(&job.path) } else { 1 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_wish_replaces_what_was_not_started() {
        let q = Queue::<u32>::new();
        q.want(vec![1, 2, 3]);
        assert_eq!(q.next(), Some(1));
        q.want(vec![1, 9]); // 1 is being worked on already
        assert_eq!(q.next(), Some(9));
        q.quit();
        assert_eq!(q.next(), None);
    }
}
