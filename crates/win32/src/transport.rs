//! What plays here, for the rest of Windows: its title for whoever shows what is playing
//! (the dock's card), and the media keys.
//!
//! - <https://learn.microsoft.com/en-us/windows/uwp/audio-video-camera/system-media-transport-controls>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/systemmediatransportcontrolsinterop/nf-systemmediatransportcontrolsinterop-isystemmediatransportcontrolsinterop-getforwindow>

use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
    SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::{
    DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference,
};
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{HSTRING, factory};

use crate::Win;

/// A media key, or a button of whoever shows what is playing: `wparam` of the message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press {
    Play,
    Pause,
    Next,
    Previous,
    Stop,
}

impl Press {
    const ALL: [Press; 5] = [
        Press::Play,
        Press::Pause,
        Press::Next,
        Press::Previous,
        Press::Stop,
    ];

    pub fn of(wparam: usize) -> Option<Self> {
        Self::ALL.get(wparam).copied()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Playing,
    Paused,
    Stopped,
}

/// What is playing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub video: bool,
    pub seconds: f64,
    /// A picture: the bytes of a PNG or JPEG file.
    pub cover: Option<Vec<u8>>,
}

/// The connection of a window with Windows' media controls, until it is dropped.
pub struct Transport {
    controls: SystemMediaTransportControls,
    token: i64,
}

impl Transport {
    /// `msg` is posted to the window for each key that is pressed ([`Press::of`]).
    pub fn new(win: Win, msg: u32) -> crate::Result<Self> {
        let interop: ISystemMediaTransportControlsInterop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        // SAFETY: a live top-level window of this process.
        let controls: SystemMediaTransportControls =
            unsafe { interop.GetForWindow(win.hwnd().raw())? };
        controls.SetIsEnabled(true)?;
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsNextEnabled(true)?;
        controls.SetIsPreviousEnabled(true)?;
        controls.SetIsStopEnabled(true)?;
        let token = controls.ButtonPressed(&TypedEventHandler::new(
            move |_, e: windows::core::Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
                use SystemMediaTransportControlsButton as B;
                let Some(e) = e.as_ref() else { return Ok(()) };
                let press = match e.Button()? {
                    B::Play => Press::Play,
                    B::Pause => Press::Pause,
                    B::Next => Press::Next,
                    B::Previous => Press::Previous,
                    B::Stop => Press::Stop,
                    _ => return Ok(()),
                };
                win.post(msg, press as usize, 0);
                Ok(())
            },
        ))?;
        Ok(Self { controls, token })
    }

    /// Says what is playing.
    pub fn show(&self, song: &Song) -> crate::Result<()> {
        let u = self.controls.DisplayUpdater()?;
        u.ClearAll()?;
        let h = |s: &str| HSTRING::from(s);
        if song.video {
            u.SetType(MediaPlaybackType::Video)?;
            u.VideoProperties()?.SetTitle(&h(&song.title))?;
        } else {
            u.SetType(MediaPlaybackType::Music)?;
            let p = u.MusicProperties()?;
            p.SetTitle(&h(&song.title))?;
            p.SetArtist(&h(&song.artist))?;
            p.SetAlbumTitle(&h(&song.album))?;
        }
        if let Some(bytes) = &song.cover
            && let Ok(stream) = in_memory(bytes)
        {
            u.SetThumbnail(&RandomAccessStreamReference::CreateFromStream(&stream)?)?;
        }
        u.Update()
    }

    pub fn state(&self, s: State) -> crate::Result<()> {
        self.controls.SetPlaybackStatus(match s {
            State::Playing => MediaPlaybackStatus::Playing,
            State::Paused => MediaPlaybackStatus::Paused,
            State::Stopped => MediaPlaybackStatus::Stopped,
        })
    }

    /// Where it is; for whoever shows that.
    pub fn at(&self, seconds: f64, of: f64) -> crate::Result<()> {
        let span = |s: f64| TimeSpan {
            duration: (s.max(0.0) * 10_000_000.0) as i64,
        };
        let t = SystemMediaTransportControlsTimelineProperties::new()?;
        t.SetStartTime(span(0.0))?;
        t.SetMinSeekTime(span(0.0))?;
        t.SetPosition(span(seconds))?;
        t.SetMaxSeekTime(span(of))?;
        t.SetEndTime(span(of))?;
        self.controls.UpdateTimelineProperties(&t)
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        let _ = self.controls.RemoveButtonPressed(self.token);
        let _ = self.controls.SetIsEnabled(false);
    }
}

fn in_memory(bytes: &[u8]) -> crate::Result<InMemoryRandomAccessStream> {
    let s = InMemoryRandomAccessStream::new()?;
    let w = DataWriter::CreateDataWriter(&s)?;
    w.WriteBytes(bytes)?;
    w.StoreAsync()?.join()?;
    w.DetachStream()?;
    s.Seek(0)?;
    Ok(s)
}
