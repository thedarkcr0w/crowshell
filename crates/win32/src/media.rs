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

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};

use crate::Win;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// App user model ID of the app playing.
    pub source: String,
}

enum Cmd {
    Refresh,
    Toggle,
    Next,
    Previous,
}

/// Handle to the media worker. The worker lives as long as the process.
pub struct Media {
    tx: Sender<Cmd>,
    state: Arc<Mutex<Option<NowPlaying>>>,
}

impl Media {
    /// Starts the worker; `msg` is posted to `win` whenever what is playing changes.
    pub fn start(win: Win, msg: u32) -> Self {
        let (tx, rx) = channel();
        let state = Arc::new(Mutex::new(None));
        let (wtx, wstate) = (tx.clone(), state.clone());
        let spawned = std::thread::Builder::new()
            .name("media".into())
            .spawn(move || worker(win, msg, rx, wtx, wstate));
        if let Err(e) = spawned {
            eprintln!("media worker not started: {e}");
        }
        Self { tx, state }
    }

    pub fn current(&self) -> Option<NowPlaying> {
        self.state.lock().ok()?.clone()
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
    rx: Receiver<Cmd>,
    tx: Sender<Cmd>,
    state: Arc<Mutex<Option<NowPlaying>>>,
) {
    let _com = crate::com::init_mta();
    let manager = match Manager::RequestAsync().and_then(|op| op.join()) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("media sessions unavailable: {e}");
            return;
        }
    };
    let on_change = refresher(&tx);
    let _ = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| on_change()));
    let mut session: Option<(Session, i64, i64)> = None;
    let _ = tx.send(Cmd::Refresh);

    while let Ok(cmd) = rx.recv() {
        if let Some((s, ..)) = &session {
            let op = match cmd {
                Cmd::Toggle => s.TryTogglePlayPauseAsync().ok(),
                Cmd::Next => s.TrySkipNextAsync().ok(),
                Cmd::Previous => s.TrySkipPreviousAsync().ok(),
                _ => None,
            };
            if let Some(op) = op {
                let _ = op.join();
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
        let now = session.as_ref().and_then(|(s, ..)| read(s));
        if let Ok(mut st) = state.lock()
            && *st != now
        {
            *st = now;
            win.post(msg, 0, 0);
        }
    }
}

fn read(s: &Session) -> Option<NowPlaying> {
    let props = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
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
    })
}

/// Reads what is playing once, blocking (for snapshots).
pub fn peek() -> Option<NowPlaying> {
    let manager = Manager::RequestAsync().ok()?.join().ok()?;
    read(&manager.GetCurrentSession().ok()?)
}
