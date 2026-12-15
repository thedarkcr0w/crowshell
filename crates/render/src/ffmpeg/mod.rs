//! Films through FFmpeg 9.1 (LGPL v3, its shared build): demuxing, decoding (with Direct3D 11
//! where the graphics card can), sound converted for the device and filtered, pictures
//! converted, subtitles. The DLLs are loaded when the first film is opened ([`dll`]); nothing
//! here is linked to them, so no program needs them to start.
//!
//! Everything FFmpeg allocates lives in an owning type here, freed on drop; what is handed
//! out is safe to use from any one thread at a time (`Send`), as FFmpeg's contexts are.
//!
//! - <https://ffmpeg.org/doxygen/trunk/group__libavf.html>
//! - <https://ffmpeg.org/doxygen/trunk/group__lavc__decoding.html>

mod audio;
mod codec;
pub mod dll;
pub(crate) mod hw;
mod picture;
#[allow(clippy::undocumented_unsafe_blocks, clippy::missing_safety_doc)]
mod sys;
mod testfilm;

use core::ffi::{CStr, c_char, c_int, c_void};
use std::ffi::CString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub use audio::{AudioFilter, Resampler, has_filter};
pub use codec::{Accel, Decoder, Got, SubPart, Subtitle, ass_text};
pub use dll::{Missing, api};
pub use hw::HwDevice;
pub use picture::{Scaler, VideoFilter};
pub use testfilm::{TestFilm, test_level, write_test_film};

pub(crate) use sys::*;

/// `AVERROR(EAGAIN)`.
const EAGAIN: c_int = -11;
/// `AVERROR_EOF`: `-MKTAG('E','O','F',' ')`.
const EOF: c_int = -(0x45 | (0x4F << 8) | (0x46 << 16) | (0x20 << 24));
/// `AV_NOPTS_VALUE`.
pub const NO_TIME: i64 = i64::MIN;
/// `AV_TIME_BASE`: what a format context's times are counted in.
const TIME_BASE: f64 = 1_000_000.0;

/// What went wrong, in FFmpeg's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: i32,
    pub text: String,
}

impl Error {
    fn of(code: c_int) -> Self {
        let mut buf = [0 as c_char; 256];
        let text = match api() {
            // SAFETY: a buffer of its length, which FFmpeg ends with a zero.
            Ok(a) => unsafe {
                (a.av_strerror)(code, buf.as_mut_ptr(), buf.len());
                CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
            },
            Err(e) => e.to_string(),
        };
        Self { code, text }
    }

    pub fn new(text: impl Into<String>) -> Self {
        Self {
            code: -1,
            text: text.into(),
        }
    }

    pub fn is_end(&self) -> bool {
        self.code == EOF
    }

    pub fn is_again(&self) -> bool {
        self.code == EAGAIN
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<Missing> for Error {
    fn from(m: Missing) -> Self {
        Self::new(m.to_string())
    }
}

pub type Result<T> = core::result::Result<T, Error>;

fn check(code: c_int) -> Result<c_int> {
    if code < 0 {
        Err(Error::of(code))
    } else {
        Ok(code)
    }
}

/// A C string FFmpeg gave, or nothing.
pub(crate) fn text(p: *const c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: FFmpeg's strings end with a zero and live as long as what holds them, which
    // outlives this call.
    Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

fn c(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

fn seconds(r: AVRational) -> f64 {
    match r.den {
        0 => 0.0,
        d => f64::from(r.num) / f64::from(d),
    }
}

/// `num / den`, or none.
fn ratio(r: AVRational) -> Option<(i32, i32)> {
    (r.num > 0 && r.den > 0).then_some((r.num, r.den))
}

/// Every key and value of a dictionary.
fn entries(d: *const AVDictionary) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Ok(a) = api() else { return out };
    let mut e: *const AVDictionaryEntry = core::ptr::null();
    let empty = c"";
    loop {
        // SAFETY: a dictionary of FFmpeg's (or none), walked with the entry before;
        // `AV_DICT_IGNORE_SUFFIX` with "" goes through all of them.
        e = unsafe { (a.av_dict_get)(d, empty.as_ptr(), e, AV_DICT_IGNORE_SUFFIX as c_int) };
        if e.is_null() {
            return out;
        }
        // SAFETY: a live entry of the dictionary.
        let (k, v) = unsafe { ((*e).key, (*e).value) };
        out.push((text(k).unwrap_or_default(), text(v).unwrap_or_default()));
    }
}

fn entry(d: *const AVDictionary, key: &str) -> Option<String> {
    entries(d)
        .into_iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
}

/// Which kind of stream.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Media {
    Video,
    Audio,
    Subtitle,
    Other,
}

/// What a film's container says of a stream.
#[derive(Clone, Debug, Default)]
pub struct StreamInfo {
    pub index: usize,
    pub media: Option<Media>,
    /// FFmpeg's name of the codec ("h264"), and the long one.
    pub codec: String,
    pub codec_long: String,
    pub profile: Option<String>,
    pub bit_rate: i64,
    pub language: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub hearing_impaired: bool,
    /// The cover of a song, not a film.
    pub picture: bool,
    pub time_base: (i32, i32),
    /// Seconds, when known.
    pub duration: Option<f64>,
    // Pictures.
    pub width: u32,
    pub height: u32,
    /// The shape of a pixel.
    pub sar: Option<(i32, i32)>,
    pub fps: Option<f64>,
    pub pixel_format: String,
    pub bit_depth: u32,
    pub range: String,
    pub primaries: String,
    pub transfer: String,
    pub matrix: String,
    pub interlaced: bool,
    /// Degrees the picture is to be turned, clockwise.
    pub rotation: f64,
    // Sound.
    pub sample_rate: u32,
    pub channels: u32,
    pub layout: String,
    pub sample_format: String,
    /// All tags of the stream.
    pub tags: Vec<(String, String)>,
}

impl StreamInfo {
    pub fn name(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(t) = &self.title {
            parts.push(t.clone());
        }
        if let Some(l) = &self.language
            && l != "und"
        {
            parts.push(language_name(l));
        }
        if parts.is_empty() {
            parts.push(format!("Track {}", self.index + 1));
        }
        parts.join(" - ")
    }
}

/// A few languages by name; others as their code.
pub fn language_name(code: &str) -> String {
    let n = match code.to_ascii_lowercase().as_str() {
        "eng" | "en" => "English",
        "ger" | "deu" | "de" => "German",
        "fre" | "fra" | "fr" => "French",
        "spa" | "es" => "Spanish",
        "ita" | "it" => "Italian",
        "jpn" | "ja" => "Japanese",
        "chi" | "zho" | "zh" => "Chinese",
        "kor" | "ko" => "Korean",
        "rus" | "ru" => "Russian",
        "por" | "pt" => "Portuguese",
        "dut" | "nld" | "nl" => "Dutch",
        "swe" | "sv" => "Swedish",
        "nor" | "no" => "Norwegian",
        "dan" | "da" => "Danish",
        "fin" | "fi" => "Finnish",
        "pol" | "pl" => "Polish",
        "cze" | "ces" | "cs" => "Czech",
        "hun" | "hu" => "Hungarian",
        "tur" | "tr" => "Turkish",
        "gre" | "ell" | "el" => "Greek",
        "ara" | "ar" => "Arabic",
        "heb" | "he" => "Hebrew",
        "hin" | "hi" => "Hindi",
        "tha" | "th" => "Thai",
        "ukr" | "uk" => "Ukrainian",
        _ => return code.to_string(),
    };
    n.to_string()
}

/// How a seek lands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seek {
    /// On the key frame at or before the time: what is decoded from there reaches it.
    Before,
    /// On the nearest key frame, before or after: fast, for dragging.
    Nearest,
}

/// A film, opened: its container (`AVFormatContext`).
pub struct Input {
    ctx: *mut AVFormatContext,
    /// Asked to stop waiting (a network stream): the callback reads it.
    stop: Arc<AtomicBool>,
}

// SAFETY: the context is used by one thread at a time (`&mut self`); FFmpeg's demuxers keep
// no state tied to a thread.
unsafe impl Send for Input {}

unsafe extern "C" fn interrupted(opaque: *mut c_void) -> c_int {
    // SAFETY: the opaque pointer is the `AtomicBool` of the `Arc` the input keeps.
    let stop = unsafe { &*(opaque as *const AtomicBool) };
    c_int::from(stop.load(Ordering::Relaxed))
}

impl Input {
    /// Opens a file or a URL; `stop` ends waiting for the network when it is set.
    pub fn open(url: &str, stop: Arc<AtomicBool>) -> Result<Self> {
        let a = api()?;
        let network = url.contains("://") && !url.starts_with("file:");
        // SAFETY: the context is FFmpeg's until it is opened; the callback's pointer is the
        // `Arc` that the input keeps as long as the context; the options are freed here.
        unsafe {
            let mut ctx = (a.avformat_alloc_context)();
            if ctx.is_null() {
                return Err(Error::new("out of memory"));
            }
            (*ctx).interrupt_callback = AVIOInterruptCB {
                callback: Some(interrupted),
                opaque: Arc::as_ptr(&stop) as *mut c_void,
            };
            let mut opts: *mut AVDictionary = core::ptr::null_mut();
            if network {
                for (k, v) in [
                    ("rw_timeout", "15000000"),
                    ("reconnect", "1"),
                    ("reconnect_streamed", "1"),
                ] {
                    (a.av_dict_set)(&mut opts, c(k).as_ptr(), c(v).as_ptr(), 0);
                }
            }
            let path = c(url);
            let r = (a.avformat_open_input)(&mut ctx, path.as_ptr(), core::ptr::null(), &mut opts);
            (a.av_dict_free)(&mut opts);
            check(r)?;
            let input = Self { ctx, stop };
            check((a.avformat_find_stream_info)(ctx, core::ptr::null_mut()))?;
            Ok(input)
        }
    }

    /// Lets waiting for the network end (also from another thread, through the `Arc`).
    pub fn stopper(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    fn streams_raw(&self) -> &[*mut AVStream] {
        // SAFETY: an open context's array of `nb_streams` streams, alive as long as it is.
        unsafe {
            let c = &*self.ctx;
            if c.streams.is_null() {
                return &[];
            }
            core::slice::from_raw_parts(c.streams, c.nb_streams as usize)
        }
    }

    pub(crate) fn stream_raw(&self, i: usize) -> Option<*mut AVStream> {
        self.streams_raw().get(i).copied()
    }

    /// The container's name ("matroska,webm") and long name.
    pub fn format(&self) -> (String, String) {
        // SAFETY: an open input's format, whose names are static.
        unsafe {
            let f = (*self.ctx).iformat;
            if f.is_null() {
                return Default::default();
            }
            (
                text((*f).name).unwrap_or_default(),
                text((*f).long_name).unwrap_or_default(),
            )
        }
    }

    /// Seconds, when known.
    pub fn duration(&self) -> Option<f64> {
        // SAFETY: an open context.
        let d = unsafe { (*self.ctx).duration };
        (d > 0 && d != NO_TIME).then(|| d as f64 / TIME_BASE)
    }

    /// When the first frame is, in the streams' times (seconds).
    pub fn start(&self) -> f64 {
        // SAFETY: an open context.
        let s = unsafe { (*self.ctx).start_time };
        if s == NO_TIME {
            0.0
        } else {
            s as f64 / TIME_BASE
        }
    }

    pub fn bit_rate(&self) -> i64 {
        // SAFETY: an open context.
        unsafe { (*self.ctx).bit_rate }
    }

    /// The container's tags (title, artist, ...).
    pub fn tags(&self) -> Vec<(String, String)> {
        // SAFETY: an open context's dictionary.
        entries(unsafe { (*self.ctx).metadata })
    }

    /// Chapters: where each begins (seconds) and its title.
    pub fn chapters(&self) -> Vec<(f64, String)> {
        // SAFETY: an open context's array of `nb_chapters` chapters.
        unsafe {
            let c = &*self.ctx;
            if c.chapters.is_null() {
                return Vec::new();
            }
            core::slice::from_raw_parts(c.chapters, c.nb_chapters as usize)
                .iter()
                .map(|&ch| {
                    let ch = &*ch;
                    let at = ch.start as f64 * seconds(ch.time_base);
                    let name = entry(ch.metadata, "title").unwrap_or_default();
                    (at - self.start(), name)
                })
                .collect()
        }
    }

    pub fn streams(&self) -> Vec<StreamInfo> {
        (0..self.streams_raw().len())
            .filter_map(|i| self.stream(i))
            .collect()
    }

    pub fn stream(&self, i: usize) -> Option<StreamInfo> {
        let s = self.stream_raw(i)?;
        let a = api().ok()?;
        // SAFETY: a live stream of the context and its parameters; the strings FFmpeg returns
        // for names are static.
        unsafe {
            let s = &*s;
            let p = &*s.codecpar;
            let media = match p.codec_type {
                AVMEDIA_TYPE_VIDEO => Some(Media::Video),
                AVMEDIA_TYPE_AUDIO => Some(Media::Audio),
                AVMEDIA_TYPE_SUBTITLE => Some(Media::Subtitle),
                _ => Some(Media::Other),
            };
            let desc = (a.avcodec_descriptor_get)(p.codec_id);
            let codec_long = if desc.is_null() {
                String::new()
            } else {
                text((*desc).long_name).unwrap_or_default()
            };
            let profile = text((a.avcodec_profile_name)(p.codec_id, p.profile));
            let tags = entries(s.metadata);
            let tag = |k: &str| {
                tags.iter()
                    .find(|(t, _)| t.eq_ignore_ascii_case(k))
                    .map(|(_, v)| v.clone())
            };
            let disp = s.disposition as u32;
            let mut info = StreamInfo {
                index: i,
                media,
                codec: text((a.avcodec_get_name)(p.codec_id)).unwrap_or_default(),
                codec_long,
                profile,
                bit_rate: p.bit_rate,
                language: tag("language"),
                title: tag("title"),
                default: disp & AV_DISPOSITION_DEFAULT != 0,
                forced: disp & AV_DISPOSITION_FORCED != 0,
                hearing_impaired: disp & AV_DISPOSITION_HEARING_IMPAIRED != 0,
                picture: disp & AV_DISPOSITION_ATTACHED_PIC != 0,
                time_base: (s.time_base.num, s.time_base.den),
                duration: (s.duration > 0 && s.duration != NO_TIME)
                    .then(|| s.duration as f64 * seconds(s.time_base)),
                tags: tags.clone(),
                ..Default::default()
            };
            if media == Some(Media::Video) {
                info.width = p.width.max(0) as u32;
                info.height = p.height.max(0) as u32;
                info.sar = ratio(s.sample_aspect_ratio).or(ratio(p.sample_aspect_ratio));
                let fps = (a.av_guess_frame_rate)(
                    self.ctx,
                    s as *const _ as *mut _,
                    core::ptr::null_mut(),
                );
                info.fps = ratio(fps).map(|(n, d)| f64::from(n) / f64::from(d));
                info.pixel_format = text((a.av_get_pix_fmt_name)(p.format)).unwrap_or_default();
                let d = (a.av_pix_fmt_desc_get)(p.format);
                info.bit_depth = if d.is_null() {
                    p.bits_per_raw_sample.max(8) as u32
                } else {
                    (*d).comp[0].depth.max(1) as u32
                };
                info.range = text((a.av_color_range_name)(p.color_range)).unwrap_or_default();
                info.primaries =
                    text((a.av_color_primaries_name)(p.color_primaries)).unwrap_or_default();
                info.transfer = text((a.av_color_transfer_name)(p.color_trc)).unwrap_or_default();
                info.matrix = text((a.av_color_space_name)(p.color_space)).unwrap_or_default();
                info.interlaced = !matches!(p.field_order, AV_FIELD_UNKNOWN | AV_FIELD_PROGRESSIVE);
                let m = (a.av_packet_side_data_get)(
                    p.coded_side_data,
                    p.nb_coded_side_data,
                    AV_PKT_DATA_DISPLAYMATRIX,
                );
                if !m.is_null() && (*m).size >= 36 {
                    let r = (a.av_display_rotation_get)((*m).data as *const i32);
                    // FFmpeg's angle is counterclockwise.
                    if r.is_finite() {
                        info.rotation = (-r).rem_euclid(360.0);
                    }
                }
            }
            if media == Some(Media::Audio) {
                info.sample_rate = p.sample_rate.max(0) as u32;
                info.channels = p.ch_layout.nb_channels.max(0) as u32;
                let mut buf = [0 as c_char; 64];
                if (a.av_channel_layout_describe)(&p.ch_layout, buf.as_mut_ptr(), buf.len()) > 0 {
                    info.layout = text(buf.as_ptr()).unwrap_or_default();
                }
                info.sample_format = text((a.av_get_sample_fmt_name)(p.format)).unwrap_or_default();
            }
            Some(info)
        }
    }

    /// What a seek lands on is decoded from there: `at` is seconds from the start.
    pub fn seek(&mut self, at: f64, how: Seek) -> Result<()> {
        let a = api()?;
        let t = ((at + self.start()) * TIME_BASE) as i64;
        let (min, max) = match how {
            Seek::Before => (i64::MIN, t),
            Seek::Nearest => (i64::MIN, i64::MAX),
        };
        // SAFETY: an open context; times in AV_TIME_BASE as stream index -1 asks for.
        let r = unsafe { (a.avformat_seek_file)(self.ctx, -1, min, t, max, 0) };
        if r < 0 && how == Seek::Before {
            // Some files have no index before that: any key frame.
            // SAFETY: as above.
            check(unsafe { (a.avformat_seek_file)(self.ctx, -1, i64::MIN, t, i64::MAX, 0) })?;
            return Ok(());
        }
        check(r).map(|_| ())
    }

    /// Reads streams other than `keep` no more (they are skipped without being read whole
    /// where the container allows).
    pub fn keep_only(&mut self, keep: &[usize]) {
        for (i, &s) in self.streams_raw().iter().enumerate() {
            // SAFETY: a live stream; `discard` is read by the demuxer on this thread.
            unsafe {
                (*s).discard = if keep.contains(&i) {
                    AVDISCARD_DEFAULT
                } else {
                    AVDISCARD_ALL
                };
            }
        }
    }

    /// The next packet; none at the end.
    pub fn read(&mut self) -> Result<Option<Packet>> {
        let a = api()?;
        let p = Packet::new()?;
        // SAFETY: an open context and an empty packet of our own.
        let r = unsafe { (a.av_read_frame)(self.ctx, p.0) };
        match r {
            EOF => Ok(None),
            r => check(r).map(|_| Some(p)),
        }
    }

    /// The time base of a stream, as a number of seconds.
    pub fn time_base(&self, i: usize) -> f64 {
        // SAFETY: a live stream.
        self.stream_raw(i)
            .map_or(0.0, |s| seconds(unsafe { (*s).time_base }))
    }

    /// A song's cover, as a file's bytes.
    pub fn cover(&self) -> Option<Vec<u8>> {
        self.streams_raw().iter().find_map(|&s| {
            // SAFETY: a live stream and its picture packet, whose bytes it owns.
            unsafe {
                let s = &*s;
                let pic = &s.attached_pic;
                (s.disposition as u32 & AV_DISPOSITION_ATTACHED_PIC != 0
                    && !pic.data.is_null()
                    && pic.size > 0)
                    .then(|| core::slice::from_raw_parts(pic.data, pic.size as usize).to_vec())
            }
        })
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        if let Ok(a) = api() {
            // SAFETY: our own open context, closed once.
            unsafe { (a.avformat_close_input)(&mut self.ctx) };
        }
    }
}

/// A packet of a stream, as the container gives it.
pub struct Packet(*mut AVPacket);

// SAFETY: a packet's data is reference counted with atomics; one owner.
unsafe impl Send for Packet {}

impl Packet {
    fn new() -> Result<Self> {
        let a = api()?;
        // SAFETY: allocation only.
        let p = unsafe { (a.av_packet_alloc)() };
        if p.is_null() {
            return Err(Error::new("out of memory"));
        }
        Ok(Self(p))
    }

    fn get(&self) -> &AVPacket {
        // SAFETY: our own live packet.
        unsafe { &*self.0 }
    }

    pub fn stream(&self) -> usize {
        self.get().stream_index.max(0) as usize
    }

    /// When it is to be presented, in its stream's time base.
    pub fn pts(&self) -> Option<i64> {
        let p = self.get();
        [p.pts, p.dts].into_iter().find(|t| *t != NO_TIME)
    }

    pub fn duration(&self) -> i64 {
        self.get().duration
    }

    pub fn key(&self) -> bool {
        self.get().flags as u32 & AV_PKT_FLAG_KEY != 0
    }

    pub fn size(&self) -> usize {
        self.get().size.max(0) as usize
    }

    pub(crate) fn raw(&self) -> *mut AVPacket {
        self.0
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        if let Ok(a) = api() {
            // SAFETY: our own packet, freed once.
            unsafe { (a.av_packet_free)(&mut self.0) };
        }
    }
}

/// How a picture's numbers are to be read as colors.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Colors {
    /// `AVColorSpace` (the matrix), `AVColorPrimaries`, `AVColorTransferCharacteristic`.
    pub matrix: i32,
    pub primaries: i32,
    pub transfer: i32,
    /// From 0 to 255 rather than 16 to 235.
    pub full: bool,
}

/// What an HDR picture was mastered for.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Hdr {
    /// The mastering display's brightest, in nits.
    pub mastering_peak: Option<f32>,
    /// The brightest pixel of the film (MaxCLL).
    pub max_cll: Option<f32>,
}

/// The matrices, primaries and transfers the presenter tells apart.
pub mod color {
    pub use super::sys::{
        AVCOL_PRI_BT709, AVCOL_PRI_BT2020, AVCOL_SPC_BT470BG, AVCOL_SPC_BT709, AVCOL_SPC_BT2020_CL,
        AVCOL_SPC_BT2020_NCL, AVCOL_SPC_FCC, AVCOL_SPC_SMPTE170M, AVCOL_SPC_SMPTE240M,
        AVCOL_SPC_UNSPECIFIED, AVCOL_TRC_ARIB_STD_B67, AVCOL_TRC_SMPTE2084,
    };
}

/// A decoded picture or piece of sound (`AVFrame`).
pub struct Frame(pub(crate) *mut AVFrame);

// SAFETY: a frame's buffers are reference counted with atomics; one owner. A frame of the
// graphics card names a texture of a device that is safe to use from any thread.
unsafe impl Send for Frame {}

impl Frame {
    pub fn new() -> Result<Self> {
        let a = api()?;
        // SAFETY: allocation only.
        let f = unsafe { (a.av_frame_alloc)() };
        if f.is_null() {
            return Err(Error::new("out of memory"));
        }
        Ok(Self(f))
    }

    pub(crate) fn get(&self) -> &AVFrame {
        // SAFETY: our own live frame.
        unsafe { &*self.0 }
    }

    pub fn width(&self) -> u32 {
        self.get().width.max(0) as u32
    }

    pub fn height(&self) -> u32 {
        self.get().height.max(0) as u32
    }

    /// `AVPixelFormat` or `AVSampleFormat`.
    pub fn format(&self) -> i32 {
        self.get().format
    }

    /// A texture of the graphics card's.
    pub fn on_gpu(&self) -> bool {
        self.get().format == AV_PIX_FMT_D3D11
    }

    /// When it is to be shown or heard, in its stream's time base.
    pub fn pts(&self) -> Option<i64> {
        let f = self.get();
        [f.best_effort_timestamp, f.pts]
            .into_iter()
            .find(|t| *t != NO_TIME)
    }

    pub fn set_pts(&mut self, pts: i64) {
        // SAFETY: our own frame.
        unsafe { (*self.0).pts = pts };
    }

    pub fn duration(&self) -> i64 {
        self.get().duration
    }

    pub fn samples(&self) -> usize {
        self.get().nb_samples.max(0) as usize
    }

    pub fn sample_rate(&self) -> u32 {
        self.get().sample_rate.max(0) as u32
    }

    pub fn channels(&self) -> u32 {
        self.get().ch_layout.nb_channels.max(0) as u32
    }

    pub fn interlaced(&self) -> bool {
        self.get().flags as u32 & AV_FRAME_FLAG_INTERLACED != 0
    }

    /// The shape of a pixel, when it is not square.
    pub fn sar(&self) -> Option<(i32, i32)> {
        ratio(self.get().sample_aspect_ratio)
    }

    pub fn colors(&self) -> Colors {
        let f = self.get();
        Colors {
            matrix: f.colorspace,
            primaries: f.color_primaries,
            transfer: f.color_trc,
            full: f.color_range == AVCOL_RANGE_JPEG,
        }
    }

    pub fn hdr(&self) -> Hdr {
        let mut h = Hdr::default();
        let Ok(a) = api() else { return h };
        // SAFETY: the frame's side data, of the sizes FFmpeg made it with.
        unsafe {
            let m = (a.av_frame_get_side_data)(self.0, AV_FRAME_DATA_MASTERING_DISPLAY_METADATA);
            if !m.is_null() && (*m).size >= core::mem::size_of::<AVMasteringDisplayMetadata>() {
                let d = &*((*m).data as *const AVMasteringDisplayMetadata);
                if d.has_luminance != 0 {
                    h.mastering_peak = Some(seconds(d.max_luminance) as f32);
                }
            }
            let l = (a.av_frame_get_side_data)(self.0, AV_FRAME_DATA_CONTENT_LIGHT_LEVEL);
            if !l.is_null() && (*l).size >= core::mem::size_of::<AVContentLightMetadata>() {
                let d = &*((*l).data as *const AVContentLightMetadata);
                if d.MaxCLL > 0 {
                    h.max_cll = Some(d.MaxCLL as f32);
                }
            }
        }
        h
    }

    /// The picture in the processor's memory, as a frame of its own (for one taken off the
    /// graphics card).
    pub fn to_memory(&self) -> Result<Frame> {
        let a = api()?;
        if !self.on_gpu() {
            return self.clone_ref();
        }
        let out = Frame::new()?;
        // SAFETY: two live frames; FFmpeg chooses the format and allocates the copy.
        check(unsafe { (a.av_hwframe_transfer_data)(out.0, self.0, 0) })?;
        // SAFETY: as above.
        unsafe {
            (*out.0).pts = (*self.0).pts;
            (*out.0).best_effort_timestamp = (*self.0).best_effort_timestamp;
            (*out.0).colorspace = (*self.0).colorspace;
            (*out.0).color_range = (*self.0).color_range;
            (*out.0).color_trc = (*self.0).color_trc;
            (*out.0).color_primaries = (*self.0).color_primaries;
            (*out.0).sample_aspect_ratio = (*self.0).sample_aspect_ratio;
        }
        Ok(out)
    }

    /// Another reference to the same buffers.
    pub fn clone_ref(&self) -> Result<Frame> {
        let a = api()?;
        // SAFETY: a live frame; the clone is ours.
        let f = unsafe { (a.av_frame_clone)(self.0) };
        if f.is_null() {
            return Err(Error::new("out of memory"));
        }
        Ok(Frame(f))
    }

    pub fn clear(&mut self) {
        if let Ok(a) = api() {
            // SAFETY: our own frame.
            unsafe { (a.av_frame_unref)(self.0) };
        }
    }

    /// The pixel format's description: (bits per component, chroma shift across, down, planes,
    /// flags), for pictures in memory.
    pub(crate) fn layout(&self) -> Option<PixelLayout> {
        let a = api().ok()?;
        // SAFETY: FFmpeg's static description of a format.
        unsafe {
            let d = (a.av_pix_fmt_desc_get)(self.format());
            if d.is_null() {
                return None;
            }
            let d = &*d;
            let planes = (0..d.nb_components as usize)
                .map(|i| d.comp[i].plane)
                .max()
                .unwrap_or(0) as u32
                + 1;
            Some(PixelLayout {
                depth: d.comp[0].depth.max(1) as u32,
                shift: d.comp[0].shift.max(0) as u32,
                step: d.comp[0].step.max(1) as u32,
                chroma_w: u32::from(d.log2_chroma_w),
                chroma_h: u32::from(d.log2_chroma_h),
                components: u32::from(d.nb_components),
                planes,
                flags: d.flags,
            })
        }
    }

    /// Cr comes before Cb (NV21).
    pub(crate) fn chroma_swapped(&self) -> bool {
        let Ok(a) = api() else { return false };
        // SAFETY: FFmpeg's static description of a format.
        unsafe {
            let d = (a.av_pix_fmt_desc_get)(self.format());
            !d.is_null() && (*d).comp[1].offset > (*d).comp[2].offset
        }
    }

    pub fn pixel_format_name(&self) -> String {
        api()
            .ok()
            // SAFETY: a static name, or none.
            .and_then(|a| text(unsafe { (a.av_get_pix_fmt_name)(self.format()) }))
            .unwrap_or_default()
    }

    /// One plane's rows: its bytes, `rows` long, `pitch` apart.
    pub(crate) fn plane(&self, i: usize, rows: usize) -> Option<(&[u8], usize)> {
        let f = self.get();
        let p = *f.data.get(i)?;
        let pitch = *f.linesize.get(i)?;
        if p.is_null() || pitch <= 0 || rows == 0 {
            return None;
        }
        let len = pitch as usize * (rows - 1) + pitch as usize;
        // SAFETY: a frame in memory has `rows` rows of `linesize` bytes in this plane.
        Some((
            unsafe { core::slice::from_raw_parts(p, len) },
            pitch as usize,
        ))
    }
}

/// How a pixel format lays its numbers out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PixelLayout {
    pub depth: u32,
    pub shift: u32,
    pub step: u32,
    pub chroma_w: u32,
    pub chroma_h: u32,
    pub components: u32,
    pub planes: u32,
    pub flags: u64,
}

impl Drop for Frame {
    fn drop(&mut self) {
        if let Ok(a) = api() {
            // SAFETY: our own frame, freed once.
            unsafe { (a.av_frame_free)(&mut self.0) };
        }
    }
}

/// FFmpeg's versions and license, for "About".
pub fn about() -> Result<String> {
    let a = api()?;
    let v = |n: u32| format!("{}.{}.{}", n >> 16, (n >> 8) & 0xFF, n & 0xFF);
    // SAFETY: plain calls; the license is a static string.
    unsafe {
        Ok(format!(
            "avcodec {}, avformat {}, avutil {}, avfilter {}, swresample {}, swscale {}; {}",
            v((a.avcodec_version)()),
            v((a.avformat_version)()),
            v((a.avutil_version)()),
            v((a.avfilter_version)()),
            v((a.swresample_version)()),
            v((a.swscale_version)()),
            text((a.avcodec_license)()).unwrap_or_default()
        ))
    }
}

#[cfg(test)]
mod tests;
