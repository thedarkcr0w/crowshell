//! Playing a recording: a thread that reads the file and keeps the sound device fed. It can
//! wait, and go on from anywhere.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use crow_win32::decode::{Decoder, Piece};
use crow_win32::playback::Output;

enum Ask {
    Pause(bool),
    Seek(f64),
}

#[derive(Default)]
struct Told {
    /// Where it is, in seconds, as the bits of an `f64`.
    at: AtomicU64,
    failed: AtomicBool,
}

/// Something that plays; it ends when this is dropped.
pub struct Playing {
    pub path: PathBuf,
    pub seconds: f32,
    paused: bool,
    /// Asked to go somewhere that it hasn't heard of yet.
    ask: Option<Sender<Ask>>,
    told: Arc<Told>,
    thread: Option<JoinHandle<()>>,
}

impl Playing {
    pub fn start(path: &Path, seconds: f32) -> std::io::Result<Self> {
        let (ask, asked) = channel();
        let told = Arc::new(Told::default());
        let (p, t) = (path.to_path_buf(), told.clone());
        let thread = std::thread::Builder::new()
            .name("playing".into())
            .spawn(move || {
                if let Err(e) = play(&p, &asked, &t) {
                    eprintln!("{}: {}", p.display(), e.message());
                    t.failed.store(true, Relaxed);
                }
            })?;
        Ok(Self {
            path: path.to_path_buf(),
            seconds,
            paused: false,
            ask: Some(ask),
            told,
            thread: Some(thread),
        })
    }

    /// One for a picture: nothing plays.
    pub fn shown(path: &Path, seconds: f32, at: f32) -> Self {
        let p = Self {
            path: path.to_path_buf(),
            seconds,
            paused: false,
            ask: None,
            told: Arc::new(Told::default()),
            thread: None,
        };
        p.told.at.store(f64::from(at).to_bits(), Relaxed);
        p
    }

    /// Where it is, in seconds.
    pub fn at(&self) -> f32 {
        f64::from_bits(self.told.at.load(Relaxed)) as f32
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Its end was reached, or it can't be played.
    pub fn ended(&self) -> bool {
        self.thread.as_ref().is_some_and(JoinHandle::is_finished)
    }

    pub fn failed(&self) -> bool {
        self.told.failed.load(Relaxed)
    }

    pub fn pause(&mut self, on: bool) {
        self.paused = on;
        self.ask(Ask::Pause(on));
    }

    pub fn seek(&mut self, to: f32) {
        let to = f64::from(to.clamp(0.0, self.seconds.max(0.0)));
        self.told.at.store(to.to_bits(), Relaxed);
        self.ask(Ask::Seek(to));
    }

    fn ask(&self, a: Ask) {
        if let Some(to) = &self.ask {
            let _ = to.send(a);
        }
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.ask = None;
        // So the file is closed, and can be deleted or get another name.
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn play(path: &Path, asked: &Receiver<Ask>, told: &Told) -> crow_win32::Result<()> {
    let _com = crow_win32::com::init_mta()?;
    let silent = std::env::var_os("CROWSHELL_PLAYER_SILENT").is_some();
    let mut file = Decoder::open(path)?;
    let mut out = Output::open(file.rate)?;
    let rate = f64::from(file.rate);
    let mut piece = Piece {
        at: 0.0,
        samples: Vec::new(),
    };
    // How much of the piece was handed on, and whether there is no more of them.
    let (mut used, mut over, mut paused) = (0, false, false);
    loop {
        let mut to = None;
        loop {
            let ask = match paused && to.is_none() {
                true => asked.recv().map_err(|_| TryRecvError::Disconnected),
                false => asked.try_recv(),
            };
            match ask {
                Ok(Ask::Pause(on)) => paused = on,
                Ok(Ask::Seek(s)) => to = Some(s),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
            if paused {
                out.pause()?;
            }
        }
        if let Some(s) = to {
            out.pause()?;
            out.forget()?;
            file.seek(s)?;
            (piece.at, used, over) = (s, 0, false);
            piece.samples.clear();
        }
        let mut room = out.room()? * 2;
        while room > 0 && !over {
            if used >= piece.samples.len() {
                match file.read()? {
                    Some(mut p) => {
                        if silent {
                            p.samples.fill(0.0);
                        }
                        (piece, used) = (p, 0);
                    }
                    None => over = true,
                }
                continue;
            }
            let n = room.min(piece.samples.len() - used);
            out.write(&piece.samples[used..used + n])?;
            used += n;
            room -= n;
        }
        let waiting = out.queued()?;
        if over && waiting == 0 {
            return Ok(());
        }
        let at = piece.at + (used / 2) as f64 / rate - f64::from(waiting) / rate;
        told.at.store(at.max(0.0).to_bits(), Relaxed);
        if !paused {
            out.resume()?;
            out.wait(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens the sound device, and hands it nothing but silence.
    /// `CROWSHELL_PLAYER_SILENT=1 cargo test -p crowshell-recorder waits -- --ignored`
    #[test]
    #[ignore = "needs a sound device"]
    fn waits_and_goes_on_from_anywhere() {
        assert!(std::env::var_os("CROWSHELL_PLAYER_SILENT").is_some());
        let file = std::env::temp_dir().join(format!("crow-play-{}.wav", std::process::id()));
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + 96_000u32).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&16000u32.to_le_bytes());
        v.extend_from_slice(&[2, 0, 16, 0]);
        v.extend_from_slice(b"data");
        v.extend_from_slice(&96_000u32.to_le_bytes());
        v.resize(44 + 96_000, 0);
        std::fs::write(&file, &v).unwrap();
        let nap = |ms| std::thread::sleep(Duration::from_millis(ms));
        let mut p = Playing::start(&file, 6.0).unwrap();
        nap(700);
        assert!(!p.failed() && p.at() > 0.1 && p.at() < 1.0, "{}", p.at());
        p.pause(true);
        nap(100);
        let at = p.at();
        nap(300);
        assert_eq!(p.at(), at);
        p.seek(3.0);
        nap(200);
        assert!((p.at() - 3.0).abs() < 0.1, "{}", p.at());
        p.pause(false);
        nap(500);
        assert!(p.at() > 3.1 && p.at() < 3.8, "{}", p.at());
        p.seek(5.8);
        nap(800);
        assert!(p.ended() && !p.failed());
        drop(p);
        std::fs::remove_file(&file).unwrap();
    }
}
