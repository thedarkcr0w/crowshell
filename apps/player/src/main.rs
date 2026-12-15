//! CrowShell Player: the songs and films of this PC, in the spirit of Windows Media Player.
//!
//! - The library: albums with their covers, artists, songs, films, playlists (`library.rs`).
//!   It is the Music and Videos folders; nothing has to be added by hand.
//! - Songs are played by an engine of our own (`engine.rs`): one goes into the next without a
//!   gap, with an equalizer (`equalizer.rs`). Films open in Video (`crowshell-video`) where it is
//!   installed, else Media Foundation plays them here.
//! - Visualizations (`visual.rs`): bars, alchemy, strings. Full screen: F11 or a double click.
//! - Media keys and the dock's card of what is playing (`crow_win32::transport`).
//! - Lyrics (Ctrl+L, or the button with three dots): the words in the song's file, as Windows
//!   Media Player wrote them (`crow_win32::tags::lyrics`), in the panel at the right.
//! - The song before, play or pause, and the next as buttons in the window's preview on the
//!   taskbar, Explorer's or the dock's (`crow_win32::taskbarlist::ThumbBar`).
//! - A small player: Ctrl+M.
//! - Stars, as Windows Media Player gave them: in a song's menu, or clicked in its row where
//!   songs have some. They are written into the file (`System.Rating`), where Windows and other
//!   players see them; what plays is written to when it no longer does.
//! - Lists the Player makes, as Windows Media Player's auto playlists: Recently added (when the
//!   file came to this PC), Recently played and Most played (a song is heard at half of it, or
//!   four minutes; `%LOCALAPPDATA%\CrowShell\player\plays`), Top rated (four and five stars).
//!
//! ```text
//! crowshell-player [files or folders]   # plays them
//! crowshell-player --snapshot out.png [albums|album|artists|songs|films|now|equalizer|queue|
//!                                      drag|details|subtitles|small|most|lyrics]
//! ```
//!
//! Space (or Ctrl+P) plays and pauses, Ctrl+S stops, Ctrl+Left (or Ctrl+B) and Ctrl+Right
//! change the song, the arrows move in it, Ctrl+Up and Ctrl+Down, F8 and F9, or the wheel over
//! what is playing the volume, F7 mutes, Ctrl+F searches, Ctrl+O opens files. While a film is
//! seen: F full screen, M mutes. Ctrl+Shift+F, S and N: faster, slower, normal speed. The button with three dots: speed, sleep timer, subtitles
//! (`.srt` and `.vtt` beside the film, `subtitles.rs`), the film's sound tracks.
//!
//! Known gaps: subtitles inside a film's file; covers cannot be changed; the library looks in
//! Music and Videos only.

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
extern crate crow_win32;

mod covers;
mod engine;
mod equalizer;
mod library;
mod spectrum;
mod store;
mod stretch;
mod subtitles;
mod turns;
mod visual;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crow_render::{
    Align, Backend, Color, Image, Rect, Renderer, TextStyle, WEIGHT_NORMAL, WEIGHT_SEMIBOLD,
};
use crow_theme::window::{CARD, SELECTED};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_DISPLAY, MUTED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, READY, Ui};
use crow_ui::menu::Entry;
use crow_win32::icon::Icon;
use crow_win32::msg::*;
use crow_win32::process::Only;
use crow_win32::tags::{self, Tags};
use crow_win32::taskbarlist::{self, Thumb, ThumbBar};
use crow_win32::transport::{self, Press, Transport};
use crow_win32::video::{self, Video};
use crow_win32::{Hwnd, Placement, PxRect, Win, console, dpi, filesapp, power};

use covers::Covers;
use engine::{Engine, Order};
use equalizer::{BANDS, MOST, PRESETS};
use library::Song;
use store::{Plays, Positions, Repeat, Store};
use subtitles::{Cue, Pane};
use visual::{KINDS, Visual};

const CLASS: &str = "CrowShell.Player";
const OPEN: &str = "CrowShell.Player.Open";
const SIZE: (f32, f32) = (1120.0, 720.0);
const SMALL: (f32, f32) = (420.0, 132.0);
const TITLE_H: f32 = 44.0;
const SIDE_W: f32 = 190.0;
const BAR_H: f32 = 98.0;
const PANEL_W: f32 = 312.0;
const ROW_H: f32 = 36.0;

const M_ENGINE: u32 = WM_APP + 91;
const M_VIDEO: u32 = WM_APP + 92;
const M_KEYS: u32 = WM_APP + 93;

const T_TICK: usize = 1;
/// The controls go away in full screen.
const T_HIDE: usize = 2;
/// The next subtitle.
const T_SUBS: usize = 3;
/// Time to sleep.
const T_SLEEP: usize = 4;
/// What was opened later need not wait any longer for what was opened before.
const T_TURN: usize = 5;

// What can be clicked.
const NAV: u16 = 1;
const LIST: u16 = 2;
const ROW: u16 = 3;
const HEAD: u16 = 4;
const ALBUM: u16 = 5;
const ARTIST: u16 = 6;
const QUEUE: u16 = 7;
const BAND: u16 = 8;
const PRESET: u16 = 9;
const DETAIL: u16 = 11;
/// A row's stars: `row * 5 + stars - 1`.
const STARS: u16 = 12;
/// A list the Player makes ([`AUTOS`]).
const AUTO: u16 = 13;
const VISUAL: Id = (10, 0);
const BACK: Id = (20, 0);
const SEARCH: Id = (21, 0);
const PLAY_ALL: Id = (22, 0);
const SHUFFLE_ALL: Id = (23, 0);
const SCROLL: Id = (24, 0);
const PLAY: Id = (30, 0);
const PREV: Id = (31, 0);
const NEXT: Id = (32, 0);
const STOP: Id = (33, 0);
const SHUFFLE: Id = (34, 0);
const REPEAT: Id = (35, 0);
const MUTE: Id = (36, 0);
const VOLUME: Id = (37, 0);
const SEEK: Id = (38, 0);
const EQUALIZER: Id = (39, 0);
const UPNEXT: Id = (40, 0);
const FULL: Id = (41, 0);
const MINI: Id = (42, 0);
const SONG: Id = (43, 0);
const EQ_ON: Id = (44, 0);
const KEEP: Id = (45, 0);
const CLEAR: Id = (46, 0);
const NAME: Id = (47, 0);
const SAVE_DETAILS: Id = (48, 0);
const CLOSE_DETAILS: Id = (49, 0);
const MORE: Id = (50, 0);
const REPLACE: Id = (52, 0);
const SPEED: Id = (51, 0);

// The menu of a song.
const P_PLAY: usize = 1;
const P_NEXT: usize = 2;
const P_LAST: usize = 3;
const P_ALBUM: usize = 4;
const P_ARTIST: usize = 5;
const P_FOLDER: usize = 6;
const P_OFF: usize = 7;
const P_DELETE: usize = 8;
const P_DETAILS: usize = 9;
/// To 15: so many stars.
const P_RATE: usize = 10;

// The menu of everything else.
const P_OPEN: usize = 20;
const P_OPEN_FOLDER: usize = 21;
const P_OPEN_SUBS: usize = 22;
const P_SOONER: usize = 23;
const P_LATER: usize = 24;
const P_SLEEP_OFF: usize = 25;
const P_SLEEP_SONG: usize = 26;
const P_NO_SUBS: usize = 27;
const P_LYRICS: usize = 28;
const P_SLEEP: usize = 40;
const P_SPEED: usize = 60;
const P_SUBS: usize = 100;
const P_TRACK: usize = 200;

const SPEEDS: [f32; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
/// After so many minutes.
const SLEEPS: [u32; 5] = [15, 30, 45, 60, 90];
/// Songs as long as this go on where they were left, as films do (seconds).
const LONG: f64 = 1200.0;

const NAVS: [(char, &str); 5] = [
    ('\u{E768}', "Now playing"),
    ('\u{E93C}', "Albums"),
    ('\u{E77B}', "Artists"),
    ('\u{E8D6}', "Songs"),
    ('\u{E8B2}', "Films"),
];

/// Lists the Player makes, as Windows Media Player's auto playlists; each is shown when it has
/// songs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Auto {
    Added,
    Played,
    Most,
    Rated,
}

const AUTOS: [(Auto, char, &str); 4] = [
    (Auto::Added, '\u{E710}', "Recently added"),
    (Auto::Played, '\u{E81C}', "Recently played"),
    (Auto::Most, '\u{EB51}', "Most played"),
    (Auto::Rated, '\u{E734}', "Top rated"),
];

/// Songs in such a list, at most.
const AUTO_MOST: usize = 100;

#[derive(Clone, PartialEq, Debug)]
enum View {
    Now,
    Albums,
    Album(usize),
    Artists,
    Artist(usize),
    Songs,
    Films,
    /// One of the user's lists.
    List(usize),
    Auto(Auto),
}

impl View {
    fn nav(&self) -> Option<usize> {
        match self {
            View::Now => Some(0),
            View::Albums | View::Album(_) => Some(1),
            View::Artists | View::Artist(_) => Some(2),
            View::Songs => Some(3),
            View::Films => Some(4),
            View::List(_) | View::Auto(_) => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Column {
    Number,
    Title,
    Artist,
    Album,
    Time,
    Rating,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Panel {
    None,
    Queue,
    Equalizer,
    Details,
    Lyrics,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    Seek(f32),
    Volume,
    Band(usize),
    Scroll,
    /// A song of the queue, by its place in the order, to where the mouse is.
    Queue(usize, f32),
}

struct Album {
    title: String,
    by: String,
    year: u32,
    songs: Vec<Rc<Song>>,
}

struct Artist {
    name: String,
    albums: usize,
    songs: Vec<Rc<Song>>,
}

/// What the menu was opened on.
enum Target {
    Song(Rc<Song>),
    /// In the queue.
    Queued(usize),
    List(usize),
}

/// What a song says about itself, being changed.
struct Details {
    song: Rc<Song>,
    fields: [Field; DETAILS.len()],
    at: usize,
    busy: bool,
}

const DETAILS: [&str; 7] = [
    "Title",
    "Artist",
    "Album",
    "Album artist",
    "Genre",
    "Year",
    "Track",
];

/// A film's subtitles.
#[derive(Default)]
struct Subtitles {
    files: Vec<(String, PathBuf)>,
    chosen: Option<usize>,
    cues: Vec<Cue>,
    /// They come so much later than they say (seconds).
    delay: f64,
    pane: Option<Pane>,
}

enum News {
    Library(Vec<Song>),
    /// Files to play, and a file of subtitles.
    Open(Vec<PathBuf>),
    /// The songs of files that were opened: which of those asked for, and whether they are
    /// added to what plays.
    Gathered(u64, Vec<Song>, bool),
    Subtitles(PathBuf),
    /// The subtitles beside a film, and what the first says if they are shown.
    Beside(
        PathBuf,
        Vec<(String, PathBuf)>,
        Option<std::io::Result<Vec<Cue>>>,
    ),
    /// What a file says about itself was changed.
    Changed(PathBuf, Result<(), String>),
    /// A file was given stars, or not.
    Rated(PathBuf, u32, Result<(), String>),
    /// The picture of what is playing, for the rest of Windows.
    Art(PathBuf, Vec<u8>),
    /// The words of a song, if it has them.
    Lyrics(PathBuf, Option<String>),
}

/// Songs read to be played, or (`true`) added to what plays.
type Gathered = (Vec<Song>, bool);

struct Player {
    win: Option<Win>,
    big: TextStyle,
    time: TextStyle,
    play: TextStyle,
    store: Store,
    songs: Vec<Rc<Song>>,
    albums: Vec<Album>,
    artists: Vec<Artist>,
    lists: Vec<PathBuf>,
    view: View,
    back: Vec<(View, f32)>,
    scroll: f32,
    /// How high what is scrolled is, and where it was drawn.
    tall: f32,
    list: Rect,
    /// The songs of the view.
    rows: Vec<Rc<Song>>,
    sort: Option<(Column, bool)>,
    selected: Option<usize>,
    /// Where the selected row was drawn, when it was seen whole: the menu key opens its menu.
    selected_at: Option<Rect>,
    search: Field,
    searching: bool,
    queue: Vec<Rc<Song>>,
    /// The places in the queue in the order they are played, and which is playing.
    order: Vec<usize>,
    at: Option<usize>,
    engine: Engine,
    video: Option<Video>,
    visual: Option<Visual>,
    /// Where the visualization is, as it was last told.
    placed: Option<(Option<visual::Edges>, bool)>,
    transport: Option<Transport>,
    panel: Panel,
    /// The name of a list being saved.
    naming: Option<Field>,
    /// The name of a playlist there is already: whether to replace it is asked.
    taken: Option<String>,
    full: Option<Placement>,
    /// The controls are seen in full screen.
    bar: bool,
    /// Where the window was before it was made small.
    small: Option<PxRect>,
    drag: Option<Drag>,
    /// Where the sliders are, after they were drawn.
    seek_r: Rect,
    volume_r: Rect,
    bands_r: Rect,
    /// The volume before it was muted.
    loud: f32,
    covers: Covers,
    note: Option<String>,
    target: Option<Target>,
    news: (Sender<News>, Receiver<News>),
    /// What to play at the start.
    files: Vec<PathBuf>,
    dice: u64,
    /// The visualization in a snapshot.
    shot: Option<Image>,
    demo: bool,
    speed: f32,
    subs: Subtitles,
    positions: Positions,
    /// What plays, and where a film is to go on.
    running: Option<Rc<Song>>,
    resume_at: Option<f64>,
    /// It stops by itself then, or when this song ends.
    sleep: Option<Instant>,
    stop_after: bool,
    /// So many in a row could not be played.
    failures: usize,
    /// When files were opened last, from elsewhere.
    opened: Option<Instant>,
    /// Files being read on threads to be played, and the last of them that was played.
    gathering: turns::Turns<Gathered>,
    played: Option<u64>,
    details: Option<Details>,
    /// The song whose details were changed.
    follow: Option<PathBuf>,
    /// Stars given in this window, before the library knows them.
    rated: HashMap<PathBuf, u32>,
    /// Stars not yet in their files: what is playing can't be written to.
    unrated: Vec<Unwritten>,
    /// Files being written to on threads, which are not left half written.
    writing: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// How often songs were heard, and whether what plays was, yet.
    plays: Plays,
    counted: bool,
    /// Buttons in the window's preview on the taskbar.
    thumbs: Option<Thumbs>,
    /// Where the queue's rows were drawn: the top, the place in the order of the first, and
    /// how many.
    queue_rows: (f32, usize, usize),
    /// The words of the song they were read for (`None` while they are read), and how far
    /// they are scrolled.
    lyrics: Option<(PathBuf, Option<String>)>,
    lyrics_scroll: f32,
}

/// The song before, play or pause, and the next, in the window's preview on the taskbar, as
/// Windows Media Player had them.
struct Thumbs {
    bar: ThumbBar,
    /// Before, play, pause, next.
    icons: [Icon; 4],
}

const THUMB_PREV: u32 = 1;
const THUMB_PLAY: u32 = 2;
const THUMB_NEXT: u32 = 3;

/// The pictures of those buttons: white signs with a shadow, which are seen on dark previews
/// and light ones.
fn thumb_icons(r: &Renderer, dpi: u32) -> Option<[Icon; 4]> {
    let px = dpi::to_px(16.0, dpi).clamp(16, 64) as u32;
    let one = |g| {
        let p = thumb_picture(r, g, px)?;
        Icon::from_pixels(p.width, p.height, &p.data)
    };
    Some([
        one('\u{F8AC}')?,
        one('\u{F5B0}')?,
        one('\u{F8AE}')?,
        one('\u{F8AD}')?,
    ])
}

fn thumb_picture(r: &Renderer, glyph: char, px: u32) -> Option<crow_render::Pixels> {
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
    let g = glyph.encode_utf16(&mut b);
    raster.draw(area, |c| {
        let shade = Rect::new(0.0, size / 16.0, size, size);
        c.text(g, &style, shade, Color::rgba(0, 0, 0, 0.55));
        c.text(g, &style, Rect::new(0.0, 0.0, size, size), white(1.0));
    });
    Some(raster.read(area))
}

/// Stars to write into a file, and those being written.
struct Unwritten {
    path: PathBuf,
    rating: u32,
    writing: Option<u32>,
}

/// One file is being written to, until this goes.
struct Writing(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Writing {
    fn new(n: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> Self {
        n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(n.clone())
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The stars of a rating, as text: "★★★☆☆".
fn star_text(stars: u32) -> String {
    (1..=5)
        .map(|n| if n <= stars { '\u{2605}' } else { '\u{2606}' })
        .collect()
}

fn minutes(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

fn white(a: f32) -> Color {
    Color::rgba(255, 255, 255, a)
}

fn count(n: usize, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

impl Player {
    fn new(r: &Renderer) -> crow_render::Result<Self> {
        let store = Store::load();
        Ok(Self {
            win: None,
            big: r.text_style(FONT_DISPLAY, 24.0, WEIGHT_SEMIBOLD, Align::Leading)?,
            time: r.text_style(FONT, 11.0, WEIGHT_NORMAL, Align::Center)?,
            play: r.text_style(crow_theme::FONT_ICONS, 22.0, WEIGHT_NORMAL, Align::Center)?,
            loud: store.volume,
            store,
            songs: Vec::new(),
            albums: Vec::new(),
            artists: Vec::new(),
            lists: Vec::new(),
            view: View::Albums,
            back: Vec::new(),
            scroll: 0.0,
            tall: 0.0,
            list: Rect::default(),
            rows: Vec::new(),
            sort: None,
            selected: None,
            selected_at: None,
            search: Field::default(),
            searching: false,
            queue: Vec::new(),
            order: Vec::new(),
            at: None,
            engine: Engine::new(None, 0),
            video: None,
            visual: None,
            placed: None,
            transport: None,
            panel: Panel::None,
            naming: None,
            taken: None,
            full: None,
            bar: true,
            small: None,
            drag: None,
            seek_r: Rect::default(),
            volume_r: Rect::default(),
            bands_r: Rect::default(),
            covers: Covers::new(r)?,
            note: None,
            target: None,
            news: channel(),
            files: Vec::new(),
            dice: 1,
            shot: None,
            demo: false,
            speed: 1.0,
            subs: Subtitles::default(),
            positions: Positions::load(),
            running: None,
            resume_at: None,
            sleep: None,
            stop_after: false,
            failures: 0,
            opened: None,
            gathering: Default::default(),
            played: None,
            details: None,
            follow: None,
            rated: HashMap::new(),
            unrated: Vec::new(),
            writing: Default::default(),
            plays: Plays::load(),
            counted: false,
            thumbs: None,
            queue_rows: (0.0, 0, 0),
            lyrics: None,
            lyrics_scroll: 0.0,
        })
    }

    fn start(&mut self, win: Win, cx: &Cx<'_>) {
        self.win = Some(win);
        win.clip_children();
        self.engine = Engine::new(Some(win), M_ENGINE);
        self.set_volume(self.store.volume);
        self.tune();
        match Visual::new(win, self.engine.shared.clone()) {
            Ok(v) => {
                v.set_kind(self.store.visual);
                self.visual = Some(v);
            }
            Err(e) => eprintln!("visualization: {e}"),
        }
        if !silent() {
            match Transport::new(win, M_KEYS) {
                Ok(t) => self.transport = Some(t),
                Err(e) => eprintln!("media keys: {e}"),
            }
        }
        self.covers.start(win);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        self.dice = now.map_or(1, |d| d.as_nanos() as u64) | 1;
        self.learn(library::kept());
        self.look(cx);
        let files = std::mem::take(&mut self.files);
        if !files.is_empty() {
            self.opened = Some(Instant::now());
            self.open(&files, cx);
        }
    }

    /// Looks through the folders, on a thread.
    fn look(&mut self, cx: &Cx<'_>) {
        let known: Vec<Song> = self.songs.iter().map(|s| Song::clone(s)).collect();
        cx.work(&self.news.0, move || {
            library::look(library::files(), &known).map(News::Library)
        });
        self.lists = library::lists();
    }

    /// Sorts the library into albums and artists.
    fn learn(&mut self, songs: Vec<Song>) {
        self.songs = songs.into_iter().map(Rc::new).collect();
        let music = || self.songs.iter().filter(|s| !s.film());
        let mut albums: Vec<Album> = Vec::new();
        let mut places = HashMap::new();
        for s in music().filter(|s| !s.album.is_empty()) {
            let by = match s.album_artist.is_empty() {
                // Albums of several are one when they are in one folder.
                true => s.path.parent().map(|p| p.to_string_lossy().into_owned()),
                false => None,
            };
            let key = (
                s.album.to_lowercase(),
                by.unwrap_or_else(|| s.album_artist.to_lowercase()),
            );
            let i = *places.entry(key).or_insert_with(|| {
                albums.push(Album {
                    title: s.album.clone(),
                    by: s.by().to_string(),
                    year: s.year,
                    songs: Vec::new(),
                });
                albums.len() - 1
            });
            let a = &mut albums[i];
            if s.album_artist.is_empty() && a.by != s.artist {
                a.by = "Several artists".into();
            }
            a.songs.push(s.clone());
        }
        for a in &mut albums {
            a.songs.sort_by(|a, b| library::in_album(a, b));
        }
        albums.sort_by_cached_key(|a| (a.by.to_lowercase(), a.year, a.title.to_lowercase()));

        let mut by: std::collections::BTreeMap<String, Artist> = Default::default();
        for s in music() {
            let a = by.entry(s.by().to_lowercase()).or_insert_with(|| Artist {
                name: s.by().to_string(),
                albums: 0,
                songs: Vec::new(),
            });
            a.songs.push(s.clone());
        }
        let mut artists: Vec<Artist> = by.into_values().collect();
        for a in &mut artists {
            a.songs.sort_by(|x, y| {
                let album = (x.year, &x.album).cmp(&(y.year, &y.album));
                album.then_with(|| library::in_album(x, y))
            });
            let mut names: Vec<&str> = a.songs.iter().map(|s| s.album.as_str()).collect();
            names.dedup();
            a.albums = names.iter().filter(|n| !n.is_empty()).count();
        }
        (self.albums, self.artists) = (albums, artists);
        self.fill();
    }

    /// The songs of the view, searched and sorted.
    fn fill(&mut self) {
        let words: Vec<String> = match self.searching || !self.search.text.is_empty() {
            true => self
                .search
                .text
                .to_lowercase()
                .split_whitespace()
                .map(String::from)
                .collect(),
            false => Vec::new(),
        };
        let mut rows: Vec<Rc<Song>> = match &self.view {
            View::Album(i) => self.albums.get(*i).map(|a| a.songs.clone()),
            View::Artist(i) => self.artists.get(*i).map(|a| a.songs.clone()),
            View::Films => Some(self.songs.iter().filter(|s| s.film()).cloned().collect()),
            View::List(i) => self.lists.get(*i).map(|f| {
                let known = self.by_file();
                let files = library::read_list(f).into_iter();
                let song = |p: PathBuf| match known.get(p.as_path()) {
                    Some(s) => Rc::clone(s),
                    None => Rc::new(Song::plain(&p)),
                };
                files.map(song).collect()
            }),
            View::Auto(a) => Some(self.auto(*a)),
            View::Songs => {
                let mut v: Vec<Rc<Song>> =
                    self.songs.iter().filter(|s| !s.film()).cloned().collect();
                if self.sort.is_none() {
                    v.sort_by_cached_key(|s| s.title.to_lowercase());
                }
                Some(v)
            }
            _ => None,
        }
        .unwrap_or_default();
        if !words.is_empty() && !matches!(self.view, View::Album(_)) {
            rows.retain(|s| {
                let text = format!("{} {} {} {}", s.title, s.artist, s.album_artist, s.album);
                let text = text.to_lowercase();
                words.iter().all(|w| text.contains(w.as_str()))
            });
        }
        if let Some((c, down)) = self.sort {
            // What is compared, made once for each song.
            let text = |s: &Song| match c {
                Column::Title | Column::Rating => (s.title.to_lowercase(), String::new()),
                Column::Artist => (s.by().to_lowercase(), s.album.to_lowercase()),
                Column::Album => (s.album.to_lowercase(), String::new()),
                Column::Number | Column::Time => Default::default(),
            };
            let rated = &self.rated;
            let stars = |s: &Song| library::stars(rated.get(&s.path).copied().unwrap_or(s.rating));
            let mut keyed: Vec<_> = rows.into_iter().map(|s| (text(&s), s)).collect();
            keyed.sort_by(|(ta, a), (tb, b)| {
                let o = match c {
                    Column::Number => library::in_album(a, b),
                    Column::Title | Column::Artist => ta.cmp(tb),
                    Column::Album => ta.cmp(tb).then_with(|| library::in_album(a, b)),
                    Column::Time => a.seconds.total_cmp(&b.seconds),
                    // The best first, then by name.
                    Column::Rating => stars(b).cmp(&stars(a)).then_with(|| ta.cmp(tb)),
                };
                if down { o.reverse() } else { o }
            });
            rows = keyed.into_iter().map(|(_, s)| s).collect();
        }
        self.rows = rows;
        self.selected = None;
    }

    /// The songs of a list the Player makes, the first first.
    fn auto(&self, a: Auto) -> Vec<Rc<Song>> {
        let music = self.songs.iter().filter(|s| !s.film());
        let mut v: Vec<(u64, u64, &Rc<Song>)> = match a {
            Auto::Added => music
                .filter(|s| s.added > 0)
                .map(|s| (s.added, 0, s))
                .collect(),
            Auto::Played | Auto::Most => music
                .filter_map(|s| {
                    let (n, last) = self.plays.of(&s.path);
                    match a {
                        _ if n == 0 => None,
                        Auto::Most => Some((u64::from(n), last, s)),
                        _ => Some((last, 0, s)),
                    }
                })
                .collect(),
            // Four and five stars, as Windows Media Player's list had them.
            Auto::Rated => music
                .filter_map(|s| {
                    let n = library::stars(self.rating(s));
                    (n >= 4).then_some((u64::from(n), 0, s))
                })
                .collect(),
        };
        // Of the same, the library's order.
        v.sort_by_key(|a| std::cmp::Reverse((a.0, a.1)));
        let most = if a == Auto::Rated {
            usize::MAX
        } else {
            AUTO_MOST
        };
        v.into_iter().take(most).map(|t| t.2.clone()).collect()
    }

    /// Whether such a list has songs, to be shown.
    fn has_auto(&self, a: Auto) -> bool {
        let mut music = self.songs.iter().filter(|s| !s.film());
        match a {
            Auto::Added => music.any(|s| s.added > 0),
            Auto::Played | Auto::Most => music.any(|s| self.plays.of(&s.path).0 > 0),
            Auto::Rated => music.any(|s| library::stars(self.rating(s)) >= 4),
        }
    }

    /// A song was heard: half of it, or four minutes.
    fn count_play(&mut self) {
        let Some(s) = self.running.clone().filter(|_| !self.counted && !self.demo) else {
            return;
        };
        let (at, long) = self.time();
        if heard(at, long) {
            self.counted = true;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            self.plays.heard(&s.path, now.map_or(0, |d| d.as_secs()));
            self.plays.save();
        }
    }

    /// The library by its files, to find many of them in it.
    fn by_file(&self) -> HashMap<&Path, &Rc<Song>> {
        self.songs.iter().map(|s| (s.path.as_path(), s)).collect()
    }

    fn go(&mut self, view: View) {
        if view == self.view {
            return;
        }
        let old = std::mem::replace(&mut self.view, view);
        self.back.push((old, self.scroll));
        self.back.drain(..self.back.len().saturating_sub(30));
        self.scroll = 0.0;
        self.sort = None;
        self.fill();
    }

    fn go_back(&mut self) {
        if let Some((v, s)) = self.back.pop() {
            self.view = v;
            self.sort = None;
            self.fill();
            self.scroll = s;
        }
    }

    // --- Playing ---

    fn chance(&mut self, n: usize) -> usize {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 7;
        self.dice ^= self.dice << 17;
        (self.dice >> 20) as usize % n.max(1)
    }

    fn now(&self) -> Option<Rc<Song>> {
        let i = *self.order.get(self.at?)?;
        self.queue.get(i).cloned()
    }

    /// Puts the queue in order, `first` playing.
    fn arrange(&mut self, first: usize) {
        let n = self.queue.len();
        self.order = (0..n).collect();
        self.at = (n > 0).then_some(first.min(n.saturating_sub(1)));
        if self.store.shuffle && n > 1 {
            self.order.swap(0, first);
            for i in (2..n).rev() {
                let j = 1 + self.chance(i);
                self.order.swap(i, j);
            }
            self.at = Some(0);
        }
    }

    fn play_all(&mut self, songs: Vec<Rc<Song>>, first: usize, cx: &Cx<'_>) {
        if songs.is_empty() {
            return;
        }
        self.queue = songs;
        self.failures = 0;
        self.arrange(first);
        self.begin(cx);
    }

    /// Plays files and folders.
    fn open(&mut self, files: &[PathBuf], cx: &Cx<'_>) {
        self.gather(files, false, cx);
    }

    /// Reads on a thread what is in folders and lists, and what songs say about themselves,
    /// to play them or (`add`) add them to what plays: a folder on a share takes a while to go
    /// through, and one that is gone keeps whoever looks waiting for 20 s.
    fn gather(&mut self, files: &[PathBuf], add: bool, cx: &Cx<'_>) {
        let files = files.to_vec();
        let n = self.gathering.ask(Instant::now());
        cx.work(&self.news.0, move || {
            let mut all = Vec::new();
            for f in &files {
                if f.is_dir() {
                    all.extend(library::files_in(std::slice::from_ref(f)));
                } else if library::is_list(f) {
                    all.extend(library::read_list(f));
                } else {
                    all.push(f.clone());
                }
            }
            // Reading many would take a while.
            let few = all.len() < 30;
            let songs = all
                .iter()
                .map(|p| if few { Song::read(p) } else { Song::plain(p) })
                .collect();
            Some(News::Gathered(n, songs, add))
        });
    }

    /// Songs that were read.
    fn gathered(&mut self, n: u64, songs: Vec<Song>, add: bool, cx: &Cx<'_>) {
        self.gathering.came(n, (songs, add));
        self.take_turns(cx);
    }

    /// What was read is played, what the library knows of it: in the order it was asked for,
    /// but what is read at once doesn't wait long for a share that doesn't answer. What was
    /// to be played and comes after something opened later is not.
    fn take_turns(&mut self, cx: &Cx<'_>) {
        let (ready, wake) = self.gathering.ready(Instant::now());
        match wake {
            Some(at) => {
                let ms = at.saturating_duration_since(Instant::now()).as_millis() + 1;
                cx.timer(T_TURN, ms.clamp(1, 60_000) as u32);
            }
            None => cx.stop(T_TURN),
        }
        for (n, (songs, add)) in ready {
            if !add {
                if self.played.is_some_and(|p| p > n) {
                    continue;
                }
                self.played = Some(n);
            }
            let known = self.by_file();
            let songs: Vec<Rc<Song>> = songs
                .into_iter()
                .map(|s| match known.get(s.path.as_path()) {
                    Some(k) => Rc::clone(k),
                    None => Rc::new(s),
                })
                .collect();
            if add {
                for song in songs {
                    self.add(song, false, cx);
                }
            } else {
                self.play_all(songs, 0, cx);
            }
        }
    }

    /// Plays what another start of the Player was asked to. Of several files that were opened
    /// at once, each comes by itself: they are played one after the other.
    fn left(&mut self, files: &[PathBuf], cx: &Cx<'_>) {
        let soon = |t: Instant| t.elapsed() < Duration::from_millis(1500);
        let more = self.opened.replace(Instant::now()).is_some_and(soon);
        // Not looked at here: whether one is a folder is known by its name.
        let plain = |f: &PathBuf| library::playable(f) && !library::is_list(f);
        let playing = self.at.is_some() || self.gathering.pending();
        self.gather(files, more && playing && files.iter().all(plain), cx);
    }

    /// What is playing can't be played: on to the next, unless none of them can.
    fn failed(&mut self, why: String, cx: &Cx<'_>) {
        self.failures += 1;
        let next = self.following().filter(|n| Some(*n) != self.at);
        match next.filter(|_| self.failures < self.order.len()) {
            Some(n) => {
                self.at = Some(n);
                self.begin(cx);
            }
            None => self.stop(cx),
        }
        self.note = Some(why);
    }

    /// Plays the one that is its turn.
    fn begin(&mut self, cx: &Cx<'_>) {
        let Some(song) = self.now() else { return };
        // Films are Video's, where it is installed; here they play by Media Foundation.
        if song.film() && self.win.is_some() && in_video(&song.path) {
            self.stop(cx);
            self.note = Some(format!("{} plays in Video", song.title));
            return;
        }
        self.remember();
        self.running = Some(song.clone());
        self.counted = false;
        self.note = None;
        let left = match song.film() || song.seconds >= LONG {
            true => self.positions.of(&song.path),
            false => None,
        };
        self.resume_at = left.filter(|_| song.film());
        if let Some(at) = left {
            self.note = Some(format!("Goes on at {}", minutes(at)));
        }
        self.find_subtitles(&song, cx);
        if song.film() {
            self.engine.tell(Order::Stop);
            if let Err(e) = self.film(&song) {
                self.note = Some(format!("Can't play it: {}", e.message().trim()));
            }
        } else {
            self.video = None;
            let from = left.unwrap_or(0.0);
            self.engine.tell(Order::Play(song.path.clone(), from));
            self.after();
        }
        self.tell_windows(&song, cx);
        cx.timer(T_TICK, 500);
        if let Some(w) = self.win {
            w.set_title(&format!("{} \u{2013} Player", song.title));
        }
        power::keep_display_on(song.film());
        self.write_ratings(cx);
        self.show_thumbs(true);
        self.read_lyrics(cx);
    }

    fn film(&mut self, song: &Song) -> crow_win32::Result<()> {
        let (Some(win), Some(visual)) = (self.win, &self.visual) else {
            return Ok(());
        };
        let v = match self.video.take() {
            Some(v) => v,
            None => Video::new(visual.win(), win, M_VIDEO)?,
        };
        let loud = if silent() { 0.0 } else { self.store.volume };
        v.set_volume(f64::from(loud * loud))?;
        v.open(&song.path)?;
        v.play()?;
        self.video = Some(v);
        if self.view != View::Now {
            self.go(View::Now);
        }
        Ok(())
    }

    /// Tells the engine what comes after this one.
    fn after(&self) {
        let next = match self.store.repeat {
            _ if self.stop_after => None,
            Repeat::One => self.at,
            _ => self.following(),
        };
        let song = next.and_then(|n| self.queue.get(*self.order.get(n)?));
        let path = song.filter(|s| !s.film()).map(|s| s.path.clone());
        self.engine.tell(Order::Next(path));
    }

    /// The place in the order that comes next.
    fn following(&self) -> Option<usize> {
        let n = self.at? + 1;
        match self.store.repeat {
            _ if n < self.order.len() => Some(n),
            Repeat::All => Some(0),
            _ => None,
        }
    }

    /// What the rest of Windows shows.
    fn tell_windows(&self, song: &Song, cx: &Cx<'_>) {
        let Some(t) = &self.transport else { return };
        let _ = t.show(&to_show(song, None));
        let _ = t.state(transport::State::Playing);
        let _ = t.at(0.0, song.seconds);
        let path = song.path.clone();
        cx.work(&self.news.0, move || {
            let b = crow_win32::files::picture_in(&path.to_string_lossy(), 256)?;
            let p = crow_render::Pixels {
                width: b.width,
                height: b.height,
                data: b.data,
            };
            let f =
                std::env::temp_dir().join(format!("crowshell-cover-{}.png", std::process::id()));
            Renderer::new().ok()?.save(&p, &f.to_string_lossy()).ok()?;
            let bytes = std::fs::read(&f).ok()?;
            let _ = std::fs::remove_file(&f);
            Some(News::Art(path, bytes))
        });
    }

    fn playing(&self) -> bool {
        if self.demo {
            return true;
        }
        match &self.video {
            Some(v) => !v.paused(),
            None => {
                self.at.is_some()
                    && self
                        .engine
                        .shared
                        .playing
                        .load(std::sync::atomic::Ordering::Relaxed)
            }
        }
    }

    /// Where it is, and how long it is.
    fn time(&self) -> (f64, f64) {
        if self.demo {
            return (83.0, 241.0);
        }
        match &self.video {
            Some(v) => (v.at(), v.seconds()),
            None if self.at.is_some() => (self.engine.shared.at(), self.engine.shared.seconds()),
            None => (0.0, 0.0),
        }
    }

    fn set_state(&self, s: transport::State) {
        if let Some(t) = &self.transport {
            let _ = t.state(s);
            let (at, long) = self.time();
            let _ = t.at(at, long);
        }
        if let Some(v) = &self.visual {
            v.wake();
        }
    }

    fn toggle(&mut self, cx: &Cx<'_>) {
        if self.at.is_none() {
            let (songs, first) = match self.rows.is_empty() {
                false => (self.rows.clone(), self.selected.unwrap_or(0)),
                true => {
                    let music = self.songs.iter().filter(|s| !s.film());
                    (music.cloned().collect(), 0)
                }
            };
            return match self.queue.is_empty() {
                true => self.play_all(songs, first, cx),
                false => {
                    self.arrange(0);
                    self.begin(cx);
                }
            };
        }
        match self.playing() {
            true => self.pause(cx),
            false => self.resume(cx),
        }
    }

    fn pause(&mut self, cx: &Cx<'_>) {
        match &self.video {
            Some(v) => drop(v.pause()),
            None => self.engine.tell(Order::Pause),
        }
        cx.stop(T_TICK);
        self.remember();
        self.tick_subtitles(cx);
        self.set_state(transport::State::Paused);
        self.show_thumbs(false);
        power::keep_display_on(false);
    }

    fn resume(&mut self, cx: &Cx<'_>) {
        match &self.video {
            Some(v) => {
                let _ = v.play();
                power::keep_display_on(true);
            }
            None => self.engine.tell(Order::Resume),
        }
        cx.timer(T_TICK, 500);
        self.tick_subtitles(cx);
        self.set_state(transport::State::Playing);
        self.show_thumbs(true);
    }

    fn stop(&mut self, cx: &Cx<'_>) {
        self.remember();
        self.running = None;
        self.subs.chosen = None;
        self.subs.cues.clear();
        self.tick_subtitles(cx);
        self.engine.tell(Order::Stop);
        self.video = None;
        self.at = None;
        cx.stop(T_TICK);
        self.set_state(transport::State::Stopped);
        self.show_thumbs(false);
        power::keep_display_on(false);
        if let Some(w) = self.win {
            w.set_title("Player");
        }
        self.write_ratings(cx);
    }

    /// To the next one; `by_itself`: the last one ended.
    fn next(&mut self, by_itself: bool, cx: &Cx<'_>) {
        if by_itself && std::mem::take(&mut self.stop_after) {
            return self.stop(cx);
        }
        let one = by_itself && self.store.repeat == Repeat::One;
        match if one { self.at } else { self.following() } {
            Some(n) => {
                self.at = Some(n);
                self.begin(cx);
            }
            None => self.stop(cx),
        }
    }

    fn previous(&mut self, cx: &Cx<'_>) {
        // From the beginning first, as everywhere.
        if self.time().0 > 3.0 {
            return self.seek(0.0);
        }
        if let Some(n) = self.at {
            self.at = Some(n.saturating_sub(1));
            self.begin(cx);
        }
    }

    fn seek(&mut self, to: f64) {
        match &self.video {
            Some(v) => drop(v.seek(to)),
            None => {
                self.engine.tell(Order::Seek(to));
                // The order may be lost with what was made ready.
                self.after();
            }
        }
        if let Some(t) = &self.transport {
            let _ = t.at(to, self.time().1);
        }
    }

    fn set_volume(&mut self, v: f32) {
        self.store.volume = v.clamp(0.0, 1.0);
        let v = match silent() {
            true => 0.0,
            false => self.store.volume,
        };
        self.engine.tell(Order::Volume(v));
        if let Some(film) = &self.video {
            let _ = film.set_volume(f64::from(v * v));
        }
    }

    fn tune(&self) {
        let g = self.store.equalizer.then_some(self.store.gains);
        self.engine.tell(Order::Equalizer(g));
    }

    // --- What else there is ---

    /// Keeps where a film or a long recording is.
    fn remember(&mut self) {
        let Some(s) = self.running.clone().filter(|_| !self.demo) else {
            return;
        };
        let (at, long) = self.time();
        if long > 0.0 && (s.film() || long >= LONG) {
            self.positions.keep(&s.path, at, long);
        }
    }

    fn set_speed(&mut self, v: f32, cx: &Cx<'_>) {
        self.speed = v.clamp(SPEEDS[0], SPEEDS[SPEEDS.len() - 1]);
        if let Some(film) = &self.video {
            let _ = film.set_speed(f64::from(self.speed));
        }
        self.engine.tell(Order::Speed(self.speed));
        // What was made ready may be lost.
        if self.video.is_none() && self.at.is_some() {
            self.after();
        }
        self.tick_subtitles(cx);
    }

    /// To the next of the speeds.
    fn change_speed(&mut self, faster: bool, cx: &Cx<'_>) {
        let mut all = SPEEDS.iter();
        let to = match faster {
            true => all.find(|s| **s > self.speed + 0.01),
            false => all.rfind(|s| **s < self.speed - 0.01),
        };
        if let Some(v) = to {
            self.set_speed(*v, cx);
        }
    }

    fn set_sleep(&mut self, minutes: Option<u32>, cx: &Cx<'_>) {
        self.stop_after = false;
        self.sleep = minutes.map(|m| Instant::now() + Duration::from_secs(u64::from(m) * 60));
        self.note = match minutes {
            Some(m) => {
                cx.timer(T_SLEEP, m * 60_000);
                Some(format!("Stops in {m} minutes"))
            }
            None => {
                cx.stop(T_SLEEP);
                Some("Sleep timer off".into())
            }
        };
        self.after();
    }

    /// Looks for the subtitles of what begins.
    /// Looks on a thread for the subtitles beside a film: its folder may be on a share that
    /// takes a while, or is gone and keeps whoever looks waiting for 20 s.
    fn find_subtitles(&mut self, song: &Song, cx: &Cx<'_>) {
        self.subs.files = Vec::new();
        self.subs.delay = 0.0;
        self.choose_subtitles(None);
        if !song.film() {
            return;
        }
        let (film, shown) = (song.path.clone(), self.store.subtitles);
        cx.work(&self.news.0, move || {
            let files = subtitles::beside(&film);
            let first = files.first().filter(|_| shown);
            let cues = first.map(|(_, f)| subtitles::read(f));
            Some(News::Beside(film, files, cues))
        });
    }

    fn found_subtitles(
        &mut self,
        film: PathBuf,
        files: Vec<(String, PathBuf)>,
        cues: Option<std::io::Result<Vec<Cue>>>,
        cx: &Cx<'_>,
    ) {
        if self.running.as_ref().is_none_or(|s| s.path != film) || !self.subs.files.is_empty() {
            return;
        }
        self.subs.files = files;
        if let Some(r) = cues {
            self.subs.chosen = Some(0);
            self.subs.cues = Vec::new();
            self.take_cues(r);
        }
        self.tick_subtitles(cx);
    }

    fn choose_subtitles(&mut self, which: Option<usize>) {
        self.subs.chosen = which.filter(|i| *i < self.subs.files.len());
        self.subs.cues = Vec::new();
        let Some((_, file)) = self.subs.chosen.map(|i| &self.subs.files[i]) else {
            return;
        };
        let r = subtitles::read(file);
        self.take_cues(r);
    }

    fn take_cues(&mut self, r: std::io::Result<Vec<Cue>>) {
        match r {
            Ok(c) if !c.is_empty() => self.subs.cues = c,
            Ok(_) => self.note = Some("There are no subtitles in that file".into()),
            Err(e) => self.note = Some(format!("Can't read the subtitles: {e}")),
        }
    }

    /// Where the film itself is on the screen, if it is seen.
    fn film_area(&self) -> Option<PxRect> {
        let (win, video) = (self.win?, self.video.as_ref()?);
        let (Some(at), false) = self.placed? else {
            return None;
        };
        if win.hwnd().is_minimized() {
            return None;
        }
        let (l, t) = win.client_to_screen(at.0, at.1);
        let (w, h) = (at.2 - at.0, at.3 - at.1);
        let (fw, fh) = video.size().unwrap_or((w.max(1) as u32, h.max(1) as u32));
        let k = (w as f32 / fw as f32).min(h as f32 / fh as f32);
        let (fw, fh) = ((fw as f32 * k) as i32, (fh as f32 * k) as i32);
        let (x, y) = (l + (w - fw) / 2, t + (h - fh) / 2);
        Some(PxRect {
            left: x,
            top: y,
            right: x + fw,
            bottom: y + fh,
        })
    }

    /// Shows the subtitle of this moment; says how long until it is another's turn.
    fn show_subtitles(&mut self, r: &Renderer) -> Option<f64> {
        if self.subs.cues.is_empty() {
            self.subs.pane = None;
            return None;
        }
        let area = self.film_area();
        let t = self.time().0 - self.subs.delay;
        let (text, next) = subtitles::at(&self.subs.cues, t);
        if self.subs.pane.is_none() {
            self.subs.pane = Pane::new(self.win?.hwnd())
                .inspect_err(|e| eprintln!("subtitles: {e}"))
                .ok();
        }
        let pane = self.subs.pane.as_mut()?;
        match area {
            Some(a) => pane.show(r, &text, a),
            None => pane.hide(),
        }
        next
    }

    fn tick_subtitles(&mut self, cx: &Cx<'_>) {
        let next = self.show_subtitles(cx.r);
        match next.filter(|_| self.playing()) {
            Some(s) => {
                let ms = (s * 1000.0 / f64::from(self.speed)).min(10_000.0);
                cx.timer(T_SUBS, (ms as u32 + 8).clamp(15, 10_000));
            }
            None => cx.stop(T_SUBS),
        }
    }

    /// Asks for files to play, or a folder.
    fn choose_files(&mut self, folder: bool, cx: &Cx<'_>) {
        if cx.win.is_none() {
            return;
        }
        let owner = cx.win.map(Win::hwnd);
        cx.work(&self.news.0, move || {
            let files = match folder {
                true => filesapp::pick(&filesapp::Picker {
                    what: filesapp::Pick::Folder,
                    ..Default::default()
                })
                .unwrap_or_default(),
                false => {
                    let kinds = [("Songs and films", library::PATTERNS), ("All files", "*.*")];
                    crow_win32::pick::open(owner, &kinds, None, true)
                }
            };
            (!files.is_empty()).then_some(News::Open(files))
        });
    }

    fn more(&mut self, at: (f32, f32), cx: &mut Cx<'_>) {
        let item = |id, glyph, label: &str| Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger: false,
        };
        let choice = |id, label: String, checked| Entry::Rich {
            id,
            glyph: ' ',
            picture: None,
            label,
            checked,
            enabled: true,
        };
        let sub = |glyph, label: &str, entries| Entry::Sub {
            glyph,
            picture: None,
            label: label.into(),
            entries,
        };
        let mut list = vec![
            item(P_OPEN, '\u{E8E5}', "Open files\tCtrl+O"),
            item(P_OPEN_FOLDER, '\u{E838}', "Play a folder"),
            Entry::Separator,
        ];
        let speeds = SPEEDS.iter().enumerate().map(|(i, s)| {
            let label = match *s {
                1.0 => "Normal".to_string(),
                s => format!("{s}\u{D7}"),
            };
            choice(P_SPEED + i, label, (s - self.speed).abs() < 0.01)
        });
        list.push(sub('\u{EC4A}', "Speed", speeds.collect()));
        let mut sleep = vec![choice(
            P_SLEEP_SONG,
            "When this one ends".into(),
            self.stop_after,
        )];
        let after = |(i, m): (usize, &u32)| choice(P_SLEEP + i, format!("In {m} minutes"), false);
        sleep.extend(SLEEPS.iter().enumerate().map(after));
        if let Some(t) = self.sleep {
            let left = t.saturating_duration_since(Instant::now()).as_secs();
            sleep.insert(0, Entry::Header(format!("In {} min", left.div_ceil(60))));
        }
        if self.sleep.is_some() || self.stop_after {
            sleep.push(item(P_SLEEP_OFF, '\u{E711}', "Off"));
        }
        list.push(sub('\u{E708}', "Sleep timer", sleep));
        let lyrics = self.panel == Panel::Lyrics;
        list.push(choice(P_LYRICS, "Lyrics\tCtrl+L".into(), lyrics));
        if let Some(film) = &self.video {
            let s = &self.subs;
            let mut subs = vec![choice(P_NO_SUBS, "None".into(), s.chosen.is_none())];
            subs.extend(s.files.iter().enumerate().map(|(i, (name, _))| {
                let name = match name.as_str() {
                    "srt" | "vtt" => "Subtitles",
                    n => n,
                };
                choice(P_SUBS + i, name.to_string(), s.chosen == Some(i))
            }));
            subs.push(Entry::Separator);
            subs.push(item(P_OPEN_SUBS, '\u{E8E5}', "Open a file"));
            if s.chosen.is_some() {
                subs.push(item(P_SOONER, '\u{E738}', "Half a second sooner"));
                subs.push(item(P_LATER, '\u{E710}', "Half a second later"));
            }
            list.push(sub('\u{E7F0}', "Subtitles", subs));
            let tracks = film.tracks();
            if tracks.len() > 1 {
                let all = tracks.iter().enumerate().map(|(i, t)| {
                    let name = match t.name.as_str() {
                        "" => format!("Track {}", i + 1),
                        n => n.to_string(),
                    };
                    choice(P_TRACK + t.stream as usize, name, t.on)
                });
                list.push(sub('\u{E8D6}', "Sound track", all.collect()));
            }
        }
        cx.menu(list, at);
    }

    /// A choice in that menu; whether it was one.
    fn more_picked(&mut self, id: usize, cx: &Cx<'_>) -> bool {
        match id {
            P_OPEN => self.choose_files(false, cx),
            P_OPEN_FOLDER => self.choose_files(true, cx),
            P_OPEN_SUBS => {
                let owner = cx.win.map(Win::hwnd);
                let dir = self.now();
                let dir = dir.and_then(|s| s.path.parent().map(Path::to_path_buf));
                cx.work(&self.news.0, move || {
                    let kinds = [("Subtitles", "*.srt;*.vtt")];
                    let files = crow_win32::pick::open(owner, &kinds, dir.as_deref(), false);
                    files.into_iter().next().map(News::Subtitles)
                });
            }
            P_SOONER | P_LATER => {
                self.subs.delay += if id == P_LATER { 0.5 } else { -0.5 };
                self.note = Some(format!("Subtitles: {:+.1} s", self.subs.delay));
                self.tick_subtitles(cx);
            }
            P_NO_SUBS => {
                self.store.subtitles = false;
                self.store.save();
                self.choose_subtitles(None);
                self.tick_subtitles(cx);
            }
            P_SLEEP_OFF => self.set_sleep(None, cx),
            P_LYRICS => {
                self.show_panel(Panel::Lyrics);
                self.read_lyrics(cx);
            }
            P_SLEEP_SONG => {
                self.set_sleep(None, cx);
                self.stop_after = true;
                self.note = Some("Stops when this one ends".into());
                self.after();
            }
            _ if id >= P_TRACK => {
                if let Some(v) = &self.video
                    && let Err(e) = v.choose_track((id - P_TRACK) as u32)
                {
                    self.note = Some(format!("Can't change it: {}", e.message().trim()));
                }
            }
            _ if id >= P_SUBS => {
                self.store.subtitles = true;
                self.store.save();
                self.choose_subtitles(Some(id - P_SUBS));
                self.tick_subtitles(cx);
            }
            _ if id >= P_SPEED => {
                let v = SPEEDS[(id - P_SPEED).min(SPEEDS.len() - 1)];
                self.set_speed(v, cx);
            }
            _ if id >= P_SLEEP => {
                let m = SLEEPS[(id - P_SLEEP).min(SLEEPS.len() - 1)];
                self.set_sleep(Some(m), cx);
            }
            _ => return false,
        }
        true
    }

    /// A song's stars: those given here, or its file's.
    fn rating(&self, s: &Song) -> u32 {
        self.rated.get(&s.path).copied().unwrap_or(s.rating)
    }

    /// Gives a song stars (0 takes them away) in its file, as Windows Media Player did, where
    /// Windows and other programs see them too. What plays is written to when it is done.
    fn rate(&mut self, song: &Song, stars: u32, cx: &Cx<'_>) {
        let rating = library::rating(stars);
        self.rated.insert(song.path.clone(), rating);
        if self.demo {
            return;
        }
        match self.unrated.iter_mut().find(|u| u.path == song.path) {
            Some(u) => u.rating = rating,
            None => self.unrated.push(Unwritten {
                path: song.path.clone(),
                rating,
                writing: None,
            }),
        }
        self.write_ratings(cx);
    }

    /// The files songs are read from now: what plays, and what comes next, made ready.
    fn open_files(&self) -> Vec<&Path> {
        let next = self
            .following()
            .and_then(|n| self.queue.get(*self.order.get(n)?));
        let playing = self.running.as_ref().filter(|_| self.at.is_some());
        playing
            .into_iter()
            .chain(next)
            .map(|s| s.path.as_path())
            .collect()
    }

    /// Writes the stars that can be written now, on threads.
    fn write_ratings(&mut self, cx: &Cx<'_>) {
        let open: Vec<PathBuf> = self
            .open_files()
            .into_iter()
            .map(Path::to_path_buf)
            .collect();
        for u in &mut self.unrated {
            if u.writing.is_some() || open.contains(&u.path) {
                continue;
            }
            u.writing = Some(u.rating);
            let (path, rating) = (u.path.clone(), u.rating);
            let busy = Writing::new(&self.writing);
            cx.work(&self.news.0, move || {
                let _busy = busy;
                let r = rate_file(&path, rating);
                Some(News::Rated(path, rating, r))
            });
        }
    }

    fn was_rated(&mut self, path: PathBuf, rating: u32, r: Result<(), String>, cx: &Cx<'_>) {
        let Some(i) = self.unrated.iter().position(|u| u.path == path) else {
            return;
        };
        self.unrated[i].writing = None;
        match r {
            // What the library knows stays: `rated` says better.
            Ok(()) if self.unrated[i].rating == rating => drop(self.unrated.remove(i)),
            // Changed again meanwhile.
            Ok(()) => {}
            // It began to play meanwhile.
            Err(_) if self.open_files().contains(&path.as_path()) => {}
            Err(e) => {
                self.unrated.remove(i);
                self.rated.remove(&path);
                self.note = Some(format!("Not rated: {e}"));
            }
        }
        self.write_ratings(cx);
    }

    /// The window has a button on the taskbar now: it gets its buttons in the preview, again
    /// if the taskbar was made again.
    fn button_created(&mut self, cx: &Cx<'_>) {
        let Some(win) = self.win else { return };
        let Some(icons) = thumb_icons(cx.r, win.dpi()) else {
            return;
        };
        match ThumbBar::new(win) {
            Ok(bar) => self.thumbs = Some(Thumbs { bar, icons }),
            Err(e) => eprintln!("preview buttons: {e}"),
        }
        self.show_thumbs(self.playing());
    }

    /// Play or pause, in the preview, as it is now.
    fn show_thumbs(&mut self, playing: bool) {
        let some = !self.queue.is_empty();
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

    /// The window goes: stars not written yet are written now, and what is being written is
    /// waited for, a while, so that no file is left half written.
    fn write_all(&mut self) {
        let until = Instant::now() + Duration::from_secs(10);
        while self.writing.load(std::sync::atomic::Ordering::SeqCst) > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        while let Ok(n) = self.news.1.try_recv() {
            if let News::Rated(path, rating, Ok(())) = n {
                self.unrated
                    .retain(|u| !(u.path == path && u.rating == rating));
            }
        }
        for u in std::mem::take(&mut self.unrated) {
            if let Err(e) = rate_file(&u.path, u.rating) {
                eprintln!("not rated: {}: {e}", u.path.display());
            }
        }
    }

    fn edit_details(&mut self, song: Rc<Song>) {
        let n = |n: u32| match n {
            0 => String::new(),
            n => n.to_string(),
        };
        let fields = [
            &song.title,
            &song.artist,
            &song.album,
            &song.album_artist,
            &song.genre,
            &n(song.year),
            &n(song.track),
        ]
        .map(|t| Field::with(t));
        self.details = Some(Details {
            song,
            fields,
            at: 0,
            busy: false,
        });
        self.panel = Panel::Details;
    }

    fn save_details(&mut self, cx: &Cx<'_>) {
        let Some(d) = self.details.as_mut().filter(|d| !d.busy) else {
            return;
        };
        let s = &d.song;
        let old = Tags {
            title: s.title.clone(),
            artist: s.artist.clone(),
            album_artist: s.album_artist.clone(),
            album: s.album.clone(),
            genre: s.genre.clone(),
            track: s.track,
            disc: s.disc,
            year: s.year,
            seconds: s.seconds,
            rating: s.rating,
        };
        let text = |i: usize| d.fields[i].text.trim().to_string();
        let new = Tags {
            title: text(0),
            artist: text(1),
            album: text(2),
            album_artist: text(3),
            genre: text(4),
            year: text(5).parse().unwrap_or(0),
            track: text(6).parse().unwrap_or(0),
            ..old.clone()
        };
        if old == new {
            return self.close_details();
        }
        d.busy = true;
        let path = s.path.clone();
        let busy = Writing::new(&self.writing);
        cx.work(&self.news.0, move || {
            let _busy = busy;
            let r = tags::write(&path, &old, &new);
            let r = r.map_err(|e| e.message().trim().to_string());
            Some(News::Changed(path, r))
        });
    }

    fn close_details(&mut self) {
        self.details = None;
        if self.panel == Panel::Details {
            self.panel = Panel::None;
        }
    }

    fn changed(&mut self, path: PathBuf, r: Result<(), String>, cx: &Cx<'_>) {
        match r {
            Ok(()) => {
                self.close_details();
                self.note = Some("Saved".into());
                self.follow = Some(path);
                self.look(cx);
            }
            Err(e) => {
                if let Some(d) = &mut self.details {
                    d.busy = false;
                }
                let plays = self.now().is_some_and(|s| s.path == path);
                self.note = Some(match plays {
                    true => "It can't be changed while it plays".into(),
                    false => format!("Not saved: {e}"),
                });
            }
        }
    }

    /// The library was read again: what is seen and what plays stay the same.
    fn learn_again(&mut self, songs: Vec<Song>) {
        let seen = |v: &Option<&Vec<Rc<Song>>>| v.and_then(|s| Some(s.first()?.path.clone()));
        let of_view = match &self.view {
            View::Album(i) => seen(&self.albums.get(*i).map(|a| &a.songs)),
            View::Artist(i) => seen(&self.artists.get(*i).map(|a| &a.songs)),
            _ => None,
        };
        let path = self.follow.take().or(of_view);
        self.learn(songs);
        let has = |v: &[Rc<Song>]| v.iter().any(|s| Some(&s.path) == path.as_ref());
        match self.view {
            View::Album(_) => {
                let i = self.albums.iter().position(|a| has(&a.songs));
                self.view = i.map_or(View::Albums, View::Album);
                self.fill();
            }
            View::Artist(_) => {
                let i = self.artists.iter().position(|a| has(&a.songs));
                self.view = i.map_or(View::Artists, View::Artist);
                self.fill();
            }
            _ => {}
        }
        let queue = std::mem::take(&mut self.queue);
        let known = self.by_file();
        let queue = queue
            .into_iter()
            .map(|q| {
                known
                    .get(q.path.as_path())
                    .map_or(q.clone(), |s| Rc::clone(s))
            })
            .collect();
        self.queue = queue;
    }

    // --- The window ---

    fn set_full(&mut self, on: bool, cx: &Cx<'_>) {
        let Some(win) = self.win else { return };
        match (on, self.full.take()) {
            (true, None) => {
                if self.view != View::Now {
                    self.go(View::Now);
                }
                self.full = win.enter_fullscreen();
                self.bar = false;
            }
            (false, Some(p)) => {
                win.leave_fullscreen(&p);
                self.bar = true;
                cx.stop(T_HIDE);
            }
            (_, p) => self.full = p,
        }
        self.placed = None;
        win.invalidate();
    }

    fn set_small(&mut self, cx: &Cx<'_>) {
        let Some(win) = self.win else { return };
        self.set_full(false, cx);
        match self.small.take() {
            Some(r) => win.place(r, false),
            None => {
                let Some(r) = win.hwnd().rect() else { return };
                let d = win.dpi();
                let (w, h) = (dpi::to_px(SMALL.0, d), dpi::to_px(SMALL.1, d));
                self.small = Some(r);
                // Where its bottom right was.
                let at = PxRect {
                    left: r.right - w,
                    top: r.bottom - h,
                    right: r.right,
                    bottom: r.bottom,
                };
                win.place(at, true);
            }
        }
        win.invalidate();
    }

    /// The part of the window the view has.
    fn content(&self, (w, h): (f32, f32)) -> Rect {
        let right = match self.panel {
            Panel::None => 0.0,
            _ => PANEL_W,
        };
        Rect::new(SIDE_W, TITLE_H, w - SIDE_W - right, h - TITLE_H - BAR_H)
    }

    /// Puts the window of visualizations and films where it belongs.
    fn place(&mut self, size: (f32, f32)) {
        let (Some(win), Some(visual)) = (self.win, &self.visual) else {
            return;
        };
        let at = match (&self.full, &self.view) {
            _ if self.at.is_none() || self.small.is_some() => None,
            (Some(_), _) => {
                let bar = if self.bar { BAR_H } else { 0.0 };
                Some(Rect::new(0.0, 0.0, size.0, size.1 - bar))
            }
            (None, View::Now) => {
                let r = self.content(size);
                Some(Rect::new(r.x, r.y, r.w - 10.0, r.h - 10.0))
            }
            _ => None,
        };
        let d = win.dpi();
        let px = |v: f32| dpi::to_px(v, d);
        let at = at.map(|r| (px(r.x), px(r.y), px(r.right()), px(r.bottom())));
        let now = Some((at, self.video.is_none()));
        if now == self.placed {
            return;
        }
        self.placed = now;
        visual.place(at, self.video.is_none());
        if let (Some(v), Some((l, t, r, b))) = (&self.video, at) {
            let _ = v.fit((r - l).max(1) as u32, (b - t).max(1) as u32);
        }
    }

    fn reveal(&mut self, song: &Song) {
        let exe = filesapp::companion("crowshell-files.exe");
        let r = exe.map(|e| Command::new(e).arg("--select").arg(&song.path).spawn());
        if let Some(Err(e)) = r {
            self.note = Some(format!("Can't open Files: {e}"));
        }
    }

    fn song_menu(&mut self, song: Rc<Song>, queued: Option<usize>, cx: &mut Cx<'_>) {
        let item = |id, glyph, label: &str| Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger: false,
        };
        let mut list = vec![item(P_PLAY, '\u{E768}', "Play")];
        match queued {
            Some(_) => list.push(item(P_OFF, '\u{E738}', "Take off the list")),
            None => list.extend([
                item(P_NEXT, '\u{E893}', "Play next"),
                item(P_LAST, '\u{E710}', "Add to the list"),
            ]),
        }
        list.push(Entry::Separator);
        if self.albums.iter().any(|a| a.songs.contains(&song)) {
            list.push(item(P_ALBUM, '\u{E93C}', "Album"));
        }
        if !song.film() {
            list.push(item(P_ARTIST, '\u{E77B}', "Artist"));
            list.push(item(P_DETAILS, '\u{E70F}', "Edit details"));
        }
        let has = library::stars(self.rating(&song));
        let stars = (0..=5).rev().map(|n| Entry::Rich {
            id: P_RATE + n as usize,
            glyph: ' ',
            picture: None,
            label: match n {
                0 => "No rating".into(),
                n => star_text(n),
            },
            checked: n == has,
            enabled: true,
        });
        list.push(Entry::Sub {
            glyph: '\u{E734}',
            picture: None,
            label: "Rate".into(),
            entries: stars.collect(),
        });
        list.push(item(P_FOLDER, '\u{E838}', "Show in folder"));
        self.target = Some(match queued {
            Some(i) => Target::Queued(i),
            None => Target::Song(song),
        });
        cx.menu(list, cx.at);
    }

    fn picked(&mut self, id: usize, cx: &Cx<'_>) {
        if id >= P_OPEN && self.more_picked(id, cx) {
            return;
        }
        let Some(target) = self.target.take() else {
            return;
        };
        let song = match &target {
            Target::Song(s) => s.clone(),
            Target::Queued(i) => match self.queue.get(*i) {
                Some(s) => s.clone(),
                None => return,
            },
            Target::List(i) => {
                if id == P_DELETE
                    && let Some(f) = self.lists.get(*i).cloned()
                {
                    cx.work(&self.news.0, move || {
                        let _ = filesapp::recycle(&[f]);
                        None
                    });
                    self.lists.remove(*i);
                    self.view = View::Albums;
                    self.fill();
                }
                return;
            }
        };
        match (id, &target) {
            (P_PLAY, Target::Queued(i)) => {
                self.at = self.order.iter().position(|o| o == i);
                self.begin(cx);
            }
            (P_PLAY, _) => match self.rows.iter().position(|s| *s == song) {
                Some(i) => self.play_all(self.rows.clone(), i, cx),
                None => self.play_all(vec![song], 0, cx),
            },
            (P_NEXT, _) => self.add(song, true, cx),
            (P_LAST, _) => self.add(song, false, cx),
            (P_OFF, Target::Queued(i)) => self.take_off(*i, cx),
            (P_ALBUM, _) => {
                if let Some(i) = self.albums.iter().position(|a| a.songs.contains(&song)) {
                    self.go(View::Album(i));
                }
            }
            (P_ARTIST, _) => {
                if let Some(i) = self.artists.iter().position(|a| a.songs.contains(&song)) {
                    self.go(View::Artist(i));
                }
            }
            (P_FOLDER, _) => self.reveal(&song),
            (P_DETAILS, _) => self.edit_details(song),
            (n, _) if (P_RATE..=P_RATE + 5).contains(&n) => {
                self.rate(&song, (n - P_RATE) as u32, cx);
            }
            _ => {}
        }
    }

    /// Adds a song to the queue, right after what is playing or last.
    fn add(&mut self, song: Rc<Song>, next: bool, cx: &Cx<'_>) {
        let Some(at) = self.at else {
            return self.play_all(vec![song], 0, cx);
        };
        self.queue.push(song);
        let place = if next { at + 1 } else { self.order.len() };
        self.order.insert(place, self.queue.len() - 1);
        self.after();
    }

    /// The place in the order of the queue's row at a height.
    fn queue_place(&self, y: f32) -> Option<usize> {
        let (top, from, shown) = self.queue_rows;
        let n = ((y - top) / 46.0)
            .floor()
            .clamp(0.0, shown.saturating_sub(1) as f32);
        let place = from + n as usize;
        (shown > 0).then_some(place.min(self.order.len().checked_sub(1)?))
    }

    /// Moves a song of the queue to another place in the order, as it was dragged.
    fn move_in_queue(&mut self, from: usize, to: usize) {
        if from == to || from >= self.order.len() || to >= self.order.len() {
            return;
        }
        let i = self.order.remove(from);
        self.order.insert(to, i);
        self.at = self.at.map(|at| match at {
            at if at == from => to,
            at if from < at && to >= at => at - 1,
            at if from > at && to <= at => at + 1,
            at => at,
        });
        self.after();
    }

    fn take_off(&mut self, i: usize, cx: &Cx<'_>) {
        let Some(place) = self.order.iter().position(|o| *o == i) else {
            return;
        };
        self.queue.remove(i);
        self.order.remove(place);
        self.order
            .iter_mut()
            .filter(|o| **o > i)
            .for_each(|o| *o -= 1);
        match self.at {
            Some(at) if at == place => {
                self.at = (at < self.order.len()).then_some(at);
                match self.at {
                    Some(_) => self.begin(cx),
                    None => self.stop(cx),
                }
            }
            Some(at) if at > place => self.at = Some(at - 1),
            _ => {}
        }
        self.after();
    }

    /// `sure`: also in place of one there is already.
    fn save_list(&mut self, sure: bool) {
        let Some(f) = self.naming.take() else { return };
        let name = f.text.trim().to_string();
        if name.is_empty() {
            return;
        }
        if !sure && library::list_file(&name).is_some_and(|p| p.exists()) {
            (self.naming, self.taken) = (Some(f), Some(name));
            return;
        }
        let songs: Vec<PathBuf> = self
            .order
            .iter()
            .filter_map(|i| self.queue.get(*i))
            .map(|s| s.path.clone())
            .collect();
        self.note = match library::write_list(&name, &songs) {
            Ok(_) => Some(format!("Saved as \u{201C}{name}\u{201D}")),
            Err(e) => Some(format!("Can't save it: {e}")),
        };
        self.lists = library::lists();
    }

    fn clicked(&mut self, id: Id, cx: &Cx<'_>) {
        match id {
            (NAV, i) => {
                let v = match i {
                    0 => View::Now,
                    1 => View::Albums,
                    2 => View::Artists,
                    3 => View::Songs,
                    _ => View::Films,
                };
                self.go(v);
            }
            (LIST, i) => self.go(View::List(i)),
            (AUTO, i) => self.go(View::Auto(AUTOS[i.min(AUTOS.len() - 1)].0)),
            (HEAD, i) => {
                let c = [
                    Column::Number,
                    Column::Title,
                    Column::Artist,
                    Column::Album,
                    Column::Time,
                    Column::Rating,
                ][i.min(5)];
                self.sort = match self.sort {
                    Some((old, false)) if old == c => Some((c, true)),
                    Some((old, true)) if old == c => None,
                    _ => Some((c, false)),
                };
                self.fill();
            }
            (ALBUM, i) => self.go(View::Album(i)),
            (ARTIST, i) => self.go(View::Artist(i)),
            (PRESET, i) => {
                self.store.gains = PRESETS[i.min(PRESETS.len() - 1)].1;
                self.store.equalizer = true;
                self.tune();
                self.store.save();
            }
            VISUAL => {
                let i = (self.store.visual + 1) % KINDS.len();
                self.store.visual = i;
                if let Some(v) = &self.visual {
                    v.set_kind(i);
                }
                self.store.save();
            }
            BACK => self.go_back(),
            PLAY_ALL => self.play_all(self.rows.clone(), 0, cx),
            SHUFFLE_ALL => {
                self.store.shuffle = true;
                let first = self.chance(self.rows.len());
                self.play_all(self.rows.clone(), first, cx);
            }
            PLAY => self.toggle(cx),
            PREV => self.previous(cx),
            NEXT => self.next(false, cx),
            STOP => self.stop(cx),
            SHUFFLE => {
                self.store.shuffle = !self.store.shuffle;
                if let Some(at) = self.at {
                    let playing = self.order[at];
                    self.arrange(playing);
                    self.after();
                }
                self.store.save();
            }
            REPEAT => {
                self.store.repeat = match self.store.repeat {
                    Repeat::Off => Repeat::All,
                    Repeat::All => Repeat::One,
                    Repeat::One => Repeat::Off,
                };
                self.after();
                self.store.save();
            }
            MUTE => {
                if self.store.volume > 0.0 {
                    self.loud = self.store.volume;
                    self.set_volume(0.0);
                } else {
                    self.set_volume(self.loud.max(0.1));
                }
                self.store.save();
            }
            EQUALIZER => self.show_panel(Panel::Equalizer),
            UPNEXT => self.show_panel(Panel::Queue),
            SPEED => self.set_speed(1.0, cx),
            SAVE_DETAILS => self.save_details(cx),
            CLOSE_DETAILS => self.close_details(),
            FULL => self.set_full(self.full.is_none(), cx),
            MINI => self.set_small(cx),
            SONG => {
                if self.small.is_some() {
                    self.set_small(cx);
                }
                self.go(View::Now);
            }
            EQ_ON => {
                self.store.equalizer = !self.store.equalizer;
                self.tune();
                self.store.save();
            }
            KEEP => {
                self.naming = match self.naming.take() {
                    Some(_) => None,
                    None => Some(Field::default()),
                };
                self.taken = None;
            }
            REPLACE => self.save_list(true),
            CLEAR => {
                self.stop(cx);
                (self.queue, self.order) = (Vec::new(), Vec::new());
            }
            _ => {}
        }
    }

    fn show_panel(&mut self, p: Panel) {
        self.panel = if self.panel == p { Panel::None } else { p };
        self.naming = None;
        self.details = None;
    }

    /// Reads on a thread the words of what plays, while they are shown.
    fn read_lyrics(&mut self, cx: &Cx<'_>) {
        if self.panel != Panel::Lyrics {
            return;
        }
        let Some(song) = self.now() else {
            self.lyrics = None;
            return;
        };
        if self.lyrics.as_ref().is_some_and(|l| l.0 == song.path) {
            return;
        }
        self.lyrics = Some((song.path.clone(), None));
        self.lyrics_scroll = 0.0;
        if self.demo {
            return;
        }
        let path = song.path.clone();
        cx.work(&self.news.0, move || {
            let words = tags::lyrics(&path);
            Some(News::Lyrics(path, words))
        });
    }

    /// A slider is dragged to a place.
    fn dragged(&mut self, x: f32, y: f32) {
        let part = |r: Rect| ((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0);
        match self.drag {
            Some(Drag::Seek(_)) => self.drag = Some(Drag::Seek(part(self.seek_r))),
            Some(Drag::Volume) => self.set_volume(part(self.volume_r)),
            Some(Drag::Band(i)) => {
                let r = self.bands_r;
                let k = 1.0 - ((y - r.y) / r.h.max(1.0)).clamp(0.0, 1.0);
                let db = (k * 2.0 - 1.0) * MOST;
                self.store.gains[i] = if db.abs() < 0.6 { 0.0 } else { db };
                self.store.equalizer = true;
                self.tune();
            }
            Some(Drag::Scroll) => {
                let r = self.list;
                let k = ((y - r.y) / r.h.max(1.0)).clamp(0.0, 1.0);
                self.scroll = k * (self.tall - r.h).max(0.0);
            }
            Some(Drag::Queue(p, _)) => self.drag = Some(Drag::Queue(p, y)),
            None => {}
        }
    }

    fn down(&mut self, x: f32, y: f32, id: Option<Id>, button: Button, n: u32, cx: &mut Cx<'_>) {
        let was = self.searching;
        self.searching = id == Some(SEARCH);
        if self.searching {
            self.search.press(x, n, cx);
        } else if was && self.search.text.is_empty() {
            self.fill();
        }
        if ![Some(NAME), Some(KEEP), Some(REPLACE)].contains(&id) {
            self.naming = None;
        }
        match (button, id) {
            (Button::Left, Some((DETAIL, i))) => {
                if let Some(d) = &mut self.details {
                    d.at = i.min(DETAILS.len() - 1);
                    d.fields[d.at].press(x, n, cx);
                }
            }
            (Button::Left, Some(SEEK)) => {
                self.drag = Some(Drag::Seek(0.0));
                self.dragged(x, y);
            }
            (Button::Left, Some(VOLUME)) => {
                self.drag = Some(Drag::Volume);
                self.dragged(x, y);
            }
            (Button::Left, Some(SCROLL)) => {
                self.drag = Some(Drag::Scroll);
                self.dragged(x, y);
            }
            (Button::Left, Some((BAND, i))) => {
                self.drag = Some(Drag::Band(i));
                self.dragged(x, y);
            }
            (Button::Left, Some((ROW, i))) => {
                self.selected = Some(i);
                if n == 2 {
                    self.play_all(self.rows.clone(), i, cx);
                }
            }
            (Button::Left, Some((STARS, k))) => {
                let row = k / 5;
                self.selected = Some(row);
                if let Some(s) = self.rows.get(row).cloned() {
                    // The stars it has, clicked again, are taken away.
                    let n = k as u32 % 5 + 1;
                    let n = if library::stars(self.rating(&s)) == n {
                        0
                    } else {
                        n
                    };
                    self.rate(&s, n, cx);
                }
            }
            (Button::Right, Some((STARS, k))) => {
                self.selected = Some(k / 5);
                if let Some(s) = self.rows.get(k / 5).cloned() {
                    self.song_menu(s, None, cx);
                }
            }
            (Button::Left, Some((QUEUE, i))) if n == 2 => {
                self.at = self.order.iter().position(|o| *o == i);
                self.begin(cx);
            }
            // Dragged to another place, as in Windows Media Player's list.
            (Button::Left, Some((QUEUE, i))) => {
                if let Some(p) = self.order.iter().position(|o| *o == i) {
                    self.drag = Some(Drag::Queue(p, y));
                }
            }
            (Button::Right, Some((ROW, i))) => {
                self.selected = Some(i);
                if let Some(s) = self.rows.get(i).cloned() {
                    self.song_menu(s, None, cx);
                }
            }
            (Button::Right, Some((QUEUE, i))) => {
                if let Some(s) = self.queue.get(i).cloned() {
                    self.song_menu(s, Some(i), cx);
                }
            }
            (Button::Right, Some((LIST, i))) => {
                self.target = Some(Target::List(i));
                let item = Entry::Item {
                    id: P_DELETE,
                    glyph: '\u{E74D}',
                    label: "Delete the playlist".into(),
                    danger: true,
                };
                cx.menu(vec![item], cx.at);
            }
            _ => {}
        }
    }

    /// Scrolls so that the selected row is seen.
    fn show_selected(&mut self) {
        let Some(i) = self.selected else { return };
        let head = self.tall - self.rows.len() as f32 * ROW_H;
        let y = head + i as f32 * ROW_H;
        let low = (y + ROW_H - self.list.h).max(0.0);
        self.scroll = self.scroll.clamp(low.min(y), y);
    }

    fn key(&mut self, vk: u16, cx: &mut Cx<'_>) -> bool {
        const SPACE: u16 = 0x20;
        const F11: u16 = 0x7A;
        let m = cx.mods;
        if let Some(f) = &mut self.naming {
            match vk {
                k if k == VK_RETURN.0 => self.save_list(false),
                k if k == VK_ESCAPE.0 => self.naming = None,
                k => return f.key(k, cx),
            }
            return true;
        }
        if let Some(d) = &mut self.details {
            match vk {
                k if k == VK_RETURN.0 => self.save_details(cx),
                k if k == VK_ESCAPE.0 => self.close_details(),
                k if k == VK_TAB.0 => {
                    let n = DETAILS.len();
                    d.at = (d.at + if m.shift { n - 1 } else { 1 }) % n;
                    d.fields[d.at].select_all();
                }
                k => return d.fields[d.at].key(k, cx),
            }
            return true;
        }
        let letter = |c: u8| m.ctrl && !m.shift && vk == u16::from(c);
        let speed = |c: u8| m.ctrl && m.shift && vk == u16::from(c);
        let (_, long) = self.time();
        let at = self.time().0;
        match vk {
            k if k == VK_ESCAPE.0 => {
                if self.full.is_some() {
                    self.set_full(false, cx);
                } else if self.searching || !self.search.text.is_empty() {
                    self.search.clear();
                    self.searching = false;
                    self.fill();
                } else {
                    return false;
                }
            }
            _ if letter(b'F') => {
                self.searching = true;
                self.search.select_all();
                if matches!(self.view, View::Now) {
                    self.go(View::Songs);
                }
            }
            _ if speed(b'F') => self.change_speed(true, cx),
            _ if speed(b'S') => self.change_speed(false, cx),
            _ if speed(b'N') => self.set_speed(1.0, cx),
            _ if letter(b'P') => self.toggle(cx),
            _ if letter(b'S') => self.stop(cx),
            _ if letter(b'B') => self.previous(cx),
            0x76 => self.clicked(MUTE, cx),                    // F7
            0x77 => self.set_volume(self.store.volume - 0.05), // F8
            0x78 => self.set_volume(self.store.volume + 0.05), // F9
            _ if letter(b'O') => self.choose_files(false, cx),
            _ if letter(b'M') => self.set_small(cx),
            _ if letter(b'E') => self.show_panel(Panel::Equalizer),
            _ if letter(b'Q') => self.show_panel(Panel::Queue),
            _ if letter(b'L') => {
                self.show_panel(Panel::Lyrics);
                self.read_lyrics(cx);
            }
            _ if letter(b'H') => self.clicked(SHUFFLE, cx),
            _ if letter(b'T') => self.clicked(REPEAT, cx),
            F11 => self.set_full(self.full.is_none(), cx),
            k if k == VK_RETURN.0 && m.alt => self.set_full(self.full.is_none(), cx),
            k if k == VK_LEFT.0 && m.alt => self.go_back(),
            k if k == VK_LEFT.0 && m.ctrl => self.previous(cx),
            k if k == VK_RIGHT.0 && m.ctrl => self.next(false, cx),
            k if k == VK_UP.0 && m.ctrl => self.set_volume(self.store.volume + 0.05),
            k if k == VK_DOWN.0 && m.ctrl => self.set_volume(self.store.volume - 0.05),
            k if !self.searching
                && [VK_HOME.0, VK_END.0, VK_PRIOR.0, VK_NEXT.0].contains(&k)
                && self.view != View::Now =>
            {
                let page = (self.list.h / ROW_H).floor().max(1.0);
                let (last, most) = (
                    self.rows.len().saturating_sub(1),
                    (self.tall - self.list.h).max(0.0),
                );
                let at = self.selected.unwrap_or(0);
                let (row, y) = match k {
                    k if k == VK_HOME.0 => (0, 0.0),
                    k if k == VK_END.0 => (last, most),
                    k if k == VK_PRIOR.0 => (
                        at.saturating_sub(page as usize),
                        self.scroll - self.list.h * 0.9,
                    ),
                    _ => (
                        (at + page as usize).min(last),
                        self.scroll + self.list.h * 0.9,
                    ),
                };
                if self.rows.is_empty() {
                    self.scroll = y.clamp(0.0, most);
                } else {
                    self.selected = Some(row);
                    self.show_selected();
                    if k == VK_HOME.0 {
                        self.scroll = 0.0;
                    }
                }
            }
            k if k == VK_RETURN.0 && !self.rows.is_empty() => {
                let i = self.selected.unwrap_or(0);
                self.play_all(self.rows.clone(), i, cx);
            }
            k if (k == VK_UP.0 || k == VK_DOWN.0) && !self.rows.is_empty() => {
                let last = self.rows.len() - 1;
                self.selected = Some(match (self.selected, k == VK_DOWN.0) {
                    (None, _) => 0,
                    (Some(i), true) => (i + 1).min(last),
                    (Some(i), false) => i.saturating_sub(1),
                });
                self.show_selected();
            }
            k if self.searching => {
                let before = self.search.text.clone();
                let used = self.search.key(k, cx);
                if self.search.text != before {
                    self.fill();
                }
                return used;
            }
            SPACE => self.toggle(cx),
            k if k == VK_LEFT.0 => self.seek((at - 5.0).max(0.0)),
            k if k == VK_RIGHT.0 => self.seek((at + 5.0).min(long)),
            k if k == VK_BACK.0 => self.go_back(),
            _ => return false,
        }
        true
    }
}

/// Whether a song was heard, being at `at` of `long` seconds: half of it, or four minutes.
/// Opens a film in CrowShell Video, when it is next to the Player.
fn in_video(film: &Path) -> bool {
    let Some(exe) = filesapp::companion("crowshell-video.exe") else {
        return false;
    };
    Command::new(exe).arg(film).spawn().is_ok()
}

fn heard(at: f64, long: f64) -> bool {
    long > 0.0 && at >= (long / 2.0).min(240.0)
}

/// Writes stars into a file: a few times, as one that was played just now may be let go of
/// a moment later. Worker threads with COM only, or the end.
fn rate_file(path: &Path, rating: u32) -> Result<(), String> {
    let mut tries = 0;
    loop {
        match tags::rate(path, rating) {
            Ok(()) => return Ok(()),
            Err(_) if tries < 4 => tries += 1,
            Err(e) => return Err(e.message().trim().to_string()),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Words in lines as Windows draws them: each line ends in one `\n`.
fn utf16_of_lines(words: &str) -> Vec<u16> {
    let words = words.trim().replace("\r\n", "\n").replace('\r', "\n");
    words.encode_utf16().collect()
}

/// What others are told of a song.
fn to_show(song: &Song, cover: Option<Vec<u8>>) -> transport::Song {
    transport::Song {
        title: song.title.clone(),
        artist: song.artist.clone(),
        album: song.album.clone(),
        video: song.film(),
        seconds: song.seconds,
        cover,
    }
}

/// What a picture made for it is made from.
fn named(s: &Song) -> &str {
    if s.album.is_empty() {
        &s.title
    } else {
        &s.album
    }
}

/// `CROWSHELL_PLAYER_SILENT`: checks, which nobody is to hear or see.
fn silent() -> bool {
    std::env::var_os("CROWSHELL_PLAYER_SILENT").is_some()
}

// --- Drawing --------------------------------------------------------------------------------

impl Player {
    fn draw_side(&mut self, ui: &mut Ui<'_, '_>, h: f32) {
        let st = ui.st;
        let on = self.view.nav();
        let line = |ui: &mut Ui<'_, '_>, y: f32, glyph: char, label: &str, id: Id, on: bool| {
            let r = Rect::new(10.0, y, SIDE_W - 22.0, 34.0);
            ui.plate(r, 8.0, id, Kind::Flat(on));
            if on {
                let mark = Rect::new(r.x, r.y + 9.0, 3.0, 16.0);
                ui.c.fill_round_rect(mark, 1.5, ACCENT);
            }
            ui.glyph(glyph, &st.glyph, Rect::new(r.x + 6.0, y, 30.0, 34.0), TEXT);
            ui.text(
                label,
                &st.body,
                Rect::new(r.x + 42.0, y, r.w - 46.0, 34.0),
                TEXT,
            );
        };
        for (i, (glyph, label)) in NAVS.iter().enumerate() {
            let y = TITLE_H + 6.0 + i as f32 * 38.0;
            line(ui, y, *glyph, label, (NAV, i), on == Some(i));
        }
        let top = TITLE_H + 6.0 + NAVS.len() as f32 * 38.0 + 10.0;
        let autos: Vec<usize> = (0..AUTOS.len())
            .filter(|i| self.has_auto(AUTOS[*i].0))
            .collect();
        if !self.lists.is_empty() || !autos.is_empty() {
            let r = Rect::new(20.0, top, SIDE_W - 30.0, 26.0);
            ui.text("Playlists", &st.small, r, FAINT);
        }
        for (n, i) in autos.iter().enumerate() {
            let y = top + 28.0 + n as f32 * 36.0;
            if y + 34.0 > h - BAR_H {
                break;
            }
            let (a, glyph, name) = AUTOS[*i];
            line(ui, y, glyph, name, (AUTO, *i), self.view == View::Auto(a));
        }
        let top = top + autos.len() as f32 * 36.0;
        for (i, f) in self.lists.iter().enumerate() {
            let y = top + 28.0 + i as f32 * 36.0;
            if y + 34.0 > h - BAR_H {
                break;
            }
            let name = f.file_stem().unwrap_or_default().to_string_lossy();
            let on = self.view == View::List(i);
            line(ui, y, '\u{E90B}', &name, (LIST, i), on);
        }
    }

    /// The table of songs, from `y` on; returns how high it is.
    fn draw_rows(&mut self, ui: &mut Ui<'_, '_>, area: Rect, y: f32, album: bool) -> f32 {
        let st = ui.st;
        let w = area.w - 20.0;
        let num = 46.0;
        let time = 64.0;
        // The stars, where some songs have them.
        let rated = self.rows.iter().any(|s| self.rating(s) > 0);
        let stars = if rated && w > 480.0 { 92.0 } else { 0.0 };
        let rest = w - num - time - stars;
        let parts = match album {
            true => [0.62, 0.38, 0.0],
            // Films are of no album.
            false if rest < 520.0 || self.view == View::Films => [0.58, 0.42, 0.0],
            false => [0.42, 0.28, 0.30],
        };
        let x1 = area.x + num;
        let x2 = x1 + rest * parts[0];
        let x3 = x2 + rest * parts[1];
        let x5 = area.x + num + rest;
        let x4 = x5 + stars;
        let by = match self.view {
            View::Films => "Folder",
            _ => "Artist",
        };
        let heads = [
            (Column::Number, "#", area.x + 14.0, num - 14.0),
            (Column::Title, "Title", x1, rest * parts[0]),
            (Column::Artist, by, x2, rest * parts[1]),
            (Column::Album, "Album", x3, rest * parts[2]),
            (Column::Time, "Time", x4, time),
            (Column::Rating, "Rating", x5, stars),
        ];
        for (i, (c, label, x, w)) in heads.into_iter().enumerate() {
            if w < 1.0 {
                continue;
            }
            let r = Rect::new(x, y, w, 30.0);
            let sorted = self.sort.filter(|s| s.0 == c);
            let mark = match sorted {
                Some((_, false)) => " \u{2191}",
                Some((_, true)) => " \u{2193}",
                None => "",
            };
            let hot = ui.hot((HEAD, i));
            let color = if hot || sorted.is_some() { TEXT } else { FAINT };
            ui.text(&format!("{label}{mark}"), &st.small, r, color);
            ui.hit(r, (HEAD, i));
        }
        let now = self.now();
        let top = y + 32.0;
        for (i, s) in self.rows.iter().enumerate() {
            let y = top + i as f32 * ROW_H;
            if y + ROW_H < area.y || y > area.bottom() {
                continue;
            }
            let r = Rect::new(area.x, y, w, ROW_H - 2.0);
            ui.plate(r, 8.0, (ROW, i), Kind::Flat(false));
            if self.selected == Some(i) {
                ui.c.fill_round_rect(r, 8.0, SELECTED);
                let whole = r.y >= area.y && r.bottom() <= area.bottom();
                self.selected_at = whole.then_some(r);
            }
            let playing = now.as_ref() == Some(s);
            let color = if playing { ACCENT } else { TEXT };
            let n = Rect::new(area.x + 14.0, y, num - 14.0, r.h);
            match playing {
                true => ui.glyph(
                    '\u{E767}',
                    &st.glyph,
                    Rect::new(area.x + 4.0, y, 32.0, r.h),
                    ACCENT,
                ),
                false => {
                    let k = match album && s.track > 0 {
                        true => s.track as usize,
                        false => i + 1,
                    };
                    ui.text(&k.to_string(), &st.small, n, FAINT);
                }
            }
            let cell = |x: f32, w: f32| Rect::new(x, y, (w - 12.0).max(0.0), r.h);
            ui.text(&s.title, &st.body, cell(x1, rest * parts[0]), color);
            let by = match s.film() {
                true => s.path.parent().and_then(|p| p.file_name()),
                false => None,
            };
            let by = by.map(|n| n.to_string_lossy().into_owned());
            let by = by.unwrap_or_else(|| match s.artist.is_empty() {
                true => s.by().to_string(),
                false => s.artist.clone(),
            });
            ui.text(&by, &st.body, cell(x2, rest * parts[1]), MUTED);
            if parts[2] > 0.0 {
                ui.text(&s.album, &st.body, cell(x3, rest * parts[2]), MUTED);
            }
            if s.seconds > 0.0 {
                ui.text(&minutes(s.seconds), &st.body, cell(x4, time), MUTED);
            }
            if stars > 0.0 {
                self.draw_stars(ui, i, s, Rect::new(x5, y, stars, r.h), playing);
            }
        }
        32.0 + self.rows.len() as f32 * ROW_H
    }

    /// A row's stars, to be clicked as in Windows Media Player. Those it has not are shown
    /// where the row is pointed at or chosen.
    fn draw_stars(&self, ui: &mut Ui<'_, '_>, row: usize, s: &Song, r: Rect, playing: bool) {
        let st = ui.st;
        let id = |n: u32| (STARS, row * 5 + n as usize - 1);
        // Pointed at: as many as it would get.
        let over = (1..=5).rev().find(|n| ui.hot(id(*n)));
        let has = library::stars(self.rating(s));
        let seen = over.is_some() || ui.hot((ROW, row)) || self.selected == Some(row);
        for n in 1..=5 {
            let at = Rect::new(r.x + (n - 1) as f32 * 16.0, r.y, 16.0, r.h);
            let full = n <= over.unwrap_or(has);
            let color = match (full, over.is_some()) {
                (true, true) => TEXT,
                (true, false) if playing => ACCENT,
                (true, false) => MUTED,
                (false, _) => white(0.24),
            };
            if full || seen {
                let glyph = if full { '\u{E735}' } else { '\u{E734}' };
                ui.glyph(glyph, &st.glyph_small, at, color);
            }
            ui.hit(at, id(n));
        }
    }

    /// Cards with a picture, for albums and artists. Returns how high they are.
    fn draw_cards(&mut self, ui: &mut Ui<'_, '_>, area: Rect, y: f32) -> f32 {
        let st = ui.st;
        let round = matches!(self.view, View::Artists);
        let words = self.search.text.to_lowercase();
        let fits = |t: &str| {
            words
                .split_whitespace()
                .all(|w| t.to_lowercase().contains(w))
        };
        // Which, the two lines, and the song whose picture it is.
        let cards: Vec<(usize, String, String, PathBuf)> = match round {
            true => self
                .artists
                .iter()
                .enumerate()
                .filter(|(_, a)| fits(&a.name))
                .map(|(i, a)| {
                    let sub = match a.albums {
                        0 => count(a.songs.len(), "song"),
                        n => format!("{}, {}", count(n, "album"), count(a.songs.len(), "song")),
                    };
                    (i, a.name.clone(), sub, a.songs[0].path.clone())
                })
                .collect(),
            false => self
                .albums
                .iter()
                .enumerate()
                .filter(|(_, a)| fits(&format!("{} {}", a.title, a.by)))
                .map(|(i, a)| (i, a.title.clone(), a.by.clone(), a.songs[0].path.clone()))
                .collect(),
        };
        if cards.is_empty() {
            let text = match self.songs.is_empty() {
                true => "The songs in your Music folder show here",
                false => "Nothing found",
            };
            let r = Rect::new(area.x, y + 60.0, area.w, 30.0);
            ui.text(text, &st.body_c, r, MUTED);
            return 100.0;
        }
        const GAP: f32 = 18.0;
        let cols = ((area.w - 20.0 + GAP) / (150.0 + GAP)).floor().max(1.0);
        let w = (area.w - 20.0 - GAP * (cols - 1.0)) / cols;
        let h = w + 56.0;
        for (n, (i, title, sub, song)) in cards.iter().enumerate() {
            let (row, col) = ((n / cols as usize) as f32, (n % cols as usize) as f32);
            let r = Rect::new(area.x + col * (w + GAP), y + row * h, w, h - 12.0);
            if r.bottom() < area.y || r.y > area.bottom() {
                continue;
            }
            let id = (if round { ARTIST } else { ALBUM }, *i);
            let hot = ui.hot(id);
            let pic = Rect::new(r.x, r.y, w, w);
            if hot {
                ui.c.shadow(pic, 12.0, 6.0, 18.0, Color::rgba(0, 0, 0, 0.45));
            }
            let radius = if round { w / 2.0 } else { 12.0 };
            self.covers.draw(ui, song, title, pic, radius);
            if hot {
                ui.c.stroke_round_rect(pic.inset(1.0, 1.0), radius - 1.0, white(0.55), 2.0);
            }
            let style = if round { &st.strong_c } else { &st.strong };
            ui.text(
                title,
                style,
                Rect::new(r.x, pic.bottom() + 6.0, w, 20.0),
                TEXT,
            );
            let style = if round { &st.small_c } else { &st.small };
            ui.text(
                sub,
                style,
                Rect::new(r.x, pic.bottom() + 25.0, w, 18.0),
                MUTED,
            );
            ui.hit(r, id);
        }
        cards.len().div_ceil(cols as usize) as f32 * h
    }

    /// The top of a page of one album, artist or list.
    fn draw_head(&mut self, ui: &mut Ui<'_, '_>, area: Rect, y: f32) -> f32 {
        let st = ui.st;
        let long: f64 = self.rows.iter().map(|s| s.seconds).sum();
        let films = !self.rows.is_empty() && self.rows.iter().all(|s| s.film());
        let what = if films { "film" } else { "song" };
        let songs = count(self.rows.len(), what);
        let sub = match long {
            0.0 => songs,
            s => match (s / 60.0).round().max(1.0) as u64 {
                m if m < 60 => format!("{songs}, {m} min"),
                m => format!("{songs}, {} h {} min", m / 60, m % 60),
            },
        };
        let (title, by, picture) = match &self.view {
            View::Album(i) => match self.albums.get(*i) {
                Some(a) => {
                    let by = match a.year {
                        0 => a.by.clone(),
                        y => format!("{} \u{B7} {y}", a.by),
                    };
                    (a.title.clone(), by, true)
                }
                None => return 0.0,
            },
            View::Artist(i) => match self.artists.get(*i) {
                Some(a) => (a.name.clone(), String::new(), true),
                None => return 0.0,
            },
            View::List(i) => match self.lists.get(*i) {
                Some(f) => {
                    let name = f.file_stem().unwrap_or_default().to_string_lossy();
                    (name.into_owned(), "Playlist".into(), false)
                }
                None => return 0.0,
            },
            View::Auto(a) => {
                let name = AUTOS.iter().find(|n| n.0 == *a).map_or("", |n| n.2);
                (name.into(), "Auto playlist".into(), false)
            }
            View::Songs => ("Songs".into(), String::new(), false),
            _ => ("Films".into(), String::new(), false),
        };
        let mut x = area.x;
        let high = if picture { 148.0 } else { 78.0 };
        if picture && let Some(s) = self.rows.first() {
            let round = matches!(self.view, View::Artist(_));
            let pic = Rect::new(x, y, 132.0, 132.0);
            let radius = if round { 66.0 } else { 12.0 };
            let path = s.path.clone();
            self.covers.draw(ui, &path, &title, pic, radius);
            x += 152.0;
        }
        let w = area.right() - x - 20.0;
        let mid = if picture { y + 8.0 } else { y };
        ui.text(&title, &self.big, Rect::new(x, mid, w, 34.0), TEXT);
        let mut line = mid + 36.0;
        if !by.is_empty() {
            ui.text(&by, &st.body, Rect::new(x, line, w, 20.0), MUTED);
            line += 22.0;
        }
        if picture {
            ui.text(&sub, &st.small, Rect::new(x, line, w, 18.0), FAINT);
            line += 28.0;
        }
        if !self.rows.is_empty() {
            let (bx, by) = match picture {
                true => (x, line),
                false => (area.right() - 246.0, y + 2.0),
            };
            ui.button(
                Rect::new(bx, by, 96.0, 32.0),
                "Play",
                PLAY_ALL,
                Kind::Primary,
            );
            let r = Rect::new(bx + 104.0, by, 112.0, 32.0);
            ui.button(r, "Shuffle", SHUFFLE_ALL, Kind::Normal);
        }
        if !picture {
            ui.text(&sub, &st.small, Rect::new(x, line, w, 18.0), FAINT);
        }
        high
    }

    fn draw_content(&mut self, ui: &mut Ui<'_, '_>, size: (f32, f32)) {
        let st = ui.st;
        let area = self.content(size);
        if self.view == View::Now {
            return self.draw_now(ui, area);
        }
        let area = Rect::new(area.x + 8.0, area.y + 8.0, area.w - 14.0, area.h - 8.0);
        self.selected_at = None;
        self.scroll = self.scroll.clamp(0.0, (self.tall - area.h).max(0.0));
        let y = area.y - self.scroll;
        let mut tall = 0.0;
        ui.clip(area, |ui| {
            tall = match self.view {
                View::Albums | View::Artists => self.draw_cards(ui, area, y) + 12.0,
                _ => {
                    let head = self.draw_head(ui, area, y);
                    if self.rows.is_empty() {
                        let text = match (&self.view, self.search.text.is_empty()) {
                            (_, false) => "Nothing found",
                            (View::Films, _) => "The films in your Videos folder show here",
                            _ => "There is nothing here",
                        };
                        let r = Rect::new(area.x, y + head + 40.0, area.w, 30.0);
                        ui.text(text, &st.body_c, r, MUTED);
                        head + 80.0
                    } else {
                        let album = matches!(self.view, View::Album(_));
                        head + self.draw_rows(ui, area, y + head, album) + 12.0
                    }
                }
            };
        });
        (self.tall, self.list) = (tall, area);
        let most = (tall - area.h).max(1.0);
        ui.scrollbar(area, self.scroll / most, area.h / tall.max(1.0), SCROLL);
    }

    fn draw_now(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        self.tall = 0.0;
        let r = Rect::new(area.x, area.y, area.w - 10.0, area.h - 10.0);
        ui.c.fill_round_rect(r, 12.0, Color::rgba(0, 0, 0, 0.35));
        if let Some(i) = &self.shot {
            ui.c.fill_round_rect_image_cover(i, r, 12.0);
        } else if self.at.is_none() {
            let g = Rect::new(r.x, r.y + r.h * 0.36, r.w, 40.0);
            ui.glyph('\u{E8D6}', &st.glyph_big, g, FAINT);
            let t = Rect::new(r.x, g.bottom() + 8.0, r.w, 24.0);
            ui.text("Nothing is playing", &st.body_c, t, MUTED);
            let t = Rect::new(r.x, t.bottom(), r.w, 20.0);
            ui.text("Songs and films can be dropped here", &st.small_c, t, FAINT);
        }
        if self.demo && self.shot.is_some() && !self.subs.cues.is_empty() {
            subtitles::picture(ui.c, ui.r, &self.subs.cues[0].text, r);
        }
    }

    fn draw_queue(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        let t = Rect::new(r.x + 16.0, r.y + 4.0, 140.0, 34.0);
        ui.text("Up next", &st.heading, t, TEXT);
        if !self.queue.is_empty() {
            let b = Rect::new(r.right() - 78.0, r.y + 6.0, 32.0, 30.0);
            ui.icon(b, '\u{E74E}', KEEP, Kind::Flat(self.naming.is_some()));
            let b = Rect::new(r.right() - 44.0, r.y + 6.0, 32.0, 30.0);
            ui.icon(b, '\u{E894}', CLEAR, Kind::Flat(false));
        }
        let mut top = r.y + 44.0;
        if let Some(f) = &mut self.naming {
            let at = Rect::new(r.x + 12.0, top, r.w - 24.0, 34.0);
            f.draw(ui, at, NAME, true, "Name of the playlist, then Enter");
            top += 42.0;
            // Asked until it has another name.
            if self.taken.as_deref() == Some(f.text.trim()) {
                let bw = ui.button_w("Replace");
                let b = Rect::new(at.right() - bw, top, bw, 30.0);
                let t = Rect::new(at.x + 4.0, top, at.w - bw - 12.0, 30.0);
                ui.text("There is one of that name", &st.body, t, AMBER);
                ui.button(b, "Replace", REPLACE, Kind::Danger);
                top += 38.0;
            }
        }
        let area = Rect::new(r.x + 8.0, top, r.w - 16.0, r.bottom() - top - 6.0);
        if self.queue.is_empty() {
            let t = Rect::new(area.x, area.y + 30.0, area.w, 24.0);
            ui.text("The list is empty", &st.body_c, t, FAINT);
        }
        // From what is playing on, as much as there is room for.
        let shown = (area.h / 46.0).floor().max(1.0) as usize;
        let at = self.at.unwrap_or(0);
        let last = self.order.len().saturating_sub(shown);
        let from = at.saturating_sub(1).min(last);
        self.queue_rows = (area.y, from, shown.min(self.order.len() - from));
        // Where what is dragged would go.
        let moving = match self.drag {
            Some(Drag::Queue(p, y)) => self.queue_place(y).map(|to| (p, to)),
            _ => None,
        };
        for (n, place) in (from..self.order.len()).take(shown).enumerate() {
            let i = self.order[place];
            let Some(s) = self.queue.get(i).cloned() else {
                continue;
            };
            let row = Rect::new(area.x, area.y + n as f32 * 46.0, area.w, 44.0);
            let on = self.at == Some(place);
            ui.plate(row, 8.0, (QUEUE, i), Kind::Flat(on));
            match moving {
                Some((p, _)) if p == place => ui.c.fill_round_rect(row, 8.0, SELECTED),
                Some((p, to)) if to == place && p != to => {
                    // Above it, or below it when it goes down.
                    let y = if to < p {
                        row.y - 1.5
                    } else {
                        row.bottom() + 0.5
                    };
                    let line = Rect::new(row.x + 4.0, y, row.w - 8.0, 2.0);
                    ui.c.fill_round_rect(line, 1.0, ACCENT);
                }
                _ => {}
            }
            let pic = Rect::new(row.x + 5.0, row.y + 5.0, 34.0, 34.0);
            self.covers.draw(ui, &s.path, named(&s), pic, 6.0);
            let x = pic.right() + 10.0;
            let w = row.right() - x - 8.0;
            let color = if on { ACCENT } else { TEXT };
            ui.text(
                &s.title,
                &st.body,
                Rect::new(x, row.y + 4.0, w, 20.0),
                color,
            );
            ui.text(
                s.by(),
                &st.small,
                Rect::new(x, row.y + 22.0, w, 18.0),
                MUTED,
            );
        }
    }

    /// The words of what plays, as Windows Media Player showed them.
    fn draw_lyrics(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        let t = Rect::new(r.x + 16.0, r.y + 4.0, 200.0, 34.0);
        ui.text("Lyrics", &st.heading, t, TEXT);
        let (x, w) = (r.x + 16.0, r.w - 32.0);
        let say = |ui: &mut Ui<'_, '_>, text: &str| {
            let t = Rect::new(r.x, r.y + 74.0, r.w, 24.0);
            ui.text(text, &st.body_c, t, FAINT);
        };
        let Some(song) = self.now() else {
            return say(ui, "Nothing is playing");
        };
        ui.text(
            &song.title,
            &st.strong,
            Rect::new(x, r.y + 40.0, w, 20.0),
            TEXT,
        );
        let by = if song.film() { "Film" } else { song.by() };
        ui.text(by, &st.small, Rect::new(x, r.y + 59.0, w, 18.0), MUTED);
        let words = match &self.lyrics {
            Some((p, Some(words))) if *p == song.path => words.as_str(),
            Some((p, None)) if *p == song.path => return,
            _ => "",
        };
        if words.trim().is_empty() {
            return say(ui, "There are no lyrics in this song's file");
        }
        let text = utf16_of_lines(words);
        let area = Rect::new(x, r.y + 88.0, w, r.bottom() - r.y - 96.0);
        let tall = ui.r.measure_height(&text, &st.wrap, w) + 12.0;
        self.lyrics_scroll = self.lyrics_scroll.clamp(0.0, (tall - area.h).max(0.0));
        let y = area.y - self.lyrics_scroll;
        ui.clip(area, |ui| {
            ui.c.text(&text, &st.wrap, Rect::new(x, y, w, tall), TEXT);
        });
    }

    fn draw_details(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        let Some(d) = &mut self.details else { return };
        let t = Rect::new(r.x + 16.0, r.y + 4.0, 200.0, 34.0);
        ui.text("Details", &st.heading, t, TEXT);
        let (x, w) = (r.x + 16.0, r.w - 32.0);
        let mut y = r.y + 44.0;
        for (i, (label, f)) in DETAILS.iter().zip(&mut d.fields).enumerate() {
            // The last two, numbers, are beside each other.
            let half = (w - 12.0) / 2.0;
            let (x, w) = match i {
                5 => (x, half),
                6 => (x + half + 12.0, half),
                _ => (x, w),
            };
            ui.text(label, &st.small, Rect::new(x, y, w, 18.0), MUTED);
            let at = Rect::new(x, y + 20.0, w, 32.0);
            f.draw(ui, at, (DETAIL, i), d.at == i, "");
            if i != 5 {
                y += 60.0;
            }
        }
        let half = (w - 8.0) / 2.0;
        let y = y + 6.0;
        let (label, kind) = match d.busy {
            true => ("Saving\u{2026}", Kind::Off),
            false => ("Save", Kind::Primary),
        };
        ui.button(Rect::new(x, y, half, 34.0), label, SAVE_DETAILS, kind);
        let at = Rect::new(x + half + 8.0, y, half, 34.0);
        ui.button(at, "Cancel", CLOSE_DETAILS, Kind::Normal);
        let name = d.song.path.file_name().unwrap_or_default();
        let at = Rect::new(x, y + 46.0, w, 18.0);
        ui.text(&name.to_string_lossy(), &st.small, at, FAINT);
    }

    fn draw_equalizer(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        let t = Rect::new(r.x + 16.0, r.y + 4.0, 140.0, 34.0);
        ui.text("Equalizer", &st.heading, t, TEXT);
        let on = self.store.equalizer;
        let b = Rect::new(r.right() - 72.0, r.y + 6.0, 58.0, 30.0);
        ui.button(b, if on { "On" } else { "Off" }, EQ_ON, Kind::Toggle(on));
        let (mut x, mut y) = (r.x + 14.0, r.y + 48.0);
        for (i, (name, gains)) in PRESETS.iter().enumerate() {
            let w = ui.button_w(name);
            if x + w > r.right() - 12.0 {
                (x, y) = (r.x + 14.0, y + 38.0);
            }
            let is = on && *gains == self.store.gains;
            ui.button(
                Rect::new(x, y, w, 32.0),
                name,
                (PRESET, i),
                Kind::Toggle(is),
            );
            x += w + 6.0;
        }
        let top = y + 56.0;
        let area = Rect::new(
            r.x + 18.0,
            top,
            r.w - 36.0,
            (r.bottom() - top - 56.0).min(230.0),
        );
        self.bands_r = area;
        let step = area.w / BANDS.len() as f32;
        let mid = area.y + area.h / 2.0;
        ui.c.fill_rect(Rect::new(area.x, mid, area.w, 1.0), white(0.10));
        for (i, (hz, db)) in BANDS.iter().zip(self.store.gains).enumerate() {
            let x = area.x + (i as f32 + 0.5) * step;
            ui.c.fill_round_rect(Rect::new(x - 2.0, area.y, 4.0, area.h), 2.0, white(0.12));
            let y = mid - db / MOST * area.h / 2.0;
            let (a, b) = (y.min(mid), y.max(mid));
            let color = if on { ACCENT } else { white(0.35) };
            ui.c.fill_round_rect(Rect::new(x - 2.0, a, 4.0, b - a), 2.0, color);
            let hot = ui.hot((BAND, i)) || self.drag == Some(Drag::Band(i));
            let k = if hot { 8.5 } else { 7.0 };
            ui.c.fill_ellipse(x, y, k, k, if on { TEXT } else { white(0.6) });
            let col = Rect::new(x - step / 2.0, area.y - 10.0, step, area.h + 20.0);
            ui.hit(col, (BAND, i));
            let label = match *hz {
                h if h >= 1000.0 => format!("{}k", h / 1000.0),
                h => format!("{h}"),
            };
            let t = Rect::new(x - step / 2.0 - 4.0, area.bottom() + 8.0, step + 8.0, 18.0);
            ui.text(&label, &self.time, t, MUTED);
        }
    }

    /// The line that shows where it is.
    fn draw_seek(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        self.seek_r = r;
        let (at, long) = self.time();
        let part = match self.drag {
            Some(Drag::Seek(p)) => p,
            _ if long > 0.0 => (at / long).clamp(0.0, 1.0) as f32,
            _ => 0.0,
        };
        let hot = long > 0.0 && (ui.hot(SEEK) || matches!(self.drag, Some(Drag::Seek(_))));
        let h = if hot { 6.0 } else { 4.0 };
        let line = Rect::new(r.x, r.y + (r.h - h) / 2.0, r.w, h);
        ui.c.fill_round_rect(line, h / 2.0, white(0.14));
        if part > 0.0 {
            let w = (line.w * part).max(h);
            ui.c.fill_round_rect(Rect::new(line.x, line.y, w, h), h / 2.0, ACCENT);
        }
        if hot {
            let x = line.x + line.w * part;
            ui.c.fill_ellipse(x, r.y + r.h / 2.0, 7.0, 7.0, TEXT);
        }
        if long > 0.0 {
            ui.hit(r, SEEK);
        }
    }

    /// The big round button, with light on its upper half.
    fn draw_play(&mut self, ui: &mut Ui<'_, '_>, cx: f32, cy: f32, k: f32) {
        let held = ui.held(PLAY);
        let k = if held { k - 1.0 } else { k };
        let r = Rect::new(cx - k, cy - k, 2.0 * k, 2.0 * k);
        ui.c.shadow(r, k, 3.0, 12.0, ACCENT.with_alpha(0.35));
        let a = if ui.hot(PLAY) { 1.0 } else { 0.86 };
        ui.c.fill_ellipse(cx, cy, k, k, ACCENT.with_alpha(a));
        let top = Rect::new(cx - k * 0.80, cy - k * 0.94, k * 1.60, k * 1.05);
        ui.c.fill_round_rect_vgradient(top, k * 0.52, white(0.42), white(0.02));
        ui.c.stroke_ellipse(cx, cy, k - 0.5, k - 0.5, white(0.35), 1.0);
        let glyph = if self.playing() {
            '\u{F8AE}'
        } else {
            '\u{F5B0}'
        };
        let at = match glyph {
            '\u{F5B0}' => Rect::new(r.x + 1.5, r.y, r.w, r.h),
            _ => r,
        };
        ui.glyph(glyph, &self.play, at, TEXT);
        ui.hit(r, PLAY);
    }

    fn draw_song(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        let st = ui.st;
        let Some(s) = self.now() else { return };
        let pic = Rect::new(r.x, r.y, r.h, r.h);
        self.covers.draw(ui, &s.path, named(&s), pic, 8.0);
        let x = pic.right() + 12.0;
        let w = (r.right() - x).max(0.0);
        let mid = r.y + r.h / 2.0;
        ui.text(
            &s.title,
            &st.strong,
            Rect::new(x, mid - 21.0, w, 21.0),
            TEXT,
        );
        let by = match s.film() {
            true => "Film",
            false => s.by(),
        };
        ui.text(by, &st.small, Rect::new(x, mid, w, 20.0), MUTED);
        ui.hit(r, SONG);
    }

    fn draw_bar(&mut self, ui: &mut Ui<'_, '_>, bar: Rect) {
        let st = ui.st;
        ui.c.fill_rect(bar, white(0.035));
        ui.c.fill_rect(Rect::new(bar.x, bar.y, bar.w, 1.0), white(0.06));
        let (at, long) = self.time();
        let at = match self.drag {
            Some(Drag::Seek(p)) => f64::from(p) * long,
            _ => at,
        };
        let line = bar.y + 6.0;
        ui.text(
            &minutes(at),
            &self.time,
            Rect::new(bar.x + 10.0, line, 52.0, 16.0),
            MUTED,
        );
        let r = Rect::new(bar.right() - 62.0, line, 52.0, 16.0);
        ui.text(&minutes(long), &self.time, r, MUTED);
        self.draw_seek(ui, Rect::new(bar.x + 66.0, line, bar.w - 132.0, 16.0));

        let mid = bar.y + 60.0;
        let cx = bar.x + bar.w / 2.0;
        let left = cx - 168.0 - bar.x;
        self.draw_song(ui, Rect::new(bar.x + 14.0, mid - 28.0, left - 24.0, 56.0));
        let round = |dx: f32, k: f32| Rect::new(cx + dx - k, mid - k, 2.0 * k, 2.0 * k);
        let s = &self.store;
        let repeat = match s.repeat {
            Repeat::One => '\u{E8ED}',
            _ => '\u{E8EE}',
        };
        // In a narrow window only what is needed most.
        let narrow = bar.w < 460.0;
        let buttons = [
            (-144.0, 17.0, '\u{E8B1}', SHUFFLE, s.shuffle),
            (-102.0, 17.0, '\u{E71A}', STOP, false),
            (-56.0, 19.0, '\u{F8AC}', PREV, false),
            (56.0, 19.0, '\u{F8AD}', NEXT, false),
            (102.0, 17.0, repeat, REPEAT, s.repeat != Repeat::Off),
        ];
        let end = cx + if narrow { 79.0 } else { 123.0 };
        for (dx, k, glyph, id, on) in buttons {
            if narrow && !matches!(id, PREV | NEXT) {
                continue;
            }
            let r = round(dx, k);
            let color = ui.plate(r, k, id, Kind::Flat(false));
            ui.glyph(glyph, &st.glyph, r, if on { ACCENT } else { color });
        }
        self.draw_play(ui, cx, mid, 27.0);

        // From the right: the volume, then what else there is.
        let v = Rect::new(bar.right() - 112.0, mid - 8.0, 94.0, 16.0);
        self.volume_r = v;
        if v.x - 8.0 < end {
            return;
        }
        let vol = self.store.volume;
        ui.c.fill_round_rect(Rect::new(v.x, mid - 2.0, v.w, 4.0), 2.0, white(0.14));
        let part = (v.w * vol).max(4.0);
        ui.c.fill_round_rect(Rect::new(v.x, mid - 2.0, part, 4.0), 2.0, ACCENT);
        let k = if ui.hot(VOLUME) { 7.0 } else { 5.5 };
        ui.c.fill_ellipse(v.x + v.w * vol, mid, k, k, TEXT);
        ui.hit(Rect::new(v.x - 8.0, v.y - 8.0, v.w + 16.0, 32.0), VOLUME);
        let glyph = match vol {
            0.0 => '\u{E74F}',
            v if v < 0.34 => '\u{E993}',
            v if v < 0.67 => '\u{E994}',
            _ => '\u{E767}',
        };
        let mut x = v.x - 44.0;
        if x >= end {
            ui.icon(
                Rect::new(x, mid - 16.0, 34.0, 32.0),
                glyph,
                MUTE,
                Kind::Flat(false),
            );
        }
        let full = self.full.is_some();
        for (glyph, id, on, wanted) in [
            ('\u{E740}', FULL, full, true),
            ('\u{E2B3}', MINI, false, !full),
            ('\u{E9E9}', EQUALIZER, self.panel == Panel::Equalizer, !full),
            ('\u{E90B}', UPNEXT, self.panel == Panel::Queue, !full),
            ('\u{E712}', MORE, false, true),
        ] {
            x -= 36.0;
            if wanted && x > cx + 130.0 {
                ui.icon(
                    Rect::new(x, mid - 16.0, 34.0, 32.0),
                    glyph,
                    id,
                    Kind::Flat(on),
                );
            }
        }
        if self.speed != 1.0 {
            let r = Rect::new(x - 52.0, mid - 15.0, 48.0, 30.0);
            if r.x > cx + 130.0 {
                ui.plate(r, 8.0, SPEED, Kind::Flat(false));
                let label = format!("{}\u{D7}", self.speed);
                ui.text(&label, &st.small_c, r, ACCENT);
                x = r.x;
            }
        }
        // Which visualization.
        if self.view == View::Now && !self.now().is_some_and(|s| s.film()) && !full {
            let w = 72.0;
            let r = Rect::new(x - w - 6.0, mid - 15.0, w, 30.0);
            if r.x > cx + 130.0 {
                ui.plate(r, 8.0, VISUAL, Kind::Flat(false));
                let name = KINDS[self.store.visual.min(KINDS.len() - 1)];
                ui.text(name, &st.small_c, r, MUTED);
            }
        }
    }

    fn draw_small(&mut self, ui: &mut Ui<'_, '_>, (w, h): (f32, f32)) {
        let st = ui.st;
        self.draw_song(ui, Rect::new(14.0, 12.0, w - 14.0 - 138.0, 48.0));
        if self.now().is_none() {
            let r = Rect::new(16.0, 12.0, 160.0, 48.0);
            ui.text("Nothing is playing", &st.body, r, MUTED);
        }
        let (at, long) = self.time();
        let y = h - 56.0;
        self.draw_seek(ui, Rect::new(14.0, y, w - 28.0, 12.0));
        let mid = h - 24.0;
        let t = format!("{} / {}", minutes(at), minutes(long));
        ui.text(
            &t,
            &st.small,
            Rect::new(14.0, mid - 10.0, 120.0, 20.0),
            MUTED,
        );
        let cx = w / 2.0;
        for (dx, glyph, id) in [(-44.0, '\u{F8AC}', PREV), (44.0, '\u{F8AD}', NEXT)] {
            let r = Rect::new(cx + dx - 16.0, mid - 16.0, 32.0, 32.0);
            ui.icon(r, glyph, id, Kind::Flat(false));
        }
        self.draw_play(ui, cx, mid - 2.0, 19.0);
        let r = Rect::new(w - 46.0, mid - 16.0, 34.0, 32.0);
        ui.icon(r, '\u{E2B4}', MINI, Kind::Flat(false));
    }
}

impl App for Player {
    fn keeps_place(&self) -> bool {
        self.small.is_none()
    }

    /// Tab goes through the controls, the places, the albums and artists, as in Windows
    /// Media Player; not while a name or a song's details are typed, which have their own.
    fn tabs(&self) -> bool {
        self.details.is_none() && self.naming.is_none() && self.full.is_none()
    }

    /// Not the songs, which the arrows go through, nor the sliders and what is drawn.
    fn stops(&self, id: Id) -> bool {
        !matches!(
            id,
            (ROW | BAND | STARS, _) | VOLUME | SEEK | SCROLL | VISUAL
        )
    }

    /// The selected song's menu.
    fn menu_at(&self) -> Option<(f32, f32)> {
        let r = self.selected_at.filter(|_| self.small.is_none())?;
        Some((r.x + 60.0, r.y + r.h / 2.0))
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let size = ui.size();
        let (w, h) = size;
        self.place(size);
        self.show_subtitles(ui.r);
        if self.full.is_some() {
            ui.c.fill_rect(Rect::new(0.0, 0.0, w, h), Color::rgba(0, 0, 0, 1.0));
            if self.bar {
                self.draw_bar(ui, Rect::new(0.0, h - BAR_H, w, BAR_H));
            }
            return;
        }
        if h < 220.0 || (w < 480.0 && self.view != View::Now) {
            return self.draw_small(ui, size);
        }
        // The title bar.
        ui.text(
            "Player",
            &st.heading,
            Rect::new(18.0, 4.0, 100.0, 36.0),
            TEXT,
        );
        if !self.back.is_empty() {
            let r = Rect::new(SIDE_W - 44.0, 6.0, 34.0, 32.0);
            ui.icon(r, '\u{E72B}', BACK, Kind::Flat(false));
        }
        let room = w - SIDE_W - crow_ui::caption::WIDTH - 30.0;
        let f = Rect::new(SIDE_W + 8.0, 6.0, room.clamp(80.0, 320.0), 32.0);
        let focused = self.searching;
        self.search
            .draw(ui, f, SEARCH, focused, "Search songs, artists, albums");
        if let Some(n) = &self.note {
            let x = f.right() + 14.0;
            let r = Rect::new(
                x,
                6.0,
                (w - crow_ui::caption::WIDTH - x - 8.0).max(0.0),
                32.0,
            );
            ui.text(n, &st.small, r, AMBER);
        }
        self.draw_side(ui, h);
        self.draw_content(ui, size);
        if self.panel != Panel::None {
            let r = Rect::new(
                w - PANEL_W,
                TITLE_H,
                PANEL_W - 8.0,
                h - TITLE_H - BAR_H - 8.0,
            );
            ui.c.fill_round_rect(r, 12.0, CARD);
            match self.panel {
                Panel::Queue => self.draw_queue(ui, r),
                Panel::Details => self.draw_details(ui, r),
                Panel::Lyrics => self.draw_lyrics(ui, r),
                _ => self.draw_equalizer(ui, r),
            }
        }
        self.draw_bar(ui, Rect::new(0.0, h - BAR_H, w, BAR_H));
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Start => {
                if let Some(w) = cx.win {
                    self.start(w, cx);
                }
            }
            Ev::Down {
                x,
                y,
                id,
                button,
                clicks,
            } => {
                let taken = matches!(
                    id,
                    Some(SEEK | VOLUME | SCROLL | SEARCH | NAME | (BAND | DETAIL, _))
                );
                self.down(x, y, id, button, clicks, cx);
                return taken || button != Button::Left;
            }
            Ev::Move { x, y } => {
                if self.drag.is_some() {
                    self.dragged(x, y);
                    return true;
                }
                if self.full.is_some() {
                    cx.timer(T_HIDE, 2500);
                    if !std::mem::replace(&mut self.bar, true) {
                        return true;
                    }
                }
                if let Some(d) = &mut self.details
                    && d.fields[d.at].moved(x, cx)
                {
                    return true;
                }
                return self.searching && self.search.moved(x, cx);
            }
            Ev::Up { .. } => {
                self.search.release();
                if let Some(d) = &mut self.details {
                    d.fields[d.at].release();
                }
                match self.drag.take() {
                    Some(Drag::Seek(p)) => {
                        let long = self.time().1;
                        self.seek(f64::from(p) * long);
                    }
                    Some(Drag::Volume | Drag::Band(_)) => self.store.save(),
                    Some(Drag::Queue(p, y)) => {
                        if let Some(to) = self.queue_place(y) {
                            self.move_in_queue(p, to);
                        }
                    }
                    _ => return false,
                }
            }
            Ev::Leave => {
                self.drag = None;
                self.search.release();
            }
            Ev::Click(MORE) => self.more(cx.at, cx),
            Ev::Click(id) => self.clicked(id, cx),
            Ev::Wheel { x, y, notches, .. }
                if self.panel == Panel::Lyrics
                    && x >= cx.size.0 - PANEL_W
                    && y < cx.size.1 - BAR_H =>
            {
                let step = crow_win32::wheel::by(notches, 54.0, 300.0);
                self.lyrics_scroll = (self.lyrics_scroll - step).max(0.0);
            }
            Ev::Wheel { x, y, notches, .. } => {
                let v = self.volume_r;
                if Rect::new(v.x - 50.0, v.y - 20.0, v.w + 70.0, v.h + 40.0).contains(x, y) {
                    self.set_volume(self.store.volume + notches * 0.03);
                } else if (self.full.is_some() || self.view == View::Now)
                    && self.content(cx.size).contains(x, y)
                {
                    // Over what is playing.
                    self.set_volume(self.store.volume + notches * 0.05);
                } else {
                    let most = (self.tall - self.list.h).max(0.0);
                    self.scroll = (self.scroll - crow_win32::wheel::by(notches, 96.0, self.list.h))
                        .clamp(0.0, most);
                }
            }
            Ev::Key(vk) => return self.key(vk, cx),
            Ev::Char(c) => {
                if let Some(d) = &mut self.details {
                    return d.fields[d.at].char(c, cx.win);
                }
                if let Some(f) = &mut self.naming {
                    return f.char(c, cx.win);
                }
                // A film is watched: typing is not for finding another.
                if !self.searching
                    && self.video.is_some()
                    && (self.full.is_some() || self.view == View::Now)
                {
                    match c {
                        'f' | 'F' => self.set_full(self.full.is_none(), cx),
                        'm' | 'M' => self.clicked(MUTE, cx),
                        _ => return false,
                    }
                    return true;
                }
                // Typing searches.
                if !self.searching && !c.is_control() && c != ' ' && !cx.mods.ctrl {
                    self.searching = true;
                    if self.view == View::Now {
                        self.go(View::Songs);
                    }
                }
                if !self.searching || !self.search.char(c, cx.win) {
                    return false;
                }
                self.scroll = 0.0;
                self.fill();
            }
            Ev::Timer(T_TICK) => {
                self.tick_subtitles(cx);
                self.count_play();
                if silent() {
                    let (at, long) = self.time();
                    let name = self.now().map_or(String::new(), |s| s.title.clone());
                    eprintln!("{name}: {at:.2} of {long:.2}, {}", self.playing());
                    if let Some(v) = &self.video {
                        let (text, _) = subtitles::at(&self.subs.cues, at);
                        eprintln!("  {:?}, subtitle {text:?}", v.tracks());
                    }
                }
                let hidden = cx.win.is_some_and(|w| w.hwnd().is_minimized());
                return !hidden && (self.full.is_none() || self.bar);
            }
            Ev::Timer(T_SUBS) => {
                self.tick_subtitles(cx);
                return false;
            }
            Ev::Posted(m) if m.id == WM_MOVE => {
                self.show_subtitles(cx.r);
                return false;
            }
            Ev::Timer(T_SLEEP) => {
                cx.stop(T_SLEEP);
                self.sleep = None;
                if self.playing() {
                    self.pause(cx);
                }
                self.note = Some("Stopped by the sleep timer".into());
            }
            Ev::Timer(T_TURN) => {
                cx.stop(T_TURN);
                self.take_turns(cx);
            }
            Ev::Timer(T_HIDE) => {
                cx.stop(T_HIDE);
                if self.full.is_some() {
                    self.bar = false;
                }
            }
            Ev::Picked(id) => self.picked(id, cx),
            // Subtitles for the film that plays.
            Ev::Dropped(files)
                if self.video.is_some() && files.iter().all(|f| subtitles::is(f)) =>
            {
                for f in files {
                    let _ = self.news.0.send(News::Subtitles(f));
                }
                self.take_news(cx);
            }
            Ev::Dropped(files) => self.open(&files, cx),
            Ev::Ready => {
                self.covers.take(cx.r);
                self.take_news(cx);
            }
            Ev::Hidden => self.covers.release(),
            Ev::Posted(m) => return self.posted(&m, cx),
            Ev::End => {
                self.store.save();
                self.remember();
                self.running = None;
                self.subs.pane = None;
                self.engine.tell(Order::Stop);
                self.video = None;
                self.transport = None;
                self.visual = None;
                power::keep_display_on(false);
                self.write_all();
                return false;
            }
            _ => return false,
        }
        true
    }
}

impl Player {
    /// What the workers found out.
    fn take_news(&mut self, cx: &Cx<'_>) {
        while let Ok(n) = self.news.1.try_recv() {
            match n {
                News::Library(songs) => self.learn_again(songs),
                News::Open(files) => self.open(&files, cx),
                News::Gathered(n, songs, add) => self.gathered(n, songs, add, cx),
                News::Beside(film, files, cues) => self.found_subtitles(film, files, cues, cx),
                News::Subtitles(f) => {
                    let label = f.file_name().unwrap_or_default();
                    let label = label.to_string_lossy().into_owned();
                    self.subs.files.push((label, f));
                    self.choose_subtitles(Some(self.subs.files.len() - 1));
                    self.tick_subtitles(cx);
                }
                News::Changed(path, r) => self.changed(path, r, cx),
                News::Rated(path, rating, r) => self.was_rated(path, rating, r, cx),
                News::Lyrics(path, words) => {
                    if let Some(l) = self.lyrics.as_mut().filter(|l| l.0 == path) {
                        l.1 = Some(words.unwrap_or_default());
                    }
                }
                News::Art(path, bytes) => {
                    if let Some(s) = self.now().filter(|s| s.path == path)
                        && let Some(t) = &self.transport
                    {
                        let _ = t.show(&to_show(&s, Some(bytes)));
                    }
                }
            }
        }
    }

    /// Something happened elsewhere.
    fn posted(&mut self, m: &crow_win32::Msg, cx: &mut Cx<'_>) -> bool {
        match m.id {
            M_ENGINE => match engine::Event::of(m.wparam) {
                Some(engine::Event::WentOn) => {
                    self.failures = 0;
                    if self.store.repeat != Repeat::One {
                        self.at = self.following();
                    }
                    self.running = self.now();
                    self.counted = false;
                    self.after();
                    self.write_ratings(cx);
                    self.read_lyrics(cx);
                    if let Some(s) = self.now() {
                        self.tell_windows(&s, cx);
                        if let Some(w) = self.win {
                            w.set_title(&format!("{} \u{2013} Player", s.title));
                        }
                    }
                }
                Some(engine::Event::Ended) => {
                    self.failures = 0;
                    self.next(true, cx);
                }
                Some(engine::Event::Failed) => {
                    let t = self.engine.shared.trouble();
                    let name = self.now().map_or(String::new(), |s| s.title.clone());
                    self.failed(format!("Can't play {name}: {t}"), cx);
                }
                None => return false,
            },
            M_VIDEO => match video::Event::of(m.wparam) {
                Some(video::Event::Known) => {
                    self.failures = 0;
                    self.placed = None;
                    if let Some(v) = &self.video {
                        if let Some(at) = self.resume_at.take() {
                            let _ = v.seek(at);
                        }
                        let _ = v.set_speed(f64::from(self.speed));
                    }
                    self.tick_subtitles(cx);
                }
                Some(video::Event::Ended) => self.next(true, cx),
                Some(video::Event::Failed) => {
                    let name = self.now().map_or(String::new(), |s| s.title.clone());
                    self.failed(format!("Windows can't play {name}"), cx);
                }
                _ => return false,
            },
            M_KEYS => match Press::of(m.wparam) {
                Some(Press::Play) if !self.playing() => self.toggle(cx),
                Some(Press::Pause) if self.playing() => self.toggle(cx),
                Some(Press::Next) => self.next(false, cx),
                Some(Press::Previous) => self.previous(cx),
                Some(Press::Stop) => self.stop(cx),
                _ => return false,
            },
            visual::MOUSE => match m.wparam {
                visual::TWICE => self.set_full(self.full.is_none(), cx),
                visual::RIGHT => {
                    if let (Some(w), Some((x, y))) = (self.win, crow_win32::monitor::cursor()) {
                        let (x, y) = w.screen_to_client(x, y);
                        let d = w.dpi();
                        self.more((dpi::to_dips(x, d), dpi::to_dips(y, d)), cx);
                    }
                }
                visual::CLICKED if self.video.is_some() && self.full.is_none() => {}
                visual::MOVED if self.full.is_some() => {
                    cx.timer(T_HIDE, 2500);
                    if std::mem::replace(&mut self.bar, true) {
                        return false;
                    }
                }
                _ => return false,
            },
            _ if taskbarlist::clicked(m).is_some() => match taskbarlist::clicked(m) {
                Some(THUMB_PREV) => self.previous(cx),
                Some(THUMB_PLAY) => self.toggle(cx),
                Some(THUMB_NEXT) => self.next(false, cx),
                _ => return false,
            },
            id if id == register("TaskbarButtonCreated") => self.button_created(cx),
            id if id == register(OPEN) => {
                let files = take_left();
                if files.is_empty() {
                    return false;
                }
                self.left(&files, cx);
            }
            _ => return false,
        }
        true
    }
}

// --- One window ------------------------------------------------------------------------------

/// Leaves what is to be played for the Player that is open already.
fn leave(files: &[PathBuf]) -> std::io::Result<()> {
    let dir = library::home().ok_or_else(|| std::io::Error::other("no place for it"))?;
    std::fs::create_dir_all(&dir)?;
    let text: String = files.iter().map(|f| format!("{}\n", f.display())).collect();
    std::fs::write(dir.join(format!("open-{}", std::process::id())), text)
}

fn take_left() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let dir = library::home().and_then(|d| std::fs::read_dir(d).ok());
    for e in dir.into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with("open-") {
            let text = std::fs::read_to_string(e.path()).unwrap_or_default();
            out.extend(text.lines().map(PathBuf::from));
            let _ = std::fs::remove_file(e.path());
        }
    }
    out
}

/// Songs that are not there, for a picture of the window.
fn demo(p: &mut Player) {
    let albums = [
        ("Night Drive", "Violet Lanes", 2021),
        ("Paper Boats", "The Harbour", 2018),
        ("Slow Light", "Ida Nørgaard", 2023),
        ("Kitchen Songs", "Two Spoons", 2015),
        ("Concrete Garden", "Vale", 2020),
        ("Blue Hour", "Marlow", 2019),
        ("Static Bloom", "Violet Lanes", 2023),
        ("Winter Maps", "The Harbour", 2022),
        ("Small Hours", "Nightjar Trio", 2012),
        ("Sun on Tiles", "Casa Norte", 2017),
    ];
    let names = [
        "Morning line",
        "A longer road",
        "Window seat",
        "Salt",
        "Half past",
        "The other side",
        "Lanterns",
        "Homeward",
    ];
    let mut songs = Vec::new();
    for (k, (album, by, year)) in albums.iter().enumerate() {
        for (i, n) in names.iter().enumerate() {
            songs.push(Song {
                path: format!(r"Q:\Music\{by}\{album}\{i} {n}.flac").into(),
                title: n.to_string(),
                artist: by.to_string(),
                album_artist: by.to_string(),
                album: album.to_string(),
                track: i as u32 + 1,
                year: *year,
                seconds: 160.0 + ((i * 37 + k * 23) % 140) as f64,
                // Some were given stars.
                rating: match k % 3 {
                    2 => library::rating((i as u32 * 7 + k as u32) % 6),
                    _ => 0,
                },
                ..Default::default()
            });
        }
    }
    for n in ["Harbour at dawn", "Cycling tour", "Garden time lapse"] {
        songs.push(Song {
            path: format!(r"Q:\Videos\2025\{n}.mp4").into(),
            title: n.into(),
            seconds: 412.0,
            ..Default::default()
        });
    }
    // Each album came a week after the one before; some songs were heard.
    p.plays = Plays::default();
    for (n, s) in songs.iter_mut().enumerate() {
        s.added = 1_760_000_000 + (n as u64 / 8) * 604_800 + n as u64;
    }
    for (n, s) in songs.iter().enumerate().filter(|(n, _)| n % 7 == 3) {
        for k in 0..(n % 5 + 1) {
            p.plays.heard(&s.path, 1_765_000_000 + (n * 10 + k) as u64);
        }
    }
    p.learn(songs);
    p.lists = ["Evening", "Running"].map(PathBuf::from).into();
    p.queue = p.albums[2].songs.clone();
    p.order = (0..p.queue.len()).collect();
    p.at = Some(1);
    p.demo = true;
}

fn snapshot(out: &str, what: &str, r: &Renderer) -> crow_win32::Result<()> {
    let mut p = Player::new(r)?;
    p.store = Store {
        gains: PRESETS[1].1,
        ..Default::default()
    };
    demo(&mut p);
    let mut size = SIZE;
    match what {
        "artists" => p.go(View::Artists),
        "most" => p.go(View::Auto(Auto::Most)),
        "lyrics" => {
            p.panel = Panel::Lyrics;
            let path = p.now().map(|s| s.path.clone()).unwrap_or_default();
            let words = "The harbour lights are low tonight\nAnd every boat is home\n\n\
                         I count the ropes, I count the waves\nI count the hours alone\n\n\
                         So leave a lantern in the window, leave the door undone\n\
                         The tide will turn, the morning comes\nAnd then the long way home";
            p.lyrics = Some((path, Some(words.into())));
        }
        "songs" => p.go(View::Songs),
        "films" => p.go(View::Films),
        "album" => p.go(View::Album(3)),
        "equalizer" => {
            p.panel = Panel::Equalizer;
            p.store.equalizer = true;
        }
        "queue" | "drag" => p.panel = Panel::Queue,
        "details" => {
            p.speed = 1.5;
            p.go(View::Album(3));
            p.edit_details(p.rows[1].clone());
        }
        "now" | "subtitles" | "alchemy" | "strings" => {
            p.go(View::Now);
            p.panel = Panel::Queue;
            p.store.visual = match what {
                "now" | "subtitles" => 0,
                "alchemy" => 1,
                _ => 2,
            };
            let pixels = visual::picture(p.store.visual, (900, 560))?;
            p.shot = r.image_from_pixels(&pixels, 96.0).ok();
            if what == "subtitles" {
                let text = "We should have turned left\nat the lighthouse.".into();
                p.subs.cues = vec![Cue {
                    from: 0.0,
                    to: 1.0,
                    text,
                }];
            }
        }
        "small" => size = SMALL,
        _ => {}
    }
    app::snapshot(out, size, r, &mut p, |d| {
        // The second song dragged below the fourth.
        if what == "drag" {
            let top = d.app.queue_rows.0;
            d.app.drag = Some(Drag::Queue(1, top + 3.0 * 46.0 + 20.0));
        }
    })
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = app::snapshot_arg(&mut args);
    let go = || -> crow_win32::Result<()> {
        let r = Renderer::new()?;
        if let Some(out) = shot {
            return snapshot(&out, args.first().map_or("albums", String::as_str), &r);
        }
        let files: Vec<PathBuf> = args
            .iter()
            .map(|a| std::path::absolute(a).unwrap_or_else(|_| a.into()))
            .collect();
        let checking = std::env::var_os("CROWSHELL_TEST_MONITOR").is_some();
        // Of several that start at once, the others wait until the first has its window.
        let mut only = None;
        for _ in 0..if checking { 0 } else { 100 } {
            if let Some(open) = Hwnd::find_by_class(CLASS) {
                if !files.is_empty() && leave(&files).is_ok() {
                    open.post(register(OPEN), 0, 0);
                }
                open.activate();
                return Ok(());
            }
            only = Only::one("Local\\CrowShell.Player", 100);
            if only.is_some() {
                break;
            }
        }
        let _only = only;
        let mut p = Player::new(&r)?;
        p.files = files;
        let o = app::Options {
            class: CLASS,
            title: "Player".into(),
            size: SIZE,
            min: (360.0, 120.0),
            caption: TITLE_H,
            backend: Backend::Software,
        };
        app::run(o, r, p)?;
        crow_win32::process::exit_now(0)
    };
    match go() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

/// What workers post when they are done is [`Ev::Ready`]; nothing else uses its message.
const _: () = assert!(READY != visual::MOUSE && READY != M_ENGINE);

#[cfg(test)]
mod tests {
    use super::*;

    fn player(n: usize) -> Player {
        let r = Renderer::new().unwrap();
        let mut p = Player::new(&r).unwrap();
        p.store = Store::default();
        let songs = (0..n).map(|i| Rc::new(Song::plain(Path::new(&format!("{i}.mp3")))));
        p.queue = songs.collect();
        p
    }

    #[test]
    fn the_order_goes_around() {
        let mut p = player(3);
        p.arrange(2);
        assert_eq!((p.at, p.following()), (Some(2), None));
        p.store.repeat = Repeat::All;
        assert_eq!(p.following(), Some(0));
        // In no order, each is played once, and what was clicked first.
        p.store.shuffle = true;
        p.arrange(1);
        assert_eq!(p.now().unwrap().title, "1");
        let mut all = p.order.clone();
        all.sort_unstable();
        assert_eq!(all, [0, 1, 2]);
    }

    #[test]
    fn a_list_is_not_replaced_unasked() {
        let mut p = player(2);
        p.arrange(0);
        let dir = library::lists_folder().unwrap();
        let name = |p: &mut Player, name: &str| {
            p.naming = Some(Field::with(name));
            p.save_list(false);
        };
        name(&mut p, "mine: 1");
        assert!(p.naming.is_none() && p.taken.is_none());
        let file = dir.join("mine- 1.m3u8");
        let first = std::fs::read_to_string(&file).unwrap();
        assert!(first.contains("0.mp3\n1.mp3\n"));
        // Another list, by a name that becomes the same file's.
        let mut q = player(1);
        q.arrange(0);
        name(&mut q, "Mine? 1");
        assert!(q.naming.is_some() && q.taken.as_deref() == Some("Mine? 1"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), first);
        q.save_list(true);
        assert!(q.naming.is_none());
        assert_ne!(std::fs::read_to_string(&file).unwrap(), first);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_library_is_sorted() {
        let mut p = player(0);
        demo(&mut p);
        assert_eq!((p.albums.len(), p.artists.len()), (10, 8));
        assert_eq!(p.albums[0].songs.len(), 8);
        p.go(View::Songs);
        assert_eq!(p.rows.len(), 80);
        p.search.set("salt harbour");
        p.fill();
        assert_eq!(p.rows.len(), 2);
        p.search.clear();
        p.go(View::Films);
        assert_eq!(p.rows.len(), 3);
        p.go_back();
        assert_eq!(p.view, View::Songs);
        assert_eq!(minutes(3725.0), "1:02:05");
    }

    #[test]
    fn the_menu_key_opens_the_selected_songs_menu() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut p = player(0);
        demo(&mut p);
        p.go(View::Songs);
        let out = std::env::temp_dir().join("crowshell-player-menu-key.png");
        let out = out.to_string_lossy().into_owned();
        let mut asked = Vec::new();
        app::snapshot(&out, SIZE, &r, &mut p, |d| {
            // Nothing selected: nothing opens.
            asked.push(d.menu_key().map(|m| m.len()));
            d.app.selected = Some(2);
            let _ = d.draw();
            asked.push(d.menu_key().map(|m| m.len()));
            // Scrolled out of sight: not either.
            d.app.selected = Some(70);
            let _ = d.draw();
            asked.push(d.menu_key().map(|m| m.len()));
        })
        .unwrap();
        let _ = std::fs::remove_file(&out);
        assert_eq!(asked[0], None);
        assert!(asked[1].is_some_and(|n| n > 3), "{asked:?}");
        assert_eq!(asked[2], None);
        assert!(matches!(p.target, Some(Target::Song(_))));
    }

    #[test]
    fn tab_goes_through_the_controls_not_the_songs() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut p = player(0);
        demo(&mut p);
        p.go(View::Songs);
        let out = std::env::temp_dir().join("crowshell-player-tabs.png");
        let out = out.to_string_lossy().into_owned();
        let mut seen = Vec::new();
        app::snapshot(&out, SIZE, &r, &mut p, |d| {
            seen.push(d.stops());
            // Naming a playlist: Tab is the field's.
            d.app.naming = Some(Field::default());
            let _ = d.draw();
            seen.push(d.stops());
        })
        .unwrap();
        let _ = std::fs::remove_file(&out);
        let all = &seen[0];
        for id in [PLAY, NEXT, PREV, SHUFFLE, REPEAT, MUTE, (NAV, 0)] {
            assert!(all.contains(&id), "{id:?} in {all:?}");
        }
        let passed = |id: &Id| matches!(*id, (ROW, _) | VOLUME | SEEK | SCROLL);
        assert!(!all.iter().any(passed), "{all:?}");
        assert!(seen[1].is_empty());
    }

    #[test]
    fn stars_are_sorted_and_wait_while_their_song_plays() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let out = std::env::temp_dir().join("crowshell-player-stars.png");
        let out = out.to_string_lossy().into_owned();
        let mut p = player(0);
        demo(&mut p);
        p.go(View::Album(3));
        app::snapshot(&out, SIZE, &r, &mut p, |d| {
            d.tell(Ev::Click((HEAD, 5)));
        })
        .unwrap();
        let stars: Vec<u32> = p.rows.iter().map(|s| library::stars(s.rating)).collect();
        assert_eq!(stars, [5, 4, 3, 3, 2, 2, 1, 0]);

        // Silence: MPEG 1 layer 3.
        let f = std::env::temp_dir().join(format!("crow-player-stars-{}.mp3", std::process::id()));
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        std::fs::write(&f, frame.repeat(80)).unwrap();
        let song = Rc::new(Song::plain(&f));
        let mut p = player(0);
        (p.queue, p.running) = (vec![song.clone()], Some(song.clone()));
        p.arrange(0);
        app::snapshot(&out, SIZE, &r, &mut p, |d| {
            d.app.target = Some(Target::Song(song.clone()));
            d.tell(Ev::Picked(P_RATE + 4));
            // It plays: not yet.
            assert_eq!(d.app.unrated.len(), 1);
            assert_eq!(d.app.rating(&song), 75);
            d.tell(Ev::Click(STOP));
            d.tell(Ev::Ready);
        })
        .unwrap();
        let _ = std::fs::remove_file(&out);
        assert!(p.unrated.is_empty() && p.note.is_none(), "{:?}", p.note);
        assert_eq!(tags::read(&f).unwrap().rating, 75);
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn the_player_makes_lists_of_what_was_added_heard_and_liked() {
        let mut p = player(0);
        demo(&mut p);
        let added = p.auto(Auto::Added);
        assert_eq!(added.len(), AUTO_MOST.min(80));
        assert_eq!(added[0].album, "Sun on Tiles");
        let most = p.auto(Auto::Most);
        let counts: Vec<u32> = most.iter().map(|s| p.plays.of(&s.path).0).collect();
        assert!(
            counts.windows(2).all(|w| w[0] >= w[1]) && counts[0] > 1,
            "{counts:?}"
        );
        let rated = p.auto(Auto::Rated);
        assert!(rated.iter().all(|s| library::stars(s.rating) >= 4));
        assert_eq!(library::stars(rated[0].rating), 5);
        assert!(AUTOS.iter().all(|a| p.has_auto(a.0)));
        p.go(View::Auto(Auto::Played));
        assert_eq!(p.rows.len(), most.len());
        // Nothing heard: no such lists.
        p.plays = Plays::default();
        assert!(!p.has_auto(Auto::Played) && !p.has_auto(Auto::Most));
        // Heard: half of it, or four minutes of a long one.
        assert!(!heard(59.0, 120.0) && heard(60.0, 120.0) && heard(240.0, 3600.0));
        assert!(!heard(10.0, 0.0));
    }

    #[test]
    fn the_preview_buttons_have_pictures() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        assert!(thumb_icons(&r, 96).is_some() && thumb_icons(&r, 144).is_some());
        let p = thumb_picture(&r, '\u{F8AD}', 24).unwrap();
        let seen = |a: u8| p.data.chunks(4).filter(|px| px[3] > a).count();
        // A sign in the middle, and room around it.
        assert!(
            seen(200) > 20 && seen(0) < 24 * 24 / 2,
            "{} {}",
            seen(200),
            seen(0)
        );
        assert_eq!(&p.data[..4], &[0, 0, 0, 0]);
        if let Some(out) = std::env::var_os("CROWSHELL_PLAYER_THUMB") {
            r.save(&p, &out.to_string_lossy()).unwrap();
        }
    }

    #[test]
    fn songs_are_dragged_to_another_place_in_the_queue() {
        let mut p = player(5);
        p.arrange(2);
        let titles = |p: &Player| -> String {
            let all = p.order.iter().map(|i| p.queue[*i].title.as_str());
            all.collect::<Vec<_>>().join("")
        };
        // What plays goes along.
        p.move_in_queue(2, 4);
        assert_eq!((titles(&p), p.at), ("01342".into(), Some(4)));
        p.move_in_queue(0, 4);
        assert_eq!((titles(&p), p.at), ("13420".into(), Some(3)));
        p.move_in_queue(4, 0);
        assert_eq!((titles(&p), p.at), ("01342".into(), Some(4)));
        p.move_in_queue(1, 9);
        assert_eq!(titles(&p), "01342");
        assert_eq!(p.now().unwrap().title, "2");
        // Rows of 46 from 100 on, the first being the second in the order.
        p.queue_rows = (100.0, 1, 3);
        let at = |y| p.queue_place(y);
        assert_eq!(
            [at(90.0), at(120.0), at(150.0), at(500.0)],
            [Some(1), Some(1), Some(2), Some(3)]
        );
        p.queue_rows = (100.0, 0, 0);
        assert_eq!(p.queue_place(120.0), None);
    }

    #[test]
    fn the_words_of_what_plays_are_shown() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        // An MP3 with words, as Windows Media Player wrote them (USLT, UTF-16).
        let mut body = vec![1u8];
        body.extend(b"eng");
        body.extend([0xFF, 0xFE, 0, 0, 0xFF, 0xFE]);
        body.extend(
            "Low tide\r\nHigh tide"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        let mut mp3 = b"ID3\x03\0\0\0\0\0".to_vec();
        mp3.push(body.len() as u8 + 10);
        mp3.extend(b"USLT");
        mp3.extend((body.len() as u32).to_be_bytes());
        mp3.extend([0, 0]);
        mp3.extend(body);
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        mp3.extend(frame.repeat(20));
        let f = std::env::temp_dir().join(format!("crow-player-words-{}.mp3", std::process::id()));
        std::fs::write(&f, mp3).unwrap();
        let mut p = player(0);
        p.queue = vec![Rc::new(Song::plain(&f))];
        p.arrange(0);
        let out = std::env::temp_dir().join("crowshell-player-words.png");
        let out = out.to_string_lossy().into_owned();
        app::snapshot(&out, SIZE, &r, &mut p, |d| {
            d.mods.ctrl = true;
            d.tell(Ev::Key(u16::from(b'L')));
            d.tell(Ev::Ready);
        })
        .unwrap();
        let _ = std::fs::remove_file(&out);
        let _ = std::fs::remove_file(&f);
        assert_eq!(p.panel, Panel::Lyrics);
        let words = p.lyrics.and_then(|l| l.1);
        assert_eq!(words.as_deref(), Some("Low tide\r\nHigh tide"));
        assert_eq!(
            utf16_of_lines("\r\nA\r\nB\rC\n"),
            "A\nB\nC".encode_utf16().collect::<Vec<_>>()
        );
    }
}
