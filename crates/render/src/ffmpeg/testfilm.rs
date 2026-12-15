//! Small films for checks, made by FFmpeg's own encoders: frame `i` is gray of the level
//! `16 + 4 * i` (so a check can tell which one it got), the sound a quiet tone, and the
//! subtitles plain text. Never shown and never heard.

use core::ffi::c_int;
use std::path::Path;

use super::*;

/// What is in a film made by [`write_test_film`].
#[derive(Clone, Debug)]
pub struct TestFilm {
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub fps: u32,
    /// "matroska" or "mp4".
    pub container: &'static str,
    /// "ffv1" or "mpeg4".
    pub video: &'static str,
    /// "flac" or "pcm_s16le".
    pub audio: Option<&'static str>,
    /// Text subtitles (SubRip): from, to (seconds) and the words.
    pub subtitles: Vec<(f64, f64, String)>,
}

impl Default for TestFilm {
    fn default() -> Self {
        Self {
            width: 64,
            height: 48,
            frames: 25,
            fps: 25,
            container: "matroska",
            video: "ffv1",
            audio: Some("pcm_s16le"),
            subtitles: Vec::new(),
        }
    }
}

/// The gray level of frame `i` of a test film.
pub fn test_level(i: u32) -> u8 {
    (16 + 4 * i).min(235) as u8
}

struct Out {
    oc: *mut AVFormatContext,
    encoders: Vec<*mut AVCodecContext>,
    opened: bool,
}

impl Drop for Out {
    fn drop(&mut self) {
        let Ok(a) = api() else { return };
        // SAFETY: our own contexts, freed once; the file is closed if it was opened.
        unsafe {
            for e in &mut self.encoders {
                (a.avcodec_free_context)(e);
            }
            if self.opened {
                (a.avio_closep)(&mut (*self.oc).pb);
            }
            (a.avformat_free_context)(self.oc);
        }
    }
}

fn encoder(a: &Api, name: &str) -> Result<*const AVCodec> {
    let id = match name {
        "ffv1" => AV_CODEC_ID_FFV1,
        "mpeg4" => AV_CODEC_ID_MPEG4,
        "flac" => AV_CODEC_ID_FLAC,
        "pcm_s16le" => AV_CODEC_ID_PCM_S16LE,
        _ => return Err(Error::new(format!("no encoder {name}"))),
    };
    // SAFETY: a lookup in FFmpeg's static list.
    let codec = unsafe { (a.avcodec_find_encoder)(id) };
    if codec.is_null() {
        return Err(Error::new(format!("no encoder {name}")));
    }
    Ok(codec)
}

/// Sends a frame (or the end) and writes what comes out.
///
/// # Safety
/// Open contexts of one output; the stream is the encoder's.
unsafe fn encode(
    a: &Api,
    oc: *mut AVFormatContext,
    enc: *mut AVCodecContext,
    stream: c_int,
    frame: *const AVFrame,
) -> Result<()> {
    // SAFETY: as the caller promises; the packet is ours and freed here.
    unsafe {
        check((a.avcodec_send_frame)(enc, frame))?;
        let mut p = (a.av_packet_alloc)();
        loop {
            let r = (a.avcodec_receive_packet)(enc, p);
            if r == EAGAIN || r == EOF {
                break;
            }
            if let Err(e) = check(r) {
                (a.av_packet_free)(&mut p);
                return Err(e);
            }
            let s = *(*oc).streams.add(stream as usize);
            (a.av_packet_rescale_ts)(p, (*enc).time_base, (*s).time_base);
            (*p).stream_index = stream;
            let w = (a.av_interleaved_write_frame)(oc, p);
            if let Err(e) = check(w) {
                (a.av_packet_free)(&mut p);
                return Err(e);
            }
        }
        (a.av_packet_free)(&mut p);
        Ok(())
    }
}

/// Writes a film to `path`.
pub fn write_test_film(path: &Path, t: &TestFilm) -> Result<()> {
    let a = api()?;
    let name = c(&path.to_string_lossy());
    let fmt = c(t.container);
    // SAFETY: every context is owned by `out` and freed on its drop; frames and packets are
    // freed where they are made; sizes and formats are those the encoders were opened with.
    unsafe {
        let mut oc: *mut AVFormatContext = core::ptr::null_mut();
        check((a.avformat_alloc_output_context2)(
            &mut oc,
            core::ptr::null(),
            fmt.as_ptr(),
            name.as_ptr(),
        ))?;
        let mut out = Out {
            oc,
            encoders: Vec::new(),
            opened: false,
        };
        let global = (*(*oc).oformat).flags as u32 & AVFMT_GLOBALHEADER != 0;

        // Pictures.
        let vcodec = encoder(a, t.video)?;
        let vs = (a.avformat_new_stream)(oc, core::ptr::null());
        let venc = (a.avcodec_alloc_context3)(vcodec);
        out.encoders.push(venc);
        (*venc).width = t.width as c_int;
        (*venc).height = t.height as c_int;
        (*venc).pix_fmt = AV_PIX_FMT_YUV420P;
        (*venc).time_base = AVRational {
            num: 1,
            den: t.fps as c_int,
        };
        (*venc).framerate = AVRational {
            num: t.fps as c_int,
            den: 1,
        };
        (*venc).gop_size = 10;
        (*venc).max_b_frames = 0;
        (*venc).bit_rate = 400_000;
        if global {
            (*venc).flags |= AV_CODEC_FLAG_GLOBAL_HEADER as c_int;
        }
        check((a.avcodec_open2)(venc, vcodec, core::ptr::null_mut()))?;
        check((a.avcodec_parameters_from_context)((*vs).codecpar, venc))?;
        (*vs).time_base = (*venc).time_base;

        // Sound.
        let mut aenc: *mut AVCodecContext = core::ptr::null_mut();
        let mut frame_size = 1024;
        if let Some(name) = t.audio {
            let acodec = encoder(a, name)?;
            let s = (a.avformat_new_stream)(oc, core::ptr::null());
            aenc = (a.avcodec_alloc_context3)(acodec);
            out.encoders.push(aenc);
            (*aenc).sample_fmt = AV_SAMPLE_FMT_S16;
            (*aenc).sample_rate = 48_000;
            (a.av_channel_layout_default)(&mut (*aenc).ch_layout, 2);
            (*aenc).time_base = AVRational {
                num: 1,
                den: 48_000,
            };
            if global {
                (*aenc).flags |= AV_CODEC_FLAG_GLOBAL_HEADER as c_int;
            }
            check((a.avcodec_open2)(aenc, acodec, core::ptr::null_mut()))?;
            check((a.avcodec_parameters_from_context)((*s).codecpar, aenc))?;
            (*s).time_base = (*aenc).time_base;
            if (*aenc).frame_size > 0 {
                frame_size = (*aenc).frame_size;
            }
        }

        // Subtitles, written as they are.
        let mut subs = -1;
        if !t.subtitles.is_empty() {
            let s = (a.avformat_new_stream)(oc, core::ptr::null());
            (*(*s).codecpar).codec_type = AVMEDIA_TYPE_SUBTITLE;
            (*(*s).codecpar).codec_id = AV_CODEC_ID_SUBRIP;
            (*s).time_base = AVRational { num: 1, den: 1000 };
            subs = (*s).index;
        }

        if (*(*oc).oformat).flags as u32 & AVFMT_NOFILE == 0 {
            check((a.avio_open)(
                &mut (*oc).pb,
                name.as_ptr(),
                AVIO_FLAG_WRITE as c_int,
            ))?;
            out.opened = true;
        }
        check((a.avformat_write_header)(oc, core::ptr::null_mut()))?;

        let mut vf = Frame::new()?;
        let mut af = Frame::new()?;
        let mut samples_out: i64 = 0;
        let mut written = 0;
        for i in 0..t.frames {
            // The subtitles that begin by now, in their place among the packets.
            while let Some((from, to, words)) = t.subtitles.get(written)
                && *from <= f64::from(i) / f64::from(t.fps)
            {
                written += 1;
                subtitle(a, oc, subs, *from, *to, words)?;
            }
            let f = vf.0;
            (a.av_frame_unref)(f);
            (*f).width = t.width as c_int;
            (*f).height = t.height as c_int;
            (*f).format = AV_PIX_FMT_YUV420P;
            check((a.av_frame_get_buffer)(f, 0))?;
            for (plane, value, rows) in [
                (0, test_level(i), t.height),
                (1, 128, t.height.div_ceil(2)),
                (2, 128, t.height.div_ceil(2)),
            ] {
                let pitch = (*f).linesize[plane] as usize;
                core::ptr::write_bytes((*f).data[plane], value, pitch * rows as usize);
            }
            (*f).pts = i64::from(i);
            encode(a, oc, venc, (*vs).index, f)?;
            // The sound up to the end of this picture.
            if !aenc.is_null() {
                let until = (i64::from(i) + 1) * 48_000 / i64::from(t.fps);
                while samples_out + i64::from(frame_size) <= until {
                    let g = af.0;
                    (a.av_frame_unref)(g);
                    (*g).nb_samples = frame_size;
                    (*g).format = AV_SAMPLE_FMT_S16;
                    (*g).sample_rate = 48_000;
                    (a.av_channel_layout_default)(&mut (*g).ch_layout, 2);
                    check((a.av_frame_get_buffer)(g, 0))?;
                    let d = (*g).data[0].cast::<i16>();
                    for k in 0..frame_size as usize {
                        let s = samples_out as f64 + k as f64;
                        let v = (s * 440.0 * core::f64::consts::TAU / 48_000.0).sin() * 3000.0;
                        *d.add(k * 2) = v as i16;
                        *d.add(k * 2 + 1) = v as i16;
                    }
                    (*g).pts = samples_out;
                    samples_out += i64::from(frame_size);
                    encode(a, oc, aenc, 1, g)?;
                }
            }
        }
        encode(a, oc, venc, (*vs).index, core::ptr::null())?;
        if !aenc.is_null() {
            encode(a, oc, aenc, 1, core::ptr::null())?;
        }
        vf.clear();
        af.clear();
        for (from, to, words) in &t.subtitles[written..] {
            subtitle(a, oc, subs, *from, *to, words)?;
        }
        check((a.av_write_trailer)(oc))?;
        Ok(())
    }
}

/// Writes a SubRip packet as it is.
///
/// # Safety
/// An output whose header is written, with a subtitle stream `stream`.
unsafe fn subtitle(
    a: &Api,
    oc: *mut AVFormatContext,
    stream: c_int,
    from: f64,
    to: f64,
    words: &str,
) -> Result<()> {
    // SAFETY: as the caller promises; the packet is ours and points at `bytes` only while
    // it is written (the muxer copies what is not reference counted).
    unsafe {
        let mut p = (a.av_packet_alloc)();
        let mut bytes = words.as_bytes().to_vec();
        (*p).data = bytes.as_mut_ptr();
        (*p).size = bytes.len() as c_int;
        (*p).pts = (from * 1000.0) as i64;
        (*p).dts = (*p).pts;
        (*p).duration = ((to - from) * 1000.0) as i64;
        (*p).stream_index = stream;
        (*p).flags = AV_PKT_FLAG_KEY as c_int;
        let r = (a.av_interleaved_write_frame)(oc, p);
        (*p).data = core::ptr::null_mut();
        (*p).size = 0;
        (a.av_packet_free)(&mut p);
        check(r).map(|_| ())
    }
}
