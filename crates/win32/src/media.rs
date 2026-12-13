//! What is playing, from Windows media sessions (the media flyout's source), and play/pause.
//!
//! A worker thread with its own multithreaded apartment owns the session manager. Session
//! events (current session changed, media properties changed, playback state changed) only
//! queue a refresh; the worker reads the state, stores it, and posts a message to a window when
//! it changed. Commands (play/pause) go through the same queue. No polling.
//!
//! Microsoft Learn: `GlobalSystemMediaTransportControlsSessionManager` (`RequestAsync`,
//! `GetCurrentSession`, `CurrentSessionChanged`), `GlobalSystemMediaTransportControlsSession`
//! (`TryGetMediaPropertiesAsync`, `GetPlaybackInfo`, `TryTogglePlayPauseAsync`, events).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};

use crate::Win;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// App user model ID of the app playing.
    pub source: String,
    /// The cover as the app gives it (a picture file's bytes), when asked for.
    pub cover: Option<Arc<Vec<u8>>>,
}

enum Cmd {
    Refresh,
    Toggle,
    Next,
    Previous,
    Stop,
    Quit,
}

/// How often, and how long after each other, Windows is asked for its media sessions.
const TRIES: u32 = 20;
const RETRY: std::time::Duration = std::time::Duration::from_secs(3);

/// How long an answer of a media session's is waited for: an app whose session never answers
/// would hold the thread that asked for good.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(3);

/// Waits for a WinRT operation for as long as [`PATIENCE`] at most, and gives it up after that.
/// For worker threads only (it sleeps in short steps while it waits).
/// <https://learn.microsoft.com/en-us/uwp/api/windows.foundation.iasyncinfo>
macro_rules! within {
    ($op:expr) => {{
        let op = $op;
        let end = std::time::Instant::now() + PATIENCE;
        loop {
            // AsyncStatus: 0 started, 1 completed, 2 canceled, 3 error.
            match op.Status().map(|s| s.0) {
                Ok(1) => break op.GetResults(),
                Ok(0) if std::time::Instant::now() < end => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                Ok(0) => {
                    let _ = op.Cancel();
                    break Err(windows::core::Error::new(
                        windows::Win32::Foundation::E_ABORT,
                        "the media session didn't answer",
                    ));
                }
                Ok(_) => break op.GetResults(),
                Err(e) => break Err(e),
            }
        }
    }};
}

/// Handle to the media worker, which ends when this is dropped.
pub struct Media {
    tx: Sender<Cmd>,
    state: Arc<Mutex<Option<NowPlaying>>>,
    any: Arc<AtomicBool>,
}

impl Media {
    /// Starts the worker; `msg` is posted to `win` whenever what is playing changes.
    pub fn start(win: Win, msg: u32) -> Self {
        Self::run(win, msg, false)
    }

    /// [`Media::start`], reading covers too.
    pub fn start_with_covers(win: Win, msg: u32) -> Self {
        Self::run(win, msg, true)
    }

    fn run(win: Win, msg: u32, covers: bool) -> Self {
        let (tx, rx) = channel();
        let state = Arc::new(Mutex::new(None));
        let any = Arc::new(AtomicBool::new(false));
        let (wtx, wstate, wany) = (tx.clone(), state.clone(), any.clone());
        let spawned = std::thread::Builder::new()
            .name("media".into())
            .spawn(move || worker(win, msg, covers, rx, wtx, (wstate, wany)));
        if let Err(e) = spawned {
            eprintln!("media worker not started: {e}");
        }
        Self { tx, state, any }
    }

    pub fn current(&self) -> Option<NowPlaying> {
        self.state.lock().ok()?.clone()
    }

    /// Whether there is something the media keys can be for, also when it doesn't say what it
    /// plays. (Older players hear the keys themselves.)
    pub fn any(&self) -> bool {
        self.any.load(Ordering::SeqCst)
    }

    /// Play or pause the current session.
    pub fn toggle(&self) {
        let _ = self.tx.send(Cmd::Toggle);
    }

    /// Next track of the current session.
    pub fn next(&self) {
        let _ = self.tx.send(Cmd::Next);
    }

    /// Previous track of the current session.
    pub fn previous(&self) {
        let _ = self.tx.send(Cmd::Previous);
    }

    /// Ends what the current session plays.
    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Stop);
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
    }
}

fn refresher(tx: &Sender<Cmd>) -> impl Fn() -> windows::core::Result<()> + Send + Sync + 'static {
    let tx = tx.clone();
    move || {
        let _ = tx.send(Cmd::Refresh);
        Ok(())
    }
}

fn worker(
    win: Win,
    msg: u32,
    covers: bool,
    rx: Receiver<Cmd>,
    tx: Sender<Cmd>,
    (state, any): (Arc<Mutex<Option<NowPlaying>>>, Arc<AtomicBool>),
) {
    let _com = crate::com::init_mta();
    let mut tries = 0;
    let manager = loop {
        let e = match Manager::RequestAsync().and_then(|op| within!(op)) {
            Ok(m) => break m,
            Err(e) => e,
        };
        eprintln!("media sessions unavailable: {e}");
        // Right after the sign-in the service that keeps them may not be there yet.
        tries += 1;
        let more = rx.recv_timeout(RETRY);
        let ends = matches!(
            more,
            Ok(Cmd::Quit) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
        if ends || tries >= TRIES {
            return;
        }
    };
    let on_change = refresher(&tx);
    let changed = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| on_change()));
    let mut session: Option<(Session, i64, i64)> = None;
    let _ = tx.send(Cmd::Refresh);

    while let Ok(cmd) = rx.recv() {
        if matches!(cmd, Cmd::Quit) {
            break;
        }
        if let Some((s, ..)) = &session {
            let op = match cmd {
                Cmd::Toggle => s.TryTogglePlayPauseAsync().ok(),
                Cmd::Next => s.TrySkipNextAsync().ok(),
                Cmd::Previous => s.TrySkipPreviousAsync().ok(),
                Cmd::Stop => s.TryStopAsync().ok(),
                Cmd::Refresh | Cmd::Quit => None,
            };
            if let Some(op) = op {
                let _ = within!(op);
            }
        }
        let current = manager.GetCurrentSession().ok();
        let same = match (&session, &current) {
            (Some((a, ..)), Some(b)) => a == b,
            (None, None) => true,
            _ => false,
        };
        if !same {
            if let Some((s, t1, t2)) = session.take() {
                let _ = s.RemoveMediaPropertiesChanged(t1);
                let _ = s.RemovePlaybackInfoChanged(t2);
            }
            if let Some(s) = current {
                let (a, b) = (refresher(&tx), refresher(&tx));
                let t1 = s
                    .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| a()))
                    .unwrap_or(0);
                let t2 = s
                    .PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| b()))
                    .unwrap_or(0);
                session = Some((s, t1, t2));
            }
        }
        let now = session.as_ref().and_then(|(s, ..)| read(s, covers));
        let news = any.swap(session.is_some(), Ordering::SeqCst) != session.is_some();
        if let Ok(mut st) = state.lock()
            && (news || *st != now)
        {
            *st = now;
            win.post(msg, 0, 0);
        }
    }
    if let Some((s, t1, t2)) = session {
        let _ = s.RemoveMediaPropertiesChanged(t1);
        let _ = s.RemovePlaybackInfoChanged(t2);
    }
    if let Ok(t) = changed {
        let _ = manager.RemoveCurrentSessionChanged(t);
    }
}

/// The bytes of a cover picture.
/// <https://learn.microsoft.com/en-us/uwp/api/windows.storage.streams.irandomaccessstreamreference.openreadasync>
fn cover(r: &IRandomAccessStreamReference) -> windows::core::Result<Vec<u8>> {
    /// Larger than any cover should be.
    const MAX: u64 = 16 * 1024 * 1024;
    let stream = within!(r.OpenReadAsync()?)?;
    let n = stream.Size()?.min(MAX) as u32;
    let reader = DataReader::CreateDataReader(&stream)?;
    let n = within!(reader.LoadAsync(n)?)?;
    let mut bytes = vec![0u8; n as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

fn read(s: &Session, covers: bool) -> Option<NowPlaying> {
    let props = within!(s.TryGetMediaPropertiesAsync().ok()?).ok()?;
    let title = props.Title().ok()?.to_string_lossy();
    if title.is_empty() {
        return None;
    }
    Some(NowPlaying {
        title,
        artist: props
            .Artist()
            .map(|a| a.to_string_lossy())
            .unwrap_or_default(),
        playing: s
            .GetPlaybackInfo()
            .and_then(|p| p.PlaybackStatus())
            .is_ok_and(|st| st == Status::Playing),
        source: s
            .SourceAppUserModelId()
            .map(|a| a.to_string_lossy())
            .unwrap_or_default(),
        cover: covers
            .then(|| props.Thumbnail().and_then(|t| cover(&t)).ok())
            .flatten()
            .filter(|b| !b.is_empty())
            .map(Arc::new),
    })
}

/// Reads what is playing once, blocking for a few seconds at most (for snapshots).
pub fn peek() -> Option<NowPlaying> {
    let manager = within!(Manager::RequestAsync().ok()?).ok()?;
    read(&manager.GetCurrentSession().ok()?, true)
}
