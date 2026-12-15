//! CrowShell Video: films (and sound) through FFmpeg, in the spirit of VLC.
//!
//! - Whatever FFmpeg reads: MKV, MP4, AVI, MOV, WebM, FLV, TS, WMV, Ogg ...; decoded on the
//!   graphics card through Direct3D 11 where it can (the picture is drawn where it was
//!   decoded), else on the processor's threads (`engine.rs`). The sound is the clock.
//! - The picture is a window of its own drawn by the graphics card on a thread of its own
//!   (`screen.rs`): colors by the film's matrix and range, HDR10 and HLG tone-mapped to SDR,
//!   brightness, contrast, saturation and gamma; its shape, crop, zoom, turn and mirror
//!   (`layout.rs`). The controls and subtitles are drawn over it as pictures of their own.
//! - Subtitles of the film or of a file beside it, by menu or dropped (`subs.rs`); delays of
//!   the subtitles (G, H) and of the sound (J, K) as VLC has them.
//! - The films of the folder as the playlist (`playlist.rs`), repeat and shuffle; where a film
//!   was left off is asked for again (`store.rs`); pictures over the seek bar (`preview.rs`);
//!   what is known of a film (Ctrl+I, `info.rs`).
//!
//! ```text
//! crowshell-video [files, folders or addresses]   # plays them; a second start hands them over
//! crowshell-video --snapshot out.png [file] [seconds] [controls|menu|info|tracks|empty|
//!                  resume|error|list|adjust|url|preview|none]
//! ```
//!
//! Keys (VLC's): Space plays and pauses, F, F11 or a double click full screen, Esc leaves it;
//! the arrows 10 s, Shift 3 s, Alt 10 s, Ctrl 1 min, Ctrl+Alt 5 min; Up and Down (or the
//! wheel) the volume to 200 %, M mutes; B and V the sound and subtitle tracks; [ ] and = the
//! speed; E or . the next picture, comma the one before; T the time; P and N the film before
//! and after; S stops; L repeats, R shuffles; Shift+L A-B loop; A shape, C crop, Z zoom,
//! D deinterlacing; Ctrl+O open, Ctrl+N an address, Ctrl+I information, Ctrl+L the list,
//! Shift+S a snapshot (Pictures\Video snapshots); Ctrl+Q quits.
//!
//! `CROWSHELL_VIDEO_SILENT=1` plays at volume 0 (checks); `CROWSHELL_FFMPEG_DIR` says where
//! FFmpeg's DLLs are.

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
extern crate crow_win32;

mod draw;
mod engine;
mod info;
mod layout;
mod playlist;
mod preview;
mod screen;
mod store;
mod subs;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crow_render::ffmpeg::{Media, Subtitle};
use crow_render::video::{Layer, Look};
use crow_render::{
    Align, Backend, Color, Image, Rect, Renderer, TextStyle, WEIGHT_NORMAL, WEIGHT_SEMIBOLD,
};
use crow_ui::app::field::Field;
use crow_ui::app::{self, App, Button, Cx, Ev, Id};
use crow_ui::menu::Entry;
use crow_win32::cursor::Cursor;
use crow_win32::icon::Icon;
use crow_win32::msg::*;
use crow_win32::process::Only;
use crow_win32::taskbarlist::{self, Thumb, ThumbBar};
use crow_win32::transport::{self, Press, Transport};
use crow_win32::{Hwnd, Placement, Win, console, dpi, filesapp, power};

use engine::{Deinterlace, Engine, Event, Opened, Sound, Wish};
use layout::{ASPECTS, CROPS, Source, View, ZOOMS};
use playlist::Playlist;
use screen::{ScreenView, Timed};
use store::{Positions, Repeat, Settings};
use subs::Subs;

const CLASS: &str = "CrowShell.Video";
/// The registered message that files were left to be opened ([`store::leave`]).
const OPEN: &str = "CrowShell.Video.Open";
const SIZE: (f32, f32) = (1120.0, 700.0);
const TITLE_H: f32 = 44.0;
const PANEL_W: f32 = 340.0;
const BAR_H: f32 = 108.0;
/// What the picture over the seek bar takes above the controls.
const PREVIEW_H: f32 = 160.0;

const M_ENGINE: u32 = WM_APP + 91;
const M_PREVIEW: u32 = WM_APP + 92;
const M_KEYS: u32 = WM_APP + 93;
/// The layers over the picture are drawn again, after the window was.
const M_LAYERS: u32 = WM_APP + 94;

/// The time goes on under the seek bar, subtitles are made ready.
const T_TICK: usize = 1;
/// The controls go away while the mouse rests.
const T_HIDE: usize = 2;
/// "Continue from" goes away.
const T_RESUME: usize = 3;
/// A word over the picture (the volume) goes away.
const T_OSD: usize = 4;

// What can be clicked.
const PLAY: Id = (1, 0);
const STOP: Id = (2, 0);
const PREV: Id = (3, 0);
const NEXT: Id = (4, 0);
const SEEK: Id = (5, 0);
const VOLUME: Id = (6, 0);
const MUTE: Id = (7, 0);
const FULL: Id = (8, 0);
const MORE: Id = (9, 0);
const SUBS: Id = (10, 0);
const AUDIO: Id = (11, 0);
const SPEED: Id = (12, 0);
const LIST: Id = (13, 0);
const TIME: Id = (14, 0);
const RESUME: Id = (15, 0);
const RESUME_NO: Id = (16, 0);
const OPEN_FILE: Id = (17, 0);
const OPEN_FOLDER: Id = (18, 0);
const OPEN_URL: Id = (19, 0);
const RECENT: u16 = 20;
const ROW: u16 = 21;
const CLOSE_PANEL: Id = (22, 0);
const PICTURE: Id = (23, 0);
const URL_FIELD: Id = (24, 0);
const URL_PLAY: Id = (25, 0);
const URL_CANCEL: Id = (26, 0);
const ERROR_OK: Id = (27, 0);
const COPY_INFO: Id = (28, 0);
/// A slider of the adjustments: 0 to 3 the picture's, 4 to 13 the equalizer's.
const SLIDER: u16 = 29;
const NORMALIZE: Id = (30, 0);
const RESET: Id = (31, 0);
const SCROLL: Id = (32, 0);
const REPEAT: Id = (35, 0);
const SHUFFLE: Id = (36, 0);
/// The panel itself: clicks there are its own.
const PANEL: Id = (37, 0);
const PRESET: u16 = 38;

// What the menu says.
const P_PLAY: usize = 1;
const P_STOP: usize = 2;
const P_PREV: usize = 3;
const P_NEXT: usize = 4;
const P_OPEN: usize = 5;
const P_FOLDER: usize = 6;
const P_URL: usize = 7;
const P_INFO: usize = 8;
const P_LIST: usize = 9;
const P_TOP: usize = 10;
const P_FULL: usize = 11;
const P_QUIT: usize = 12;
const P_SNAPSHOT: usize = 13;
const P_STEP: usize = 14;
const P_BACK: usize = 15;
const P_AB: usize = 16;
const P_SHUFFLE: usize = 17;
const P_MUTE: usize = 18;
const P_SUB_FILE: usize = 19;
const P_SUB_LATER: usize = 20;
const P_SUB_SOONER: usize = 21;
const P_SUB_BIGGER: usize = 22;
const P_SUB_SMALLER: usize = 23;
const P_AUDIO_LATER: usize = 24;
const P_AUDIO_SOONER: usize = 25;
const P_DELAYS_OFF: usize = 26;
const P_NORMALIZE: usize = 27;
const P_ADJUST: usize = 28;
const P_HARDWARE: usize = 29;
const P_TURN_RIGHT: usize = 30;
const P_TURN_LEFT: usize = 31;
const P_MIRROR: usize = 32;
const P_FLIP: usize = 33;
const P_TURN_RESET: usize = 34;
const P_CLEAR_RECENT: usize = 35;
const P_SUB_OFF: usize = 36;
const P_REMAINING: usize = 37;
const P_RESUME: usize = 38;
const P_FROM_START: usize = 40;
const P_AUDIO_TRACK: usize = 1000;
const P_SUB_TRACK: usize = 2000;
const P_SUB_EXTERNAL: usize = 2500;
const P_ASPECT: usize = 3000;
const P_CROP: usize = 3100;
const P_ZOOM: usize = 3200;
const P_SPEED: usize = 3300;
const P_DEINT: usize = 3400;
const P_REPEAT: usize = 3500;
const P_PRESET: usize = 3600;
const P_RECENT: usize = 4000;
const P_ROW: usize = 5000;

/// Speeds to choose from; [ and ] go from one to the next.
const SPEEDS: [f64; 15] = [
    0.25, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0,
];

/// The equalizer's presets.
const PRESETS: [(&str, [f32; 10]); 7] = [
    ("Flat", [0.0; 10]),
    (
        "Bass boost",
        [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    ),
    (
        "Treble boost",
        [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 4.0, 5.0, 6.0],
    ),
    (
        "Voices",
        [-2.0, -1.0, 0.0, 2.0, 4.0, 4.0, 3.0, 1.0, 0.0, -1.0],
    ),
    (
        "Rock",
        [5.0, 4.0, 2.0, -1.0, -2.0, -1.0, 2.0, 3.0, 4.0, 5.0],
    ),
    ("Pop", [-1.0, 1.0, 3.0, 4.0, 3.0, 0.0, -1.0, -1.0, 0.0, 1.0]),
    (
        "Classical",
        [4.0, 3.0, 2.0, 1.0, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0],
    ),
];

const THUMB_PREV: u32 = 1;
const THUMB_PLAY: u32 = 2;
const THUMB_NEXT: u32 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Panel {
    None,
    List,
    Info,
    Adjust,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    Seek,
    Volume,
    Slider(usize),
    Scroll(f32, f32),
}

/// Which subtitles are shown.
#[derive(Clone, PartialEq, Debug)]
enum SubChoice {
    Off,
    Track(usize),
    File(PathBuf),
}

/// What workers bring.
enum News {
    Open(Vec<PathBuf>),
    Folder(Vec<PathBuf>),
    SubFile(Vec<PathBuf>),
    Beside(String, Vec<PathBuf>),
    Subtitles(PathBuf, Result<(Vec<Subtitle>, (u32, u32)), String>),
    Saved(Result<PathBuf, String>),
}

struct Thumbs {
    bar: ThumbBar,
    icons: [Icon; 4],
}

/// Text styles of Video's own.
struct Looks {
    big: TextStyle,
    time: TextStyle,
    time_r: TextStyle,
    play: TextStyle,
    osd: TextStyle,
}

impl Looks {
    fn new(r: &Renderer) -> crow_render::Result<Self> {
        Ok(Self {
            big: r.text_style(
                crow_theme::FONT_DISPLAY,
                30.0,
                WEIGHT_SEMIBOLD,
                Align::Center,
            )?,
            time: r.text_style(crow_theme::FONT, 12.0, WEIGHT_NORMAL, Align::Leading)?,
            time_r: r.text_style(crow_theme::FONT, 12.0, WEIGHT_NORMAL, Align::Trailing)?,
            play: r.text_style(crow_theme::FONT_ICONS, 20.0, WEIGHT_NORMAL, Align::Center)?,
            osd: r.text_style(
                crow_theme::FONT_DISPLAY,
                20.0,
                WEIGHT_SEMIBOLD,
                Align::Leading,
            )?,
        })
    }
}

struct Video {
    win: Option<Win>,
    looks: Looks,
    screen: Option<ScreenView>,
    engine: Option<Engine>,
    opened: Option<Arc<Opened>>,
    list: Playlist,
    settings: Settings,
    positions: Positions,
    recent: Vec<String>,
    subs: Subs,
    /// The film's subtitles as last taken: how often they were all let go of.
    subs_gen: u64,
    sub_choice: SubChoice,
    /// Subtitle files beside the film.
    beside: Vec<PathBuf>,
    sub_delay: f64,
    audio_delay: f64,
    speed: f64,
    view: View,
    look: Look,
    full: Option<Placement>,
    /// The controls are seen over the picture.
    controls: bool,
    panel: Panel,
    scroll: f32,
    drag: Option<Drag>,
    /// The last fast seek while the seek bar is dragged.
    dragged_at: Option<Instant>,
    /// Where the mouse is over the seek bar (part of 1).
    hover_seek: Option<f32>,
    previews: Option<previews::Previews>,
    preview: Option<(f64, Image)>,
    resume: Option<f64>,
    osd: Option<String>,
    error: Option<String>,
    url: Option<Field>,
    /// A to B, repeated.
    ab: (Option<f64>, Option<f64>),
    /// Pictures were stepped through: the sound goes on from where they are.
    stepped: bool,
    transport: Option<Transport>,
    thumbs: Option<Thumbs>,
    news: (Sender<News>, Receiver<News>),
    /// Where things were drawn (DIPs).
    picture: Rect,
    seek_r: Rect,
    volume_r: Rect,
    sliders: Vec<(usize, Rect)>,
    /// A picture of the film for snapshots, and its time.
    still: Option<(Image, f64)>,
    /// Layers are being drawn again (posted, not done yet).
    layering: bool,
    layer_id: u64,
    ticks: u32,
    started: Option<Instant>,
    silent: bool,
}

mod previews {
    pub use crate::preview::Previews;
}

fn white(a: f32) -> Color {
    Color::rgba(255, 255, 255, a)
}

fn silent() -> bool {
    std::env::var_os("CROWSHELL_VIDEO_SILENT").is_some()
}

impl Video {
    fn new(r: &Renderer, files: Vec<String>) -> crow_render::Result<Self> {
        let settings = Settings::load();
        let silent = silent();
        Ok(Self {
            win: None,
            looks: Looks::new(r)?,
            screen: None,
            engine: None,
            opened: None,
            list: Playlist::of(&files),
            look: Look::default(),
            positions: Positions::load(),
            recent: store::recent(),
            subs: Subs::default(),
            subs_gen: 0,
            sub_choice: SubChoice::Off,
            beside: Vec::new(),
            sub_delay: 0.0,
            audio_delay: 0.0,
            speed: 1.0,
            view: View::default(),
            full: None,
            controls: true,
            panel: Panel::None,
            scroll: 0.0,
            drag: None,
            dragged_at: None,
            hover_seek: None,
            previews: None,
            preview: None,
            resume: None,
            osd: None,
            error: None,
            url: None,
            ab: (None, None),
            stepped: false,
            transport: None,
            thumbs: None,
            news: channel(),
            picture: Rect::default(),
            seek_r: Rect::default(),
            volume_r: Rect::default(),
            sliders: Vec::new(),
            still: None,
            layering: false,
            layer_id: 0,
            ticks: 0,
            started: None,
            silent,
            settings,
        })
    }

    // --- What plays ----------------------------------------------------------------------

    fn playing(&self) -> bool {
        self.engine.as_ref().is_some_and(|e| !e.paused())
    }

    /// The film's time and length.
    fn time(&self) -> (f64, f64) {
        let long = self.opened.as_ref().and_then(|o| o.duration).unwrap_or(0.0);
        if let Some((_, t)) = &self.still {
            return (*t, long);
        }
        let at = self.engine.as_ref().map_or(0.0, |e| e.shared.clock.now());
        (at.max(0.0), long)
    }

    /// A picture is drawn by the screen's window (not by this one).
    fn live(&self) -> bool {
        self.screen.is_some()
            && self.engine.is_some()
            && self.opened.as_ref().is_none_or(|o| o.video.is_some())
            && self.error.is_none()
            // The address is typed over the window.
            && self.url.is_none()
    }

    fn wish(&self, start: f64) -> Wish {
        let audio = match (&self.opened, self.engine.is_some()) {
            (Some(o), true) => o.audio,
            _ => None,
        };
        Wish {
            start,
            audio,
            subtitle: None,
            hardware: self.settings.hardware,
            deinterlace: self.settings.deinterlace,
            speed: self.speed,
            volume: if self.silent {
                0.0
            } else {
                self.settings.volume
            },
            muted: self.settings.muted,
            sound: self.sound(),
            paused: false,
        }
    }

    fn sound(&self) -> Sound {
        Sound {
            equalizer: self.settings.equalizer,
            normalize: self.settings.normalize,
        }
    }

    /// Notes where the film is, to continue it later.
    fn remember(&mut self) {
        let Some(o) = &self.opened else { return };
        if playlist::is_url(&o.url) || self.engine.is_none() {
            return;
        }
        let (at, long) = self.time();
        self.positions.note(&o.url, at, long);
        self.positions.save();
    }

    /// Plays entry `i` of the list, from `start` (or where it was left off, when asked).
    fn play(&mut self, i: usize, start: Option<f64>, cx: &Cx<'_>) {
        self.remember();
        self.close_film();
        let Some(url) = self.list.items.get(i).cloned() else {
            return;
        };
        self.list.at = Some(i);
        self.error = None;
        self.resume = match start {
            None if self.settings.resume => self.positions.of(&url),
            _ => None,
        };
        if self.resume.is_some() {
            cx.timer(T_RESUME, 8000);
        }
        let screen_signal = self.screen.as_ref().map(ScreenView::signal);
        let signal = screen_signal.unwrap_or_default();
        let engine = Engine::open(
            &url,
            self.wish(start.unwrap_or(0.0)),
            self.win,
            M_ENGINE,
            signal,
            || screen::device().and_then(|d| d.decoding()),
        );
        engine.set_audio_delay(self.audio_delay);
        if let Some(s) = &self.screen {
            s.attach(Some(engine.shared.clone()));
        }
        self.engine = Some(engine);
        self.sub_choice = SubChoice::Off;
        self.subs.clear();
        self.subs_gen = 0;
        self.ab = (None, None);
        self.stepped = false;
        self.started = Some(Instant::now());
        if !playlist::is_url(&url) {
            store::add_recent(&url);
            self.recent = store::recent();
            let tx = self.news.0.clone();
            let u = url.clone();
            cx.work(&tx, move || {
                Some(News::Beside(u.clone(), playlist::subtitles_beside(&u)))
            });
        }
        if let Some(w) = self.win {
            self.previews = Some(previews::Previews::new(&url, w, M_PREVIEW));
        }
        self.preview = None;
        cx.title(&format!("{} - Video", playlist::name(&url)));
        self.tell_windows(transport::State::Playing);
        power::keep_display_on(true);
        cx.timer(T_TICK, 500);
        self.show_controls(cx);
    }

    /// Lets go of the film that plays.
    fn close_film(&mut self) {
        if let Some(s) = &self.screen {
            s.attach(None);
            s.set_layers(Vec::new(), Vec::new());
        }
        self.engine = None;
        self.opened = None;
        self.previews = None;
        self.preview = None;
        self.beside.clear();
    }

    fn stop(&mut self, cx: &Cx<'_>) {
        self.remember();
        self.close_film();
        self.resume = None;
        cx.stop(T_TICK);
        cx.title("Video");
        power::keep_display_on(false);
        self.tell_windows(transport::State::Stopped);
        self.controls = true;
    }

    fn toggle(&mut self, cx: &Cx<'_>) {
        let Some(e) = &self.engine else {
            if let Some(i) = self.list.at.or((!self.list.items.is_empty()).then_some(0)) {
                self.play(i, None, cx);
            }
            return;
        };
        let pause = !e.paused();
        e.pause(pause);
        if !pause && std::mem::take(&mut self.stepped) {
            // The sound goes on from the picture that is seen.
            let at = e.shared.clock.now();
            e.seek(at, true);
        }
        power::keep_display_on(!pause);
        self.tell_windows(if pause {
            transport::State::Paused
        } else {
            transport::State::Playing
        });
        if pause {
            self.remember();
            self.controls = true;
            cx.stop(T_HIDE);
        } else {
            cx.timer(T_TICK, 500);
            cx.timer(T_HIDE, 2000);
        }
        self.show_thumbs();
    }

    fn seek(&mut self, to: f64, exact: bool) {
        let Some(e) = &self.engine else { return };
        let long = self.time().1;
        let to = if long > 0.0 {
            to.clamp(0.0, long)
        } else {
            to.max(0.0)
        };
        e.seek(to, exact);
        self.stepped = false;
        if let Some(t) = &self.transport {
            let _ = t.at(to, long);
        }
    }

    fn jump(&mut self, by: f64, cx: &Cx<'_>) {
        let (at, _) = self.time();
        self.seek(at + by, true);
        let sign = if by < 0.0 { "\u{2212}" } else { "+" };
        self.say(&format!("{sign}{} s", by.abs() as i64), cx);
    }

    fn next(&mut self, by_itself: bool, cx: &Cx<'_>) {
        match self
            .list
            .next(self.settings.repeat, self.settings.shuffle, by_itself)
        {
            Some(i) => self.play(i, Some(0.0), cx),
            None if by_itself => {
                let done = self.list.current().unwrap_or_default().to_string();
                self.positions.note(&done, 0.0, 0.0);
                self.stop(cx)
            }
            None => {}
        }
    }

    fn previous(&mut self, cx: &Cx<'_>) {
        // A few seconds in: back to its start, as players do.
        if self.time().0 > 5.0 {
            self.seek(0.0, true);
            return;
        }
        if let Some(i) = self
            .list
            .previous(self.settings.repeat, self.settings.shuffle)
        {
            self.play(i, Some(0.0), cx);
        }
    }

    /// Opens what was given: the first plays.
    fn open(&mut self, given: Vec<String>, cx: &Cx<'_>) {
        if given.is_empty() {
            return;
        }
        let (subs, films): (Vec<String>, Vec<String>) = given
            .into_iter()
            .partition(|g| playlist::is_subtitle(Path::new(g)));
        if !subs.is_empty() && self.engine.is_some() {
            self.load_subtitles(PathBuf::from(&subs[0]), cx);
        }
        if films.is_empty() {
            return;
        }
        if films.len() == 1 && !playlist::is_url(&films[0]) && !Path::new(&films[0]).is_dir() {
            self.list = Playlist::of(&films);
        } else {
            self.list = Playlist::default();
            self.list.add(playlist::gather(&films), true);
        }
        if let Some(i) = self.list.at {
            self.play(i, None, cx);
        }
    }

    fn set_volume(&mut self, v: f32, cx: &Cx<'_>) {
        self.settings.volume = (v * 100.0).round().clamp(0.0, 200.0) / 100.0;
        self.settings.muted = false;
        self.apply_volume();
        self.say(
            &format!("Volume {} %", (self.settings.volume * 100.0).round()),
            cx,
        );
    }

    fn apply_volume(&self) {
        if let Some(e) = &self.engine {
            let v = if self.silent {
                0.0
            } else {
                self.settings.volume
            };
            e.set_volume(v, self.settings.muted);
        }
    }

    fn mute(&mut self, cx: &Cx<'_>) {
        self.settings.muted = !self.settings.muted;
        self.apply_volume();
        self.say(
            if self.settings.muted {
                "Muted"
            } else {
                "Sound on"
            },
            cx,
        );
    }

    fn set_speed(&mut self, s: f64, cx: &Cx<'_>) {
        let s = s.clamp(0.25, 4.0);
        if (s - self.speed).abs() < 1e-6 {
            return;
        }
        self.speed = s;
        if let Some(e) = &self.engine {
            e.set_speed(s);
        }
        self.say(&format!("Speed {}\u{D7}", trim(s)), cx);
    }

    fn step_speed(&mut self, faster: bool, cx: &Cx<'_>) {
        let i = SPEEDS
            .iter()
            .position(|&s| s >= self.speed - 1e-6)
            .unwrap_or(SPEEDS.len() - 1);
        let to = match faster {
            true => SPEEDS.get(i + 1).copied().unwrap_or(4.0),
            false => SPEEDS[i.saturating_sub(1)],
        };
        self.set_speed(to, cx);
    }

    /// A word over the picture for a moment.
    fn say(&mut self, text: &str, cx: &Cx<'_>) {
        self.osd = Some(text.to_string());
        cx.timer(T_OSD, 1500);
        self.relayer();
    }

    fn set_sub_delay(&mut self, by: f64, cx: &Cx<'_>) {
        self.sub_delay = ((self.sub_delay + by) * 1000.0).round() / 1000.0;
        self.say(
            &format!("Subtitle delay {} ms", (self.sub_delay * 1000.0).round()),
            cx,
        );
    }

    fn set_audio_delay(&mut self, by: f64, cx: &Cx<'_>) {
        self.audio_delay = ((self.audio_delay + by) * 1000.0).round() / 1000.0;
        if let Some(e) = &self.engine {
            e.set_audio_delay(self.audio_delay);
        }
        self.say(
            &format!("Audio delay {} ms", (self.audio_delay * 1000.0).round()),
            cx,
        );
    }

    fn tracks(&self, m: Media) -> Vec<usize> {
        self.opened
            .as_ref()
            .map(|o| o.of(m).iter().map(|s| s.index).collect())
            .unwrap_or_default()
    }

    fn choose_audio(&mut self, track: usize, cx: &Cx<'_>) {
        let Some(e) = &self.engine else { return };
        e.choose_audio(Some(track));
        if let Some(s) = self.opened.as_ref().and_then(|o| o.stream(Some(track))) {
            let name = s.name();
            self.say(&format!("Sound: {name}"), cx);
        }
        // What the film opened with is not what plays now.
        if let Some(o) = &mut self.opened {
            let mut o2 = Opened { ..clone_opened(o) };
            o2.audio = Some(track);
            *o = Arc::new(o2);
        }
    }

    fn cycle_audio(&mut self, cx: &Cx<'_>) {
        let all = self.tracks(Media::Audio);
        let now = self.opened.as_ref().and_then(|o| o.audio);
        let i = now
            .and_then(|n| all.iter().position(|&a| a == n))
            .map_or(0, |i| i + 1);
        if let Some(&t) = all.get(i % all.len().max(1)) {
            self.choose_audio(t, cx);
        }
    }

    fn choose_subtitles(&mut self, c: SubChoice, cx: &Cx<'_>) {
        let Some(e) = &self.engine else { return };
        self.subs.clear();
        self.subs_gen = 0;
        match &c {
            SubChoice::Track(t) => e.choose_subtitle(Some(*t)),
            _ => e.choose_subtitle(None),
        }
        let word = match &c {
            SubChoice::Off => "Subtitles off".to_string(),
            SubChoice::Track(t) => {
                let n = self
                    .opened
                    .as_ref()
                    .and_then(|o| o.stream(Some(*t)))
                    .map(|s| s.name());
                format!("Subtitles: {}", n.unwrap_or_default())
            }
            SubChoice::File(p) => format!("Subtitles: {}", playlist::name(&p.to_string_lossy())),
        };
        if let SubChoice::File(p) = &c {
            self.load_subtitles(p.clone(), cx);
        }
        self.sub_choice = c;
        self.say(&word, cx);
    }

    /// Every subtitle track and file, then none.
    fn cycle_subtitles(&mut self, cx: &Cx<'_>) {
        let mut all: Vec<SubChoice> = self
            .tracks(Media::Subtitle)
            .into_iter()
            .map(SubChoice::Track)
            .collect();
        all.extend(self.beside.iter().cloned().map(SubChoice::File));
        all.push(SubChoice::Off);
        let i = all
            .iter()
            .position(|c| *c == self.sub_choice)
            .map_or(0, |i| i + 1);
        let c = all[i % all.len()].clone();
        self.choose_subtitles(c, cx);
    }

    fn load_subtitles(&mut self, path: PathBuf, cx: &Cx<'_>) {
        self.sub_choice = SubChoice::File(path.clone());
        if let Some(e) = &self.engine {
            e.choose_subtitle(None);
        }
        if !self.beside.contains(&path) {
            self.beside.push(path.clone());
        }
        cx.work(&self.news.0, move || {
            let r = subs::read_file(&path);
            Some(News::Subtitles(path, r))
        });
    }

    fn show_controls(&mut self, cx: &Cx<'_>) {
        if !self.controls {
            self.controls = true;
            cx.redraw();
        }
        if self.playing() {
            cx.timer(T_HIDE, 2000);
        }
    }

    fn set_full(&mut self, on: bool, cx: &Cx<'_>) {
        let Some(win) = self.win else { return };
        match (on, self.full.take()) {
            (true, None) => self.full = win.enter_fullscreen(),
            (false, Some(p)) => win.leave_fullscreen(&p),
            (_, p) => self.full = p,
        }
        self.show_controls(cx);
        win.invalidate();
    }

    fn set_on_top(&mut self) {
        self.settings.on_top = !self.settings.on_top;
        if let Some(w) = self.win {
            w.keep_on_top(self.settings.on_top);
        }
        self.settings.save();
    }

    fn adjust(&mut self, i: usize, part: f32) {
        let p = part.clamp(0.0, 1.0);
        match i {
            0 => self.look.brightness = p * 2.0,
            1 => self.look.contrast = p * 2.0,
            2 => self.look.saturation = p * 3.0,
            3 => self.look.gamma = 0.1 + p * 2.9,
            4..=13 => {
                let mut g = self.settings.equalizer.unwrap_or([0.0; 10]);
                g[i - 4] = ((p - 0.5) * 40.0).round();
                self.settings.equalizer = Some(g);
                self.apply_sound();
            }
            _ => {}
        }
        self.apply_view();
    }

    fn apply_sound(&mut self) {
        if let Some(e) = &self.engine {
            e.set_sound(self.sound());
        }
        self.settings.save();
    }

    fn apply_view(&self) {
        if let Some(s) = &self.screen {
            s.set_view(self.view, self.look);
        }
    }

    fn cycle_aspect(&mut self, cx: &Cx<'_>) {
        let i = ASPECTS
            .iter()
            .position(|a| a.1 == self.view.aspect)
            .map_or(0, |i| i + 1);
        let (name, a) = ASPECTS[i % ASPECTS.len()];
        self.view.aspect = a;
        self.apply_view();
        self.say(&format!("Shape: {name}"), cx);
    }

    fn cycle_crop(&mut self, cx: &Cx<'_>) {
        let i = CROPS
            .iter()
            .position(|c| c.1 == self.view.crop)
            .map_or(0, |i| i + 1);
        let (name, c) = CROPS[i % CROPS.len()];
        self.view.crop = c;
        self.apply_view();
        self.say(&format!("Crop: {name}"), cx);
    }

    fn cycle_zoom(&mut self, cx: &Cx<'_>) {
        let i = ZOOMS
            .iter()
            .position(|z| z.1 == self.view.zoom)
            .map_or(0, |i| i + 1);
        let (name, z) = ZOOMS[i % ZOOMS.len()];
        self.view.zoom = z;
        self.apply_view();
        self.say(name, cx);
    }

    fn set_deinterlace(&mut self, d: Deinterlace, cx: &Cx<'_>) {
        self.settings.deinterlace = d;
        self.settings.save();
        let word = match d {
            Deinterlace::Auto => "Deinterlacing: automatic",
            Deinterlace::On => "Deinterlacing: on",
            Deinterlace::Off => "Deinterlacing: off",
        };
        self.reopen(cx);
        self.say(word, cx);
    }

    /// Opens the film again where it is (the way it is decoded changed).
    fn reopen(&mut self, cx: &Cx<'_>) {
        if let (Some(i), true) = (self.list.at, self.engine.is_some()) {
            let at = self.time().0;
            let paused = !self.playing();
            self.play(i, Some(at), cx);
            if paused && let Some(e) = &self.engine {
                e.pause(true);
            }
        }
    }

    fn ab_loop(&mut self, cx: &Cx<'_>) {
        let at = self.time().0;
        self.ab = match self.ab {
            (None, _) => (Some(at), None),
            (Some(a), None) if at > a => (Some(a), Some(at)),
            _ => (None, None),
        };
        let word = match self.ab {
            (Some(a), None) => format!("Loop from {}", info::clock(a)),
            (Some(a), Some(b)) => format!("Loop {} to {}", info::clock(a), info::clock(b)),
            _ => "Loop off".into(),
        };
        self.say(&word, cx);
    }

    fn step(&mut self, back: bool) {
        let Some(e) = &self.engine else { return };
        if !e.paused() {
            e.pause(true);
            power::keep_display_on(false);
        }
        self.stepped = true;
        if back {
            let fps = self
                .opened
                .as_ref()
                .and_then(|o| o.stream(o.video))
                .and_then(|s| s.fps)
                .unwrap_or(25.0);
            let at = self
                .screen
                .as_ref()
                .and_then(|s| s.shown().pts)
                .unwrap_or_else(|| self.time().0);
            e.seek((at - 1.0 / fps).max(0.0), true);
        } else {
            e.step();
        }
    }

    /// Saves the picture as it is to Pictures\Video snapshots.
    fn snapshot(&mut self, cx: &Cx<'_>) {
        let Some(s) = &self.screen else { return };
        if self.engine.is_none() {
            return;
        }
        let rx = s.snapshot();
        let name = self
            .list
            .current()
            .map(playlist::name)
            .unwrap_or_else(|| "Video".into());
        let stem = Path::new(&name)
            .file_stem()
            .map_or(name.clone(), |s| s.to_string_lossy().into_owned());
        let stem: String = stem
            .chars()
            .filter(|c| !r#"\/:*?"<>|"#.contains(*c))
            .collect();
        let at = self.time().0;
        cx.work(&self.news.0, move || {
            let r = (|| {
                let px = rx
                    .recv_timeout(Duration::from_secs(10))
                    .map_err(|_| "The picture didn't come.".to_string())??;
                let dir = store::snapshots().ok_or("There is no Pictures folder.")?;
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let t = info::clock(at).replace(':', "-");
                let mut path = dir.join(format!("{stem} {t}.png"));
                let mut n = 2;
                while path.exists() {
                    path = dir.join(format!("{stem} {t} ({n}).png"));
                    n += 1;
                }
                let r = Renderer::new().map_err(|e| e.message())?;
                r.save(&px, &path.to_string_lossy())
                    .map_err(|e| e.message())?;
                Ok(path)
            })();
            Some(News::Saved(r))
        });
    }

    fn choose_files(&mut self, what: News, cx: &Cx<'_>) {
        let owner = cx.win.map(Win::hwnd);
        if cx.win.is_none() {
            return;
        }
        let folder = matches!(what, News::Folder(_));
        let subtitles = matches!(what, News::SubFile(_));
        let dir = self
            .list
            .current()
            .filter(|c| !playlist::is_url(c))
            .and_then(|c| Path::new(c).parent().map(Path::to_path_buf));
        cx.work(&self.news.0, move || {
            if folder {
                let f = filesapp::pick(&filesapp::Picker {
                    what: filesapp::Pick::Folder,
                    ..Default::default()
                })
                .unwrap_or_default();
                return (!f.is_empty()).then_some(News::Folder(f));
            }
            let films: String = playlist::FILMS
                .iter()
                .chain(playlist::SOUNDS)
                .map(|e| format!("*.{e}"))
                .collect::<Vec<_>>()
                .join(";");
            let subs: String = playlist::SUBTITLES
                .iter()
                .map(|e| format!("*.{e}"))
                .collect::<Vec<_>>()
                .join(";");
            let kinds = match subtitles {
                true => [("Subtitles", subs.as_str()), ("All files", "*.*")],
                false => [("Films and sound", films.as_str()), ("All files", "*.*")],
            };
            let f = crow_win32::pick::open(owner, &kinds, dir.as_deref(), !subtitles);
            match (f.is_empty(), subtitles) {
                (true, _) => None,
                (false, true) => Some(News::SubFile(f)),
                (false, false) => Some(News::Open(f)),
            }
        });
    }

    fn take_news(&mut self, cx: &Cx<'_>) {
        while let Ok(n) = self.news.1.try_recv() {
            match n {
                News::Open(f) | News::Folder(f) => {
                    let given = f.iter().map(|p| p.to_string_lossy().into_owned()).collect();
                    self.open(given, cx);
                }
                News::SubFile(f) => {
                    if let Some(p) = f.into_iter().next() {
                        self.load_subtitles(p, cx);
                    }
                }
                News::Beside(url, found) => {
                    if self.list.current() != Some(&url) {
                        continue;
                    }
                    for f in found {
                        if !self.beside.contains(&f) {
                            self.beside.push(f);
                        }
                    }
                    self.autoload_subtitles(cx);
                }
                News::Subtitles(path, r) => {
                    if self.sub_choice != SubChoice::File(path.clone()) {
                        continue;
                    }
                    match r {
                        Ok((list, canvas)) => {
                            self.subs.clear();
                            self.subs.canvas = canvas;
                            self.subs.add(list);
                        }
                        Err(e) => self.say(&format!("Subtitles can't be read: {e}"), cx),
                    }
                    self.relayer();
                }
                News::Saved(r) => match r {
                    Ok(p) => self.say(
                        &format!("Saved {}", playlist::name(&p.to_string_lossy())),
                        cx,
                    ),
                    Err(e) => self.say(&format!("Not saved: {e}"), cx),
                },
            }
        }
    }

    /// Subtitles beside the film are shown as VLC shows them: when the film has none it shows
    /// of its own.
    fn autoload_subtitles(&mut self, cx: &Cx<'_>) {
        let Some(o) = &self.opened else { return };
        if o.subtitle.is_some() || self.sub_choice != SubChoice::Off {
            return;
        }
        if let Some(first) = self.beside.first().cloned() {
            self.load_subtitles(first, cx);
        }
    }

    fn engine_event(&mut self, e: Event, cx: &Cx<'_>) {
        let Some(engine) = &self.engine else { return };
        let shared = engine.shared.clone();
        match e {
            Event::Opened => {
                self.opened = shared.opened();
                if let Some(o) = &self.opened {
                    if let Some(t) = o.subtitle {
                        self.sub_choice = SubChoice::Track(t);
                    }
                    self.subs.canvas = o.stream(o.video).map_or((0, 0), |s| (s.width, s.height));
                }
                self.autoload_subtitles(cx);
                self.tell_windows(transport::State::Playing);
                self.apply_view();
                if self.settings.on_top
                    && let Some(w) = self.win
                {
                    w.keep_on_top(true);
                }
            }
            Event::Failed => {
                self.error = Some(shared.trouble());
                self.close_film();
                cx.stop(T_TICK);
                power::keep_display_on(false);
            }
            Event::Ended => self.next(true, cx),
            Event::Subtitles => {
                let (n, list) = shared.take_subtitles();
                if !matches!(self.sub_choice, SubChoice::Track(_)) {
                    return;
                }
                if n != self.subs_gen {
                    self.subs.clear();
                    self.subs_gen = n;
                }
                if !list.is_empty() {
                    self.subs.add(list);
                }
                self.relayer();
            }
            Event::Shown => self.relayer(),
        }
        cx.redraw();
    }

    fn tick(&mut self, cx: &Cx<'_>) {
        // Windows' timers come again until they are stopped: this one only while it plays.
        cx.stop(T_TICK);
        if self.engine.is_none() {
            return;
        }
        let (at, long) = self.time();
        // A to B.
        if let (Some(a), Some(b)) = self.ab
            && at >= b
        {
            self.seek(a, true);
        }
        self.ticks += 1;
        if self.ticks.is_multiple_of(60) {
            self.remember();
        }
        if let Some(t) = &self.transport
            && self.ticks.is_multiple_of(4)
        {
            let _ = t.at(at, long);
        }
        if self.playing() {
            cx.timer(T_TICK, 500);
        }
        self.relayer();
        cx.redraw();
    }

    // --- The layers over the picture ------------------------------------------------------

    /// The layers are drawn again after the window was.
    fn relayer(&mut self) {
        if self.layering || !self.live() {
            return;
        }
        if let Some(w) = self.win {
            self.layering = true;
            w.post(M_LAYERS, 0, 0);
        }
    }

    fn make_layers(&mut self, cx: &Cx<'_>) {
        self.layering = false;
        let Some(win) = cx.win else { return };
        if !self.live() {
            return;
        }
        let d = win.dpi();
        let px = |v: f32| dpi::to_px(v, d) as f32;
        let pic = self.picture;
        let mut layers = Vec::new();
        for part in [draw::Part::Bottom, draw::Part::Top] {
            let Some(area) = self.part_area(part) else {
                continue;
            };
            let made = app::layer(cx.r, cx.st, area, d, cx.hover, |ui| {
                self.draw_part(ui, part)
            });
            let Ok(pixels) = made else { continue };
            self.layer_id += 1;
            layers.push(Layer {
                id: self.layer_id,
                at: [
                    px(area.x - pic.x),
                    px(area.y - pic.y),
                    pixels.width as f32,
                    pixels.height as f32,
                ],
                pixels: Arc::new(pixels),
                opacity: 1.0,
            });
        }
        let timed = self.subtitle_layers(cx.r, (px(pic.w), px(pic.h)), px(BAR_H));
        if let Some(s) = &self.screen {
            s.set_layers(layers, timed);
        }
    }

    fn source(&self) -> Option<Source> {
        let o = self.opened.as_ref()?;
        let s = o.stream(o.video)?;
        Some(Source {
            width: s.width,
            height: s.height,
            sar: s.sar,
            turn: layout::quarter_turns(s.rotation),
        })
    }

    fn subtitle_layers(&mut self, r: &Renderer, area: (f32, f32), bar: f32) -> Vec<Timed> {
        if self.sub_choice == SubChoice::Off || self.subs.is_empty() {
            return Vec::new();
        }
        let Some(src) = self.source() else {
            return Vec::new();
        };
        let (dest, ..) = layout::fit(area, &src, &self.view);
        let lift = if self.controls_seen() { bar } else { 0.0 };
        let now = self.time().0;
        let (delay, size) = (self.sub_delay, self.settings.subtitle_size);
        self.subs.layers(r, now, delay, size, dest, area, lift)
    }

    /// The controls are seen over the picture.
    fn controls_seen(&self) -> bool {
        let paused = !self.playing() && self.still.is_none();
        self.controls || paused || self.drag.is_some()
    }

    // --- Taskbar and media keys -------------------------------------------------------------

    fn tell_windows(&self, s: transport::State) {
        let Some(t) = &self.transport else { return };
        if let Some(url) = self.list.current() {
            let song = transport::Song {
                title: playlist::name(url),
                video: true,
                seconds: self.time().1,
                ..Default::default()
            };
            let _ = t.show(&song);
        }
        let _ = t.state(s);
    }

    fn button_created(&mut self, cx: &Cx<'_>) {
        let Some(win) = self.win else { return };
        let Some(icons) = thumb_icons(cx.r, win.dpi()) else {
            return;
        };
        match ThumbBar::new(win) {
            Ok(bar) => self.thumbs = Some(Thumbs { bar, icons }),
            Err(e) => eprintln!("preview buttons: {e}"),
        }
        self.show_thumbs();
    }

    fn show_thumbs(&mut self) {
        let playing = self.playing();
        let some = self.list.items.len() > 1;
        let Some(Thumbs { bar, icons }) = &mut self.thumbs else {
            return;
        };
        let [before, play, pause, next] = &*icons;
        let (icon, tip) = match playing {
            true => (pause, "Pause"),
            false => (play, "Play"),
        };
        let thumb = |id, icon, tip, enabled| Thumb {
            id,
            icon,
            tip,
            enabled,
        };
        let all = [
            thumb(THUMB_PREV, before, "Previous", some),
            thumb(THUMB_PLAY, icon, tip, true),
            thumb(THUMB_NEXT, next, "Next", some),
        ];
        if let Err(e) = bar.show(&all) {
            eprintln!("preview buttons: {e}");
        }
    }

    // --- Menus ------------------------------------------------------------------------------

    fn menu(&self) -> Vec<Entry> {
        let item = |id, glyph, label: &str| Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger: false,
        };
        let check = |id, label: &str, checked: bool, enabled: bool| Entry::Rich {
            id,
            glyph: '\0',
            picture: None,
            label: label.into(),
            checked,
            enabled,
        };
        let sub = |glyph, label: &str, entries: Vec<Entry>| Entry::Sub {
            glyph,
            picture: None,
            label: label.into(),
            entries,
        };
        let film = self.engine.is_some() || self.still.is_some();
        let o = self.opened.clone();
        let mut out = Vec::new();
        if film {
            let (glyph, label) = match self.playing() {
                true => ('\u{F8AE}', "Pause"),
                false => ('\u{F5B0}', "Play"),
            };
            out.push(item(P_PLAY, glyph, label));
            out.push(item(P_STOP, '\u{E71A}', "Stop"));
        } else if !self.list.items.is_empty() {
            out.push(item(P_PLAY, '\u{F5B0}', "Play"));
        }
        if self.list.items.len() > 1 {
            out.push(item(P_PREV, '\u{F8AC}', "Previous"));
            out.push(item(P_NEXT, '\u{F8AD}', "Next"));
        }
        if film {
            // Sound.
            let mut a: Vec<Entry> = self
                .tracks(Media::Audio)
                .into_iter()
                .map(|t| {
                    let name = o
                        .as_ref()
                        .and_then(|o| o.stream(Some(t)))
                        .map(|s| s.name())
                        .unwrap_or_default();
                    check(
                        P_AUDIO_TRACK + t,
                        &name,
                        o.as_ref().is_some_and(|o| o.audio == Some(t)),
                        true,
                    )
                })
                .collect();
            a.push(Entry::Separator);
            a.push(item(P_AUDIO_LATER, '\u{E72A}', "Delay +50 ms (K)"));
            a.push(item(P_AUDIO_SOONER, '\u{E72B}', "Delay \u{2212}50 ms (J)"));
            a.push(check(P_MUTE, "Mute", self.settings.muted, true));
            a.push(check(
                P_NORMALIZE,
                "Even out the loudness",
                self.settings.normalize,
                true,
            ));
            let presets = PRESETS
                .iter()
                .enumerate()
                .map(|(i, (n, g))| {
                    let on = match self.settings.equalizer {
                        Some(e) => e == *g,
                        None => i == 0,
                    };
                    check(P_PRESET + i, n, on, true)
                })
                .collect();
            a.push(sub('\u{E9E9}', "Equalizer", presets));
            out.push(Entry::Separator);
            out.push(sub('\u{E8D6}', "Audio", a));
            // Subtitles.
            let mut s = vec![check(
                P_SUB_OFF,
                "Off",
                self.sub_choice == SubChoice::Off,
                true,
            )];
            for t in self.tracks(Media::Subtitle) {
                let name = o
                    .as_ref()
                    .and_then(|o| o.stream(Some(t)))
                    .map(|s| s.name())
                    .unwrap_or_default();
                s.push(check(
                    P_SUB_TRACK + t,
                    &name,
                    self.sub_choice == SubChoice::Track(t),
                    true,
                ));
            }
            for (i, f) in self.beside.iter().enumerate() {
                let name = playlist::name(&f.to_string_lossy());
                s.push(check(
                    P_SUB_EXTERNAL + i,
                    &name,
                    self.sub_choice == SubChoice::File(f.clone()),
                    true,
                ));
            }
            s.push(Entry::Separator);
            s.push(item(P_SUB_FILE, '\u{E8E5}', "Open a subtitle file..."));
            s.push(item(P_SUB_LATER, '\u{E72A}', "Delay +50 ms (H)"));
            s.push(item(P_SUB_SOONER, '\u{E72B}', "Delay \u{2212}50 ms (G)"));
            s.push(item(P_SUB_BIGGER, '\u{E8E8}', "Larger"));
            s.push(item(P_SUB_SMALLER, '\u{E71F}', "Smaller"));
            out.push(sub('\u{E7F0}', "Subtitles", s));
            // Picture.
            let aspect = ASPECTS
                .iter()
                .enumerate()
                .map(|(i, (n, a))| check(P_ASPECT + i, n, self.view.aspect == *a, true))
                .collect();
            let crop = CROPS
                .iter()
                .enumerate()
                .map(|(i, (n, c))| check(P_CROP + i, n, self.view.crop == *c, true))
                .collect();
            let zoom = ZOOMS
                .iter()
                .enumerate()
                .map(|(i, (n, z))| check(P_ZOOM + i, n, self.view.zoom == *z, true))
                .collect();
            let turn = vec![
                item(P_TURN_RIGHT, '\u{E7AD}', "Turn right"),
                item(P_TURN_LEFT, '\u{E7AD}', "Turn left"),
                check(P_MIRROR, "Mirror", self.view.mirror, true),
                check(P_FLIP, "Upside down", self.view.flip, true),
                item(P_TURN_RESET, '\u{E777}', "As it was"),
            ];
            let d = self.settings.deinterlace;
            let deint = [
                ("Automatic", Deinterlace::Auto),
                ("On", Deinterlace::On),
                ("Off", Deinterlace::Off),
            ]
            .iter()
            .enumerate()
            .map(|(i, (n, v))| check(P_DEINT + i, n, d == *v, true))
            .collect();
            let v = vec![
                sub('\u{E9A6}', "Shape", aspect),
                sub('\u{E7A8}', "Crop", crop),
                sub('\u{E71E}', "Zoom", zoom),
                sub('\u{E7AD}', "Turn", turn),
                sub('\u{E8B9}', "Deinterlace", deint),
                item(P_ADJUST, '\u{E790}', "Adjust colors and sound..."),
                item(P_SNAPSHOT, '\u{E722}', "Take a snapshot (Shift+S)"),
                check(
                    P_HARDWARE,
                    "Decode on the graphics card",
                    self.settings.hardware,
                    true,
                ),
            ];
            out.push(sub('\u{E714}', "Video", v));
            // Playback.
            let speeds = SPEEDS
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    check(
                        P_SPEED + i,
                        &format!("{}\u{D7}", trim(*s)),
                        (self.speed - s).abs() < 1e-6,
                        true,
                    )
                })
                .collect();
            let repeat = [
                ("Off", Repeat::Off),
                ("All", Repeat::All),
                ("This one", Repeat::One),
            ]
            .iter()
            .enumerate()
            .map(|(i, (n, r))| check(P_REPEAT + i, n, self.settings.repeat == *r, true))
            .collect();
            let p = vec![
                sub('\u{EC4A}', "Speed", speeds),
                item(P_STEP, '\u{E893}', "Next picture (E)"),
                item(P_BACK, '\u{E892}', "Picture before (,)"),
                check(P_AB, "Loop A to B (Shift+L)", self.ab.0.is_some(), true),
                sub('\u{E8EE}', "Repeat", repeat),
                check(P_SHUFFLE, "Shuffle", self.settings.shuffle, true),
                item(P_FROM_START, '\u{E892}', "From the start"),
            ];
            out.push(sub('\u{E768}', "Playback", p));
        }
        out.push(Entry::Separator);
        out.push(item(P_OPEN, '\u{E8E5}', "Open files... (Ctrl+O)"));
        out.push(item(P_FOLDER, '\u{E8B7}', "Open a folder..."));
        out.push(item(P_URL, '\u{E774}', "Open a network stream... (Ctrl+N)"));
        if !self.recent.is_empty() {
            let mut r: Vec<Entry> = self
                .recent
                .iter()
                .take(12)
                .enumerate()
                .map(|(i, f)| item(P_RECENT + i, '\u{E8A5}', &playlist::name(f)))
                .collect();
            r.push(Entry::Separator);
            r.push(item(P_CLEAR_RECENT, '\u{E74D}', "Forget them"));
            out.push(sub('\u{E81C}', "Opened lately", r));
        }
        out.push(Entry::Separator);
        if film {
            out.push(check(
                P_INFO,
                "Information (Ctrl+I)",
                self.panel == Panel::Info,
                true,
            ));
        }
        out.push(check(
            P_LIST,
            "Playlist (Ctrl+L)",
            self.panel == Panel::List,
            true,
        ));
        out.push(check(P_TOP, "Always on top", self.settings.on_top, true));
        out.push(check(P_FULL, "Full screen (F)", self.full.is_some(), true));
        out.push(check(
            P_REMAINING,
            "Show the time left",
            self.settings.remaining,
            true,
        ));
        out.push(check(
            P_RESUME,
            "Continue where films were left off",
            self.settings.resume,
            true,
        ));
        out.push(Entry::Separator);
        out.push(item(P_QUIT, '\u{E711}', "Quit (Ctrl+Q)"));
        out
    }

    fn picked(&mut self, id: usize, cx: &Cx<'_>) {
        let s = &mut self.settings;
        match id {
            P_PLAY => self.toggle(cx),
            P_STOP => self.stop(cx),
            P_PREV => self.previous(cx),
            P_NEXT => self.next(false, cx),
            P_OPEN => self.choose_files(News::Open(Vec::new()), cx),
            P_FOLDER => self.choose_files(News::Folder(Vec::new()), cx),
            P_SUB_FILE => self.choose_files(News::SubFile(Vec::new()), cx),
            P_URL => self.url = Some(Field::default()),
            P_INFO => self.show_panel(Panel::Info),
            P_LIST => self.show_panel(Panel::List),
            P_ADJUST => self.show_panel(Panel::Adjust),
            P_TOP => self.set_on_top(),
            P_FULL => {
                let on = self.full.is_none();
                self.set_full(on, cx);
            }
            P_QUIT => cx.close(),
            P_SNAPSHOT => self.snapshot(cx),
            P_STEP => self.step(false),
            P_BACK => self.step(true),
            P_AB => self.ab_loop(cx),
            P_SHUFFLE => {
                s.shuffle = !s.shuffle;
                s.save();
            }
            P_MUTE => self.mute(cx),
            P_SUB_LATER => self.set_sub_delay(0.05, cx),
            P_SUB_SOONER => self.set_sub_delay(-0.05, cx),
            P_SUB_BIGGER | P_SUB_SMALLER => {
                let by = if id == P_SUB_BIGGER { 1.15 } else { 1.0 / 1.15 };
                s.subtitle_size = (s.subtitle_size * by).clamp(0.4, 3.0);
                s.save();
                self.relayer();
            }
            P_AUDIO_LATER => self.set_audio_delay(0.05, cx),
            P_AUDIO_SOONER => self.set_audio_delay(-0.05, cx),
            P_DELAYS_OFF => {
                self.sub_delay = 0.0;
                self.set_audio_delay(-self.audio_delay, cx);
            }
            P_NORMALIZE => {
                s.normalize = !s.normalize;
                self.apply_sound();
            }
            P_HARDWARE => {
                s.hardware = !s.hardware;
                s.save();
                self.reopen(cx);
            }
            P_TURN_RIGHT => self.view.turn = (self.view.turn + 1) % 4,
            P_TURN_LEFT => self.view.turn = (self.view.turn + 3) % 4,
            P_MIRROR => self.view.mirror = !self.view.mirror,
            P_FLIP => self.view.flip = !self.view.flip,
            P_TURN_RESET => {
                self.view.turn = 0;
                self.view.mirror = false;
                self.view.flip = false;
            }
            P_CLEAR_RECENT => {
                store::clear_recent();
                self.recent.clear();
            }
            P_SUB_OFF => self.choose_subtitles(SubChoice::Off, cx),
            P_REMAINING => {
                s.remaining = !s.remaining;
                s.save();
            }
            P_RESUME => {
                s.resume = !s.resume;
                s.save();
            }
            P_FROM_START => self.seek(0.0, true),
            i if (P_ROW..P_ROW + 100_000).contains(&i) => {
                let row = i - P_ROW;
                if row.is_multiple_of(2) {
                    self.play(row / 2, None, cx);
                } else {
                    let i = row / 2;
                    let was = self.list.at;
                    self.list.remove(i);
                    if was == Some(i) {
                        self.stop(cx);
                    }
                }
            }
            i if (P_RECENT..P_ROW).contains(&i) => {
                if let Some(f) = self.recent.get(i - P_RECENT).cloned() {
                    self.open(vec![f], cx);
                }
            }
            i if (P_PRESET..P_RECENT).contains(&i) => {
                if let Some((_, g)) = PRESETS.get(i - P_PRESET) {
                    s.equalizer = (i != P_PRESET).then_some(*g);
                    self.apply_sound();
                }
            }
            i if (P_REPEAT..P_PRESET).contains(&i) => {
                s.repeat = [Repeat::Off, Repeat::All, Repeat::One][(i - P_REPEAT).min(2)];
                s.save();
            }
            i if (P_DEINT..P_REPEAT).contains(&i) => {
                let d =
                    [Deinterlace::Auto, Deinterlace::On, Deinterlace::Off][(i - P_DEINT).min(2)];
                self.set_deinterlace(d, cx);
            }
            i if (P_SPEED..P_DEINT).contains(&i) => {
                if let Some(&sp) = SPEEDS.get(i - P_SPEED) {
                    self.set_speed(sp, cx);
                }
            }
            i if (P_ZOOM..P_SPEED).contains(&i) => {
                if let Some((_, z)) = ZOOMS.get(i - P_ZOOM) {
                    self.view.zoom = *z;
                }
            }
            i if (P_CROP..P_ZOOM).contains(&i) => {
                if let Some((_, c)) = CROPS.get(i - P_CROP) {
                    self.view.crop = *c;
                }
            }
            i if (P_ASPECT..P_CROP).contains(&i) => {
                if let Some((_, a)) = ASPECTS.get(i - P_ASPECT) {
                    self.view.aspect = *a;
                }
            }
            i if (P_SUB_EXTERNAL..P_ASPECT).contains(&i) => {
                if let Some(f) = self.beside.get(i - P_SUB_EXTERNAL).cloned() {
                    self.choose_subtitles(SubChoice::File(f), cx);
                }
            }
            i if (P_SUB_TRACK..P_SUB_EXTERNAL).contains(&i) => {
                self.choose_subtitles(SubChoice::Track(i - P_SUB_TRACK), cx);
            }
            i if (P_AUDIO_TRACK..P_SUB_TRACK).contains(&i) => {
                self.choose_audio(i - P_AUDIO_TRACK, cx)
            }
            _ => {}
        }
        self.apply_view();
        self.relayer();
    }

    fn show_panel(&mut self, p: Panel) {
        self.panel = if self.panel == p { Panel::None } else { p };
        self.scroll = 0.0;
    }

    // --- Keys ----------------------------------------------------------------------------

    fn key(&mut self, vk: u16, cx: &mut Cx<'_>) -> bool {
        let m = cx.mods;
        if let Some(f) = &mut self.url {
            match vk {
                0x1B => self.url = None,
                0x0D => self.open_url(cx),
                _ => return f.key(vk, cx),
            }
            return true;
        }
        let ctrl_alt = key_down(VK_CONTROL) && key_down(VK_MENU);
        match (vk, m.ctrl, m.shift, m.alt) {
            (0x20, ..) => self.toggle(cx),
            (0x46, false, false, false) | (0x7A, ..) => {
                let on = self.full.is_none();
                self.set_full(on, cx);
            }
            (0x0D, _, _, true) => {
                let on = self.full.is_none();
                self.set_full(on, cx);
            }
            (0x1B, ..) => {
                if self.full.is_some() {
                    self.set_full(false, cx);
                } else if self.error.is_some() {
                    self.error = None;
                } else if self.panel != Panel::None {
                    self.panel = Panel::None;
                } else {
                    return false;
                }
            }
            (0x25 | 0x27, ..) => {
                let s = if vk == 0x25 { -1.0 } else { 1.0 };
                let by = if ctrl_alt {
                    300.0
                } else if m.ctrl {
                    60.0
                } else if m.shift {
                    3.0
                } else {
                    10.0
                };
                self.jump(s * by, cx);
            }
            (0x26, ..) => self.set_volume(self.settings.volume + 0.05, cx),
            (0x28, ..) => self.set_volume(self.settings.volume - 0.05, cx),
            (0x4D, false, false, false) => self.mute(cx),
            (0x42, false, false, false) => self.cycle_audio(cx),
            (0x56, false, false, false) => self.cycle_subtitles(cx),
            (0xDB, ..) => self.step_speed(false, cx),
            (0xDD, ..) => self.step_speed(true, cx),
            (0xBB, false, false, false) => self.set_speed(1.0, cx),
            (0x54, false, false, false) => {
                let (at, long) = self.time();
                self.say(&format!("{} / {}", info::clock(at), info::clock(long)), cx);
            }
            (0x50, false, false, false) => self.previous(cx),
            (0x4E, false, false, false) => self.next(false, cx),
            (0x53, false, false, false) => self.stop(cx),
            (0x53, false, true, false) => self.snapshot(cx),
            (0x45, false, false, false) | (0xBE, false, false, false) => self.step(false),
            (0xBC, false, false, false) => self.step(true),
            (0x47, false, false, false) => self.set_sub_delay(-0.05, cx),
            (0x48, false, false, false) => self.set_sub_delay(0.05, cx),
            (0x4A, false, false, false) => self.set_audio_delay(-0.05, cx),
            (0x4B, false, false, false) => self.set_audio_delay(0.05, cx),
            (0x4C, false, false, false) => {
                let s = &mut self.settings;
                s.repeat = match s.repeat {
                    Repeat::Off => Repeat::All,
                    Repeat::All => Repeat::One,
                    Repeat::One => Repeat::Off,
                };
                s.save();
                let w = match s.repeat {
                    Repeat::Off => "Repeat off",
                    Repeat::All => "Repeat all",
                    Repeat::One => "Repeat this one",
                };
                self.say(w, cx);
            }
            (0x4C, false, true, false) => self.ab_loop(cx),
            (0x52, false, false, false) => {
                self.settings.shuffle = !self.settings.shuffle;
                self.settings.save();
                let w = if self.settings.shuffle {
                    "Shuffle on"
                } else {
                    "Shuffle off"
                };
                self.say(w, cx);
            }
            (0x41, false, false, false) => self.cycle_aspect(cx),
            (0x43, false, false, false) => self.cycle_crop(cx),
            (0x5A, false, false, false) => self.cycle_zoom(cx),
            (0x44, false, false, false) => {
                let d = match self.settings.deinterlace {
                    Deinterlace::Auto => Deinterlace::On,
                    Deinterlace::On => Deinterlace::Off,
                    Deinterlace::Off => Deinterlace::Auto,
                };
                self.set_deinterlace(d, cx);
            }
            (0x4F, true, ..) => self.choose_files(News::Open(Vec::new()), cx),
            (0x4E, true, ..) => self.url = Some(Field::default()),
            (0x49, true, ..) => self.show_panel(Panel::Info),
            (0x4C, true, ..) => self.show_panel(Panel::List),
            (0x51, true, ..) => cx.close(),
            (0x24, ..) => self.seek(0.0, true),
            (0x23, ..) => {
                let long = self.time().1;
                self.seek((long - 5.0).max(0.0), true);
            }
            _ => return false,
        }
        self.apply_view();
        self.show_controls(cx);
        self.relayer();
        true
    }

    fn open_url(&mut self, cx: &Cx<'_>) {
        let Some(f) = self.url.take() else { return };
        let u = f.text.trim().to_string();
        if u.is_empty() {
            return;
        }
        if !playlist::is_url(&u) {
            self.error =
                Some("That is not an address of a stream (http, https, rtsp, rtmp ...).".into());
            return;
        }
        self.open(vec![u], cx);
    }

    // --- The mouse ---------------------------------------------------------------------------

    fn seek_part(&self, x: f32) -> f32 {
        let r = self.seek_r;
        ((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0)
    }

    fn dragged(&mut self, x: f32, y: f32, cx: &Cx<'_>) {
        match self.drag {
            Some(Drag::Seek) => {
                let part = self.seek_part(x);
                self.hover_seek = Some(part);
                let long = self.time().1;
                // A key frame at a time while dragging, not more often than this.
                if self
                    .dragged_at
                    .is_none_or(|t| t.elapsed() > Duration::from_millis(120))
                {
                    self.dragged_at = Some(Instant::now());
                    self.seek(f64::from(part) * long, false);
                }
                self.ask_preview(part);
            }
            Some(Drag::Volume) => {
                let r = self.volume_r;
                let v = ((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0) * 2.0;
                self.set_volume(v, cx);
            }
            Some(Drag::Slider(i)) => {
                if let Some((_, r)) = self.sliders.iter().find(|(j, _)| *j == i) {
                    let part = (x - r.x) / r.w.max(1.0);
                    self.adjust(i, part);
                }
            }
            Some(Drag::Scroll(from, at)) => {
                self.scroll = (at + (from - y)).max(0.0);
            }
            None => {}
        }
    }

    fn ask_preview(&mut self, part: f32) {
        let long = self.time().1;
        if let Some(p) = &self.previews
            && long > 0.0
        {
            p.ask(f64::from(part) * long);
        }
    }

    fn down(
        &mut self,
        x: f32,
        y: f32,
        id: Option<Id>,
        button: Button,
        clicks: u32,
        cx: &mut Cx<'_>,
    ) -> bool {
        if button == Button::Right {
            if let Some((ROW, i)) = id {
                let item = |id, glyph, label: &str| Entry::Item {
                    id,
                    glyph,
                    label: label.into(),
                    danger: false,
                };
                cx.menu(
                    vec![
                        item(P_ROW + i * 2, '\u{F5B0}', "Play"),
                        item(P_ROW + i * 2 + 1, '\u{E711}', "Take off the list"),
                    ],
                    (x, y),
                );
                return true;
            }
            cx.menu(self.menu(), (x, y));
            return true;
        }
        if button != Button::Left {
            return false;
        }
        match id {
            Some(SEEK) if self.time().1 > 0.0 => {
                self.drag = Some(Drag::Seek);
                self.dragged_at = None;
                self.dragged(x, y, cx);
                true
            }
            Some(VOLUME) => {
                self.drag = Some(Drag::Volume);
                self.dragged(x, y, cx);
                true
            }
            Some((SLIDER, i)) => {
                self.drag = Some(Drag::Slider(i));
                self.dragged(x, y, cx);
                true
            }
            Some(PICTURE) if clicks == 2 => {
                let on = self.full.is_none();
                self.set_full(on, cx);
                true
            }
            Some(URL_FIELD) => {
                if let Some(f) = &mut self.url {
                    f.press(x - self.picture.x, clicks, cx);
                }
                true
            }
            Some(SCROLL | PANEL) | None
                if self.panel != Panel::None && x > self.picture.right() =>
            {
                self.drag = Some(Drag::Scroll(y, self.scroll));
                true
            }
            _ => false,
        }
    }

    fn clicked(&mut self, id: Id, cx: &mut Cx<'_>) {
        match id {
            PLAY => self.toggle(cx),
            STOP => self.stop(cx),
            PREV => self.previous(cx),
            NEXT => self.next(false, cx),
            MUTE => self.mute(cx),
            FULL => {
                let on = self.full.is_none();
                self.set_full(on, cx);
            }
            MORE => {
                let at = (cx.at.0 - 200.0, cx.at.1);
                cx.menu(self.menu(), at);
            }
            SUBS => {
                let all = self.menu();
                let entries = submenu(&all, "Subtitles");
                cx.menu(entries, cx.at);
            }
            AUDIO => {
                let all = self.menu();
                let entries = submenu(&all, "Audio");
                cx.menu(entries, cx.at);
            }
            SPEED => {
                let all = self.menu();
                let entries = submenu(&submenu(&all, "Playback"), "Speed");
                cx.menu(entries, cx.at);
            }
            LIST => self.show_panel(Panel::List),
            TIME => {
                self.settings.remaining = !self.settings.remaining;
                self.settings.save();
            }
            RESUME => {
                if let Some(at) = self.resume.take() {
                    self.seek(at, true);
                }
            }
            RESUME_NO => self.resume = None,
            OPEN_FILE => self.choose_files(News::Open(Vec::new()), cx),
            OPEN_FOLDER => self.choose_files(News::Folder(Vec::new()), cx),
            OPEN_URL => self.url = Some(Field::default()),
            URL_PLAY => self.open_url(cx),
            URL_CANCEL => self.url = None,
            ERROR_OK => self.error = None,
            CLOSE_PANEL => self.panel = Panel::None,
            COPY_INFO => {
                if let Some(o) = &self.opened {
                    let text = info::text(&info::sections(o, &self.playing_rows()));
                    cx.copy(&text);
                    self.say("Copied", cx);
                }
            }
            NORMALIZE => {
                self.settings.normalize = !self.settings.normalize;
                self.apply_sound();
            }
            RESET => {
                self.look = Look::default();
                self.settings.equalizer = None;
                self.settings.normalize = false;
                self.apply_sound();
            }
            REPEAT => {
                let s = &mut self.settings;
                s.repeat = match s.repeat {
                    Repeat::Off => Repeat::All,
                    Repeat::All => Repeat::One,
                    Repeat::One => Repeat::Off,
                };
                s.save();
            }
            SHUFFLE => {
                self.settings.shuffle = !self.settings.shuffle;
                self.settings.save();
            }
            (RECENT, i) => {
                if let Some(f) = self.recent.get(i).cloned() {
                    self.open(vec![f], cx);
                }
            }
            (ROW, i) => self.play(i, None, cx),
            (PRESET, i) => {
                if let Some((_, g)) = PRESETS.get(i) {
                    self.settings.equalizer = (i != 0).then_some(*g);
                    self.apply_sound();
                }
            }
            _ => {}
        }
        self.apply_view();
        self.relayer();
    }

    /// How it is played now, for the information panel.
    fn playing_rows(&self) -> Vec<(String, String)> {
        let mut rows = Vec::new();
        let Some(e) = &self.engine else { return rows };
        let s = &e.shared;
        if let Some(o) = &self.opened
            && o.video.is_some()
        {
            let card = screen::device().map(|d| d.name.clone()).unwrap_or_default();
            let on = match s.on_gpu.load(Relaxed) {
                true => format!("on the graphics card ({card})"),
                false => "on the processor".into(),
            };
            rows.push(("Decoded".into(), format!("{} {on}", o.decoder)));
            if let Some(sh) = self.screen.as_ref().map(ScreenView::shown) {
                if sh.hdr {
                    rows.push(("HDR".into(), "tone-mapped to SDR".into()));
                }
                rows.push((
                    "Pictures".into(),
                    format!(
                        "{} shown, {} dropped",
                        s.shown.load(Relaxed),
                        s.dropped.load(Relaxed)
                    ),
                ));
            }
        }
        if s.audible.load(Relaxed) {
            rows.push(("Sound".into(), format!("{} Hz, two channels", engine::RATE)));
        }
        let ahead = (s.buffered() - self.time().0).max(0.0);
        rows.push(("Read ahead".into(), format!("{ahead:.1} s")));
        rows
    }

    fn part_area(&self, part: draw::Part) -> Option<Rect> {
        let p = self.picture;
        if p.w < 10.0 || p.h < 10.0 {
            return None;
        }
        match part {
            draw::Part::Bottom => {
                if !self.controls_seen() {
                    return None;
                }
                let up = if self.hover_seek.is_some() && self.preview.is_some() {
                    PREVIEW_H
                } else {
                    0.0
                };
                let h = (BAR_H + 64.0 + up).min(p.h);
                Some(Rect::new(p.x, p.bottom() - h, p.w, h))
            }
            draw::Part::Top => {
                let any = self.osd.is_some()
                    || self.resume.is_some()
                    || (self.full.is_some() && self.controls_seen());
                any.then(|| Rect::new(p.x, p.y, p.w, 96.0f32.min(p.h)))
            }
        }
    }
}

/// The entries of a menu's submenu by its label.
fn submenu(all: &[Entry], label: &str) -> Vec<Entry> {
    all.iter()
        .find_map(|e| match e {
            Entry::Sub {
                label: l, entries, ..
            } if l == label => Some(entries.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

fn clone_opened(o: &Opened) -> Opened {
    Opened {
        url: o.url.clone(),
        streams: o.streams.clone(),
        duration: o.duration,
        format: o.format.clone(),
        bit_rate: o.bit_rate,
        tags: o.tags.clone(),
        chapters: o.chapters.clone(),
        cover: o.cover.clone(),
        video: o.video,
        audio: o.audio,
        subtitle: o.subtitle,
        decoder: o.decoder.clone(),
        on_gpu: o.on_gpu,
    }
}

/// A speed as it is said: 1.5, 2, 0.25.
fn trim(s: f64) -> String {
    let t = format!("{s:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The pictures of the buttons in the taskbar's preview.
fn thumb_icons(r: &Renderer, dpi: u32) -> Option<[Icon; 4]> {
    let px = dpi::to_px(16.0, dpi).clamp(16, 64) as u32;
    let one = |g: char| {
        let size = px as f32;
        let style = r
            .text_style(
                crow_theme::FONT_ICONS,
                size * 0.75,
                WEIGHT_NORMAL,
                Align::Center,
            )
            .ok()?;
        let mut raster = r.raster(px, px).ok()?;
        let area = raster.area();
        let mut b = [0u16; 2];
        let g = g.encode_utf16(&mut b);
        raster.draw(area, |c| {
            let shade = Rect::new(0.0, size / 16.0, size, size);
            c.text(g, &style, shade, Color::rgba(0, 0, 0, 0.55));
            c.text(g, &style, Rect::new(0.0, 0.0, size, size), white(1.0));
        });
        let p = raster.read(area);
        Icon::from_pixels(p.width, p.height, &p.data)
    };
    Some([
        one('\u{F8AC}')?,
        one('\u{F5B0}')?,
        one('\u{F8AE}')?,
        one('\u{F8AD}')?,
    ])
}

impl App for Video {
    fn keeps_place(&self) -> bool {
        self.full.is_none()
    }

    fn bare(&self) -> bool {
        self.full.is_some()
    }

    fn cursor(&self, _x: f32, _y: f32, _over: Option<Id>) -> Cursor {
        if self.full.is_some() && !self.controls_seen() {
            return Cursor::Hidden;
        }
        Cursor::Arrow
    }

    fn draw(&mut self, ui: &mut app::Ui<'_, '_>) {
        self.draw_all(ui);
        if self.live() {
            self.relayer();
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Start => {
                let Some(win) = cx.win else { return false };
                self.win = Some(win);
                match ScreenView::new(win) {
                    Ok(s) => self.screen = Some(s),
                    Err(e) => eprintln!("picture window: {e}"),
                }
                match Transport::new(win, M_KEYS) {
                    Ok(t) => self.transport = Some(t),
                    Err(e) => eprintln!("media keys: {e}"),
                }
                if self.settings.on_top {
                    win.keep_on_top(true);
                }
                self.apply_view();
                if let Some(i) = self.list.at {
                    self.play(i, None, cx);
                }
                true
            }
            Ev::Key(vk) => self.key(vk, cx),
            Ev::Char(c) => match &mut self.url {
                Some(f) => f.char(c, cx.win),
                None => false,
            },
            Ev::Down {
                x,
                y,
                id,
                button,
                clicks,
            } => self.down(x, y, id, button, clicks, cx),
            Ev::Move { x, y } => {
                let over_seek = self.seek_r.contains(x, y) && self.engine.is_some();
                let before = self.hover_seek;
                self.hover_seek = match (over_seek, self.drag) {
                    (_, Some(Drag::Seek)) => self.hover_seek,
                    (true, _) => Some(self.seek_part(x)),
                    (false, _) => None,
                };
                if let Some(p) = self.hover_seek
                    && self.drag.is_none()
                {
                    self.ask_preview(p);
                }
                if self.drag.is_some() {
                    self.dragged(x, y, cx);
                }
                let was = self.controls;
                self.show_controls(cx);
                let changed =
                    before != self.hover_seek || was != self.controls || self.drag.is_some();
                if changed {
                    self.relayer();
                }
                changed
            }
            Ev::Up { x, y, .. } => {
                let drag = self.drag.take();
                if drag == Some(Drag::Seek) {
                    let part = self.seek_part(x);
                    let long = self.time().1;
                    self.seek(f64::from(part) * long, true);
                    self.hover_seek = self.seek_r.contains(x, y).then_some(part);
                }
                if drag == Some(Drag::Volume) || matches!(drag, Some(Drag::Slider(_))) {
                    self.settings.save();
                }
                self.relayer();
                drag.is_some()
            }
            Ev::Click(id) => {
                self.clicked(id, cx);
                true
            }
            Ev::Leave => {
                self.hover_seek = None;
                if self.playing() {
                    cx.timer(T_HIDE, 600);
                }
                self.relayer();
                true
            }
            Ev::Wheel { x, notches, .. } => {
                if self.panel != Panel::None && x > self.picture.right() {
                    self.scroll = (self.scroll - notches * 48.0).max(0.0);
                } else {
                    self.set_volume(self.settings.volume + notches * 0.05, cx);
                }
                self.relayer();
                true
            }
            Ev::Timer(T_TICK) => {
                self.tick(cx);
                false
            }
            Ev::Timer(T_HIDE) => {
                cx.stop(T_HIDE);
                if self.playing() && self.drag.is_none() && self.url.is_none() {
                    self.controls = false;
                    self.hover_seek = None;
                    self.relayer();
                    return true;
                }
                false
            }
            Ev::Timer(T_RESUME) => {
                cx.stop(T_RESUME);
                self.resume = None;
                self.relayer();
                true
            }
            Ev::Timer(T_OSD) => {
                cx.stop(T_OSD);
                self.osd = None;
                self.relayer();
                true
            }
            Ev::Timer(_) => false,
            Ev::Picked(id) => {
                self.picked(id, cx);
                true
            }
            Ev::Dropped(files) => {
                let given = files
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                self.open(given, cx);
                true
            }
            Ev::Ready => {
                self.take_news(cx);
                true
            }
            Ev::Hidden => {
                if let Some(s) = &mut self.screen {
                    s.minimized();
                }
                false
            }
            Ev::Posted(m) => self.posted(&m, cx),
            Ev::Close => {
                self.remember();
                self.settings.save();
                false
            }
            Ev::End => {
                if std::env::var_os("CROWSHELL_DEBUG").is_some()
                    && let Some(e) = &self.engine
                {
                    let s = &e.shared;
                    eprintln!(
                        "at {:.2} s: {} pictures shown, {} dropped, drawn {} times, on the card: {}",
                        s.clock.now(),
                        s.shown.load(Relaxed),
                        s.dropped.load(Relaxed),
                        self.screen.as_ref().map_or(0, ScreenView::frames),
                        s.on_gpu.load(Relaxed)
                    );
                }
                self.remember();
                self.close_film();
                power::keep_display_on(false);
                self.screen = None;
                false
            }
            _ => false,
        }
    }
}

impl Video {
    fn posted(&mut self, m: &crow_win32::Msg, cx: &mut Cx<'_>) -> bool {
        match m.id {
            M_ENGINE => {
                if let Some(e) = Event::of(m.wparam) {
                    self.engine_event(e, cx);
                }
                true
            }
            M_LAYERS => {
                self.make_layers(cx);
                false
            }
            M_PREVIEW => {
                if let Some((t, px)) = self.previews.as_ref().and_then(|p| p.take())
                    && let Ok(img) = cx.r.image_from_pixels(&px, 96.0)
                {
                    self.preview = Some((t, img));
                    self.relayer();
                    return true;
                }
                false
            }
            M_KEYS => {
                match Press::of(m.wparam) {
                    Some(Press::Play) if !self.playing() => self.toggle(cx),
                    Some(Press::Pause) if self.playing() => self.toggle(cx),
                    Some(Press::Next) => self.next(false, cx),
                    Some(Press::Previous) => self.previous(cx),
                    Some(Press::Stop) => self.stop(cx),
                    _ => {}
                }
                true
            }
            id if id == register(OPEN) => {
                let files = store::left();
                self.open(files, cx);
                true
            }
            id if id == register("TaskbarButtonCreated") => {
                self.button_created(cx);
                false
            }
            _ if taskbarlist::clicked(m).is_some() => {
                match taskbarlist::clicked(m) {
                    Some(THUMB_PREV) => self.previous(cx),
                    Some(THUMB_PLAY) => self.toggle(cx),
                    Some(THUMB_NEXT) => self.next(false, cx),
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }
}

fn run(files: Vec<String>) -> crow_win32::Result<()> {
    // Handed over by their full names: the other window has another folder.
    let files: Vec<String> = files
        .into_iter()
        .map(|f| match playlist::is_url(&f) {
            true => f,
            false => std::path::absolute(&f).map_or(f, |p| p.to_string_lossy().into_owned()),
        })
        .collect();
    // One window: files go to the one that is open.
    let mut only = None;
    if std::env::var_os("CROWSHELL_TEST_MONITOR").is_none() {
        for _ in 0..300 {
            if let Some(open) = Hwnd::find_by_class(CLASS) {
                if !files.is_empty() && store::leave(&files).is_ok() {
                    open.post(register(OPEN), 0, 0);
                }
                open.activate();
                return Ok(());
            }
            only = Only::one(&format!("Local\\{CLASS}"), 100);
            if only.is_some() {
                break;
            }
        }
    }
    let _only = only;
    let r = Renderer::new()?;
    let v = Video::new(&r, files)?;
    let o = app::Options {
        class: CLASS,
        title: "Video".into(),
        size: SIZE,
        min: (480.0, 320.0),
        caption: TITLE_H,
        backend: Backend::Software,
    };
    app::run(o, r, v)
}

/// A picture of Video with a film at a time, and something over it.
fn snapshot(out: &str, args: &[String]) -> crow_win32::Result<()> {
    let file = args.first().filter(|a| !a.starts_with("--")).cloned();
    let at: f64 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(0.0);
    let overlay = args
        .get(2)
        .cloned()
        .or_else(|| args.get(1).filter(|a| a.parse::<f64>().is_err()).cloned())
        .unwrap_or_else(|| {
            if file.is_some() {
                "controls".into()
            } else {
                "empty".into()
            }
        });
    crow_ui::shot::looks();
    let r = Renderer::new()?;
    let mut v = Video::new(&r, Vec::new())?;
    v.silent = true;
    if overlay == "menu" || overlay == "tracks" {
        let mut entries = v.menu();
        if let Some(f) = &file {
            v.list = Playlist::of(std::slice::from_ref(f));
            load_still(&mut v, &r, f, at);
            entries = v.menu();
            if overlay == "tracks" {
                entries = submenu(&entries, "Subtitles");
            }
        }
        crow_ui::menu::snapshot_of(out, entries, None)?;
        println!("video menu snapshot {out}");
        return Ok(());
    }
    if let Some(f) = &file {
        v.list = Playlist::of(std::slice::from_ref(f));
        load_still(&mut v, &r, f, at);
    }
    match overlay.as_str() {
        "info" => v.panel = Panel::Info,
        "list" => v.panel = Panel::List,
        "adjust" => v.panel = Panel::Adjust,
        "resume" => v.resume = Some(754.0),
        "error" => {
            v.still = None;
            v.opened = None;
            v.error = Some(
                crow_render::ffmpeg::Missing::NotFound {
                    dll: "avcodec-63.dll".into(),
                    folder: crow_render::ffmpeg::dll::folder(),
                }
                .to_string(),
            );
        }
        "empty" => {
            v.still = None;
            v.opened = None;
            if v.recent.is_empty() {
                v.recent = vec![
                    r"C:\Users\Public\Videos\Holiday 2026.mkv".into(),
                    r"D:\Films\The Long Way Home (1080p).mp4".into(),
                    "https://example.com/live/stream.m3u8".into(),
                ];
            }
        }
        "url" => v.url = Some(Field::with("https://example.com/live/stream.m3u8")),
        "none" => v.controls = false,
        _ => {}
    }
    if overlay == "preview"
        && let Some(f) = &file
    {
        let (_, long) = v.time();
        let t = long * 0.62;
        if let Some(px) = preview_now(f, t)
            && let Ok(img) = r.image_from_pixels(&px, 96.0)
        {
            v.preview = Some((t, img));
            v.hover_seek = Some(0.62);
        }
    }
    let size = crow_ui::snapshot_size(SIZE);
    app::snapshot(out, size, &r, &mut v, |d| {
        let _ = d.draw();
    })?;
    println!("video snapshot {out}");
    Ok(())
}

/// A picture over the seek bar, made at once (snapshots).
fn preview_now(file: &str, at: f64) -> Option<crow_render::Pixels> {
    use crow_render::ffmpeg::{Accel, Decoder, Frame, Got, Input, Scaler, Seek};
    let mut input = Input::open(file, Arc::default()).ok()?;
    let v = input
        .streams()
        .into_iter()
        .find(|s| s.media == Some(Media::Video))?;
    let mut d = Decoder::open(&input, v.index, Accel::Software { threads: 2 }).ok()?;
    d.key_frames_only();
    input.seek(at, Seek::Before).ok()?;
    let mut f = Frame::new().ok()?;
    while let Ok(Some(p)) = input.read() {
        if p.stream() == v.index
            && d.send(Some(&p)).is_ok()
            && d.receive(&mut f).ok()? == Got::Frame
        {
            let h = (preview::WIDTH as f32 * v.height as f32 / v.width.max(1) as f32) as u32;
            return Scaler::default().bgra(&f, preview::WIDTH, h).ok();
        }
    }
    None
}

/// Opens a film without a window, and takes its picture at `at` through the real screen's
/// drawing (the graphics card's decoding, colors, tone mapping).
fn load_still(v: &mut Video, r: &Renderer, file: &str, at: f64) {
    let signal: Arc<engine::Signal> = Arc::default();
    let mut wish = v.wish(at);
    wish.paused = true;
    wish.volume = 0.0;
    let e = Engine::open(file, wish, None, 0, signal.clone(), || {
        screen::device().and_then(|d| d.decoding())
    });
    let until = Instant::now() + Duration::from_secs(20);
    let mut picture = None;
    while Instant::now() < until {
        if !e.shared.trouble().is_empty() {
            v.error = Some(e.shared.trouble());
            break;
        }
        if let Some(engine::Pic::Frame(p)) = e.shared.pictures.try_pop() {
            picture = Some(p);
            break;
        }
        signal.wait(Some(Duration::from_millis(100)));
    }
    v.opened = e.shared.opened();
    if let Some(o) = &v.opened {
        if let Some(t) = o.subtitle {
            v.sub_choice = SubChoice::Track(t);
        }
        v.subs.canvas = o.stream(o.video).map_or((0, 0), |s| (s.width, s.height));
    }
    // The film's subtitles near then, or a file beside it.
    std::thread::sleep(Duration::from_millis(300));
    let (_, list) = e.shared.take_subtitles();
    v.subs.add(list);
    if v.subs.is_empty()
        && let Some(f) = playlist::subtitles_beside(file).into_iter().next()
        && let Ok((list, canvas)) = subs::read_file(&f)
    {
        v.subs.canvas = canvas;
        v.subs.add(list);
        v.sub_choice = SubChoice::File(f.clone());
        v.beside.push(f);
    }
    let Some(p) = picture else { return };
    if std::env::var_os("CROWSHELL_DEBUG").is_some() {
        eprintln!(
            "picture at {:.3} s: {}x{} {} interlaced {} on the card {}",
            p.pts,
            p.frame.width(),
            p.frame.height(),
            p.frame.pixel_format_name(),
            p.frame.interlaced(),
            p.frame.on_gpu()
        );
    }
    let Some(dev) = screen::device() else { return };
    let Ok(mut s) = crow_render::video::Screen::new(&dev, None) else {
        return;
    };
    let src = Source {
        width: p.frame.width(),
        height: p.frame.height(),
        sar: p.frame.sar(),
        turn: v.source().map_or(0, |s| s.turn),
    };
    let (w, h) = (src.width as f32, src.height as f32);
    let (dest, crop, turn) = layout::fit((w, h), &src, &View::default());
    let size = if turn % 2 == 1 {
        (dest[3] as u32, dest[2] as u32)
    } else {
        (dest[2] as u32, dest[3] as u32)
    };
    let look = Look {
        crop,
        turn,
        ..v.look
    };
    match s.picture(&p.frame, &look, size) {
        Ok(px) => {
            if let Ok(img) = r.image_from_pixels(&px, 96.0) {
                v.still = Some((img, p.pts));
            }
        }
        Err(e) => eprintln!("picture: {}", e.message()),
    }
    // Shown as the screen shows it: decoded where, and how.
    v.engine = None;
    drop(e);
}

fn main() -> ExitCode {
    console::attach_parent();
    let _com = crow_win32::com::init_sta();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(out) = app::snapshot_arg(&mut args) {
        return match snapshot(&out, &args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("snapshot failed: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let files: Vec<String> = args.into_iter().filter(|a| !a.starts_with("--")).collect();
    let r = run(files);
    while crow_ui::doing::any() {
        std::thread::sleep(Duration::from_millis(50));
    }
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("video: {e}");
            ExitCode::FAILURE
        }
    }
}
