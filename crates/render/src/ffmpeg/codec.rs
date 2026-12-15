//! Decoders: pictures (on the graphics card through Direct3D 11 where it can, else on the
//! processor's threads), sound, and subtitles (text, or pictures such as Blu-ray's).
//!
//! - <https://ffmpeg.org/doxygen/trunk/group__lavc__decoding.html>
//! - <https://ffmpeg.org/doxygen/trunk/group__lavc__hwaccel.html>

use core::ffi::c_int;

use super::*;

/// Where pictures are decoded.
pub enum Accel<'a> {
    /// On the processor: frame threads (0: as many as it has).
    Software { threads: u32 },
    /// On the graphics card, if it can decode this; [`Decoder::on_gpu`] says.
    Hardware(&'a HwDevice),
}

/// What [`Decoder::receive`] got.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Got {
    Frame,
    /// It needs more packets.
    More,
    /// Everything was given out after the last packet (`None`) was sent.
    End,
}

/// A codec at work (`AVCodecContext`).
pub struct Decoder {
    ctx: *mut AVCodecContext,
    /// Decodes on the graphics card.
    pub on_gpu: bool,
    /// The decoder's name ("hevc", "libdav1d").
    pub name: String,
}

// SAFETY: a codec context is used by one thread at a time (`&mut self`); its own threads are
// FFmpeg's.
unsafe impl Send for Decoder {}

/// Whether the graphics card's decoding through Direct3D 11 is offered for a codec.
fn offers_d3d11(a: &Api, codec: *const AVCodec) -> bool {
    for i in 0.. {
        // SAFETY: a static codec; the configurations end with none.
        let h = unsafe { (a.avcodec_get_hw_config)(codec, i) };
        if h.is_null() {
            return false;
        }
        // SAFETY: a static configuration.
        let h = unsafe { &*h };
        if h.device_type == AV_HWDEVICE_TYPE_D3D11VA
            && h.methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as c_int != 0
        {
            return true;
        }
    }
    false
}

impl Decoder {
    /// A decoder for a stream of an input.
    pub fn open(input: &Input, stream: usize, accel: Accel<'_>) -> Result<Self> {
        Self::open_with(input, stream, accel, None)
    }

    /// A decoder of text subtitles written in a code page (`"CP1252"`), not UTF-8.
    pub fn open_subtitles(input: &Input, stream: usize, charset: Option<&str>) -> Result<Self> {
        Self::open_with(input, stream, Accel::Software { threads: 1 }, charset)
    }

    fn open_with(
        input: &Input,
        stream: usize,
        accel: Accel<'_>,
        charset: Option<&str>,
    ) -> Result<Self> {
        let a = api()?;
        let s = input
            .stream_raw(stream)
            .ok_or_else(|| Error::new("no such stream"))?;
        // SAFETY: a live stream of the input; the codec is static; the context is ours and
        // freed on drop (also when opening fails, by `Decoder`'s drop).
        unsafe {
            let par = (*s).codecpar;
            let id = (*par).codec_id;
            let named = |n: &CStr| (a.avcodec_find_decoder_by_name)(n.as_ptr());
            let mut codec = (a.avcodec_find_decoder)(id);
            let hw = match accel {
                Accel::Hardware(dev) => {
                    // AV1 on the card is FFmpeg's own decoder; dav1d is for the processor.
                    if id == AV_CODEC_ID_AV1 {
                        let own = named(c"av1");
                        if !own.is_null() {
                            codec = own;
                        }
                    }
                    (!codec.is_null() && offers_d3d11(a, codec)).then_some(dev)
                }
                Accel::Software { .. } => {
                    if id == AV_CODEC_ID_AV1 {
                        let d = named(c"libdav1d");
                        if !d.is_null() {
                            codec = d;
                        }
                    }
                    None
                }
            };
            if codec.is_null() {
                let name = text((a.avcodec_get_name)(id)).unwrap_or_default();
                return Err(Error::new(format!("There is no decoder for {name}.")));
            }
            let ctx = (a.avcodec_alloc_context3)(codec);
            if ctx.is_null() {
                return Err(Error::new("out of memory"));
            }
            let mut d = Decoder {
                ctx,
                on_gpu: hw.is_some(),
                name: text((*codec).name).unwrap_or_default(),
            };
            check((a.avcodec_parameters_to_context)(ctx, par))?;
            (*ctx).pkt_timebase = (*s).time_base;
            match (hw, &accel) {
                (Some(dev), _) => {
                    (*ctx).hw_device_ctx = (a.av_buffer_ref)(dev.raw());
                    // Pictures waiting to be shown, and the one that is.
                    (*ctx).extra_hw_frames = 8;
                    (*ctx).thread_count = 1;
                }
                (None, Accel::Software { threads }) => {
                    (*ctx).thread_count = *threads as c_int;
                    (*ctx).thread_type = (FF_THREAD_FRAME | FF_THREAD_SLICE) as c_int;
                }
                (None, Accel::Hardware(_)) => {
                    (*ctx).thread_count = 0;
                    (*ctx).thread_type = (FF_THREAD_FRAME | FF_THREAD_SLICE) as c_int;
                }
            }
            if let Some(cs) = charset {
                let v = c(cs);
                check((a.av_opt_set)(
                    ctx.cast(),
                    c"sub_charenc".as_ptr(),
                    v.as_ptr(),
                    0,
                ))?;
            }
            check((a.avcodec_open2)(ctx, codec, core::ptr::null_mut()))?;
            Ok(d.take())
        }
    }

    fn take(&mut self) -> Self {
        let ctx = core::mem::replace(&mut self.ctx, core::ptr::null_mut());
        Self {
            ctx,
            on_gpu: self.on_gpu,
            name: core::mem::take(&mut self.name),
        }
    }

    /// Only key frames are decoded (pictures to preview a place in a film).
    pub fn key_frames_only(&mut self) {
        // SAFETY: our own context, read by the decoder on this thread.
        unsafe { (*self.ctx).skip_frame = AVDISCARD_NONKEY };
    }

    /// Gives a packet; `None` asks for what is left. False when the decoder has to be
    /// emptied first ([`Decoder::receive`]).
    pub fn send(&mut self, p: Option<&Packet>) -> Result<bool> {
        let a = api()?;
        let raw = p.map_or(core::ptr::null(), |p| p.raw() as *const AVPacket);
        // SAFETY: our own open context and a live packet (or none).
        match unsafe { (a.avcodec_send_packet)(self.ctx, raw) } {
            EAGAIN => Ok(false),
            // Sent the end twice: nothing to do.
            EOF => Ok(true),
            r => check(r).map(|_| true),
        }
    }

    pub fn receive(&mut self, f: &mut Frame) -> Result<Got> {
        let a = api()?;
        // SAFETY: our own open context and frame.
        match unsafe { (a.avcodec_receive_frame)(self.ctx, f.0) } {
            EAGAIN => Ok(Got::More),
            EOF => Ok(Got::End),
            r => check(r).map(|_| Got::Frame),
        }
    }

    /// Forgets what is under way (after a seek).
    pub fn flush(&mut self) {
        if let Ok(a) = api() {
            // SAFETY: our own open context.
            unsafe { (a.avcodec_flush_buffers)(self.ctx) };
        }
    }

    /// A subtitle packet; none when it gives nothing to show.
    pub fn subtitle(&mut self, p: &Packet, time_base: f64) -> Result<Option<Subtitle>> {
        let a = api()?;
        // SAFETY: an all-zero AVSubtitle is the empty one FFmpeg fills; it is freed below.
        let mut sub: AVSubtitle = unsafe { core::mem::zeroed() };
        let mut got: c_int = 0;
        // SAFETY: our own open context, the subtitle and flag above, a live packet.
        check(unsafe { (a.avcodec_decode_subtitle2)(self.ctx, &mut sub, &mut got, p.raw()) })?;
        if got == 0 {
            return Ok(None);
        }
        let pts = match p.pts() {
            Some(t) => t as f64 * time_base,
            None if sub.pts != NO_TIME => sub.pts as f64 / TIME_BASE,
            None => 0.0,
        };
        let start = pts + f64::from(sub.start_display_time) / 1000.0;
        let end = match sub.end_display_time {
            0 | u32::MAX => match p.duration() {
                d if d > 0 => Some(pts + d as f64 * time_base),
                _ => None,
            },
            e => Some(pts + f64::from(e) / 1000.0),
        };
        let mut parts = Vec::new();
        // SAFETY: `num_rects` live rectangles, each of its type's data; read before the
        // subtitle is freed.
        unsafe {
            let rects: &[*mut AVSubtitleRect] = if sub.rects.is_null() {
                &[]
            } else {
                core::slice::from_raw_parts(sub.rects, sub.num_rects as usize)
            };
            for &r in rects {
                let r = &*r;
                match r.type_ {
                    SUBTITLE_BITMAP if r.w > 0 && r.h > 0 && !r.data[0].is_null() => {
                        parts.push(bitmap(r));
                    }
                    SUBTITLE_ASS => {
                        if let Some(t) = text(r.ass) {
                            parts.push(SubPart::Text(ass_text(&t)));
                        }
                    }
                    SUBTITLE_TEXT => {
                        if let Some(t) = text(r.text) {
                            parts.push(SubPart::Text(t));
                        }
                    }
                    _ => {}
                }
            }
            (a.avsubtitle_free)(&mut sub);
        }
        Ok(Some(Subtitle { start, end, parts }))
    }

    /// The size subtitle pictures are placed in (the film's, for Blu-ray's and DVD's).
    pub fn canvas(&self) -> (u32, u32) {
        // SAFETY: our own context.
        unsafe {
            (
                (*self.ctx).width.max(0) as u32,
                (*self.ctx).height.max(0) as u32,
            )
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        if self.ctx.is_null() {
            return;
        }
        if let Ok(a) = api() {
            // SAFETY: our own context, freed once.
            unsafe { (a.avcodec_free_context)(&mut self.ctx) };
        }
    }
}

/// What a subtitle shows, from `start` to `end` (seconds in the film's time; no end: until
/// the next one).
#[derive(Clone, Debug, PartialEq)]
pub struct Subtitle {
    pub start: f64,
    pub end: Option<f64>,
    pub parts: Vec<SubPart>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SubPart {
    /// Lines of text, `\n` between them.
    Text(String),
    /// A picture at a place in the film (premultiplied BGRA).
    Picture {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        bgra: Vec<u8>,
    },
}

/// A paletted subtitle picture as premultiplied BGRA.
///
/// # Safety
/// `r` is a live bitmap rectangle: `data[0]` holds `h` rows of `linesize[0]` indices,
/// `data[1]` a palette of `nb_colors` ARGB words.
unsafe fn bitmap(r: &AVSubtitleRect) -> SubPart {
    let (w, h) = (r.w as usize, r.h as usize);
    let colors = r.nb_colors.clamp(0, 256) as usize;
    let palette: &[u32] = if r.data[1].is_null() || colors == 0 {
        &[]
    } else {
        // SAFETY: as the caller promises: `nb_colors` words.
        unsafe { core::slice::from_raw_parts(r.data[1] as *const u32, colors) }
    };
    let pitch = r.linesize[0].max(0) as usize;
    let mut bgra = vec![0u8; w * h * 4];
    for y in 0..h {
        // SAFETY: row `y` of the indices.
        let row = unsafe { core::slice::from_raw_parts(r.data[0].add(y * pitch), w) };
        for (x, &i) in row.iter().enumerate() {
            let argb = palette.get(usize::from(i)).copied().unwrap_or(0);
            let al = argb >> 24;
            let pre = |c: u32| ((c & 0xFF) * al / 255) as u8;
            let o = (y * w + x) * 4;
            bgra[o] = pre(argb);
            bgra[o + 1] = pre(argb >> 8);
            bgra[o + 2] = pre(argb >> 16);
            bgra[o + 3] = al as u8;
        }
    }
    SubPart::Picture {
        x: r.x,
        y: r.y,
        width: w as u32,
        height: h as u32,
        bgra,
    }
}

/// The words of an ASS event ("ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,
/// Text"): its text without the drawing commands in braces; `\N` is a new line.
pub fn ass_text(event: &str) -> String {
    let text = event.splitn(9, ',').nth(8).unwrap_or(event);
    let mut out = String::new();
    let mut braces = 0;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => braces += 1,
            '}' if braces > 0 => braces -= 1,
            _ if braces > 0 => {}
            '\\' => match chars.peek() {
                Some('N') | Some('n') => {
                    chars.next();
                    out.push('\n');
                }
                Some('h') => {
                    chars.next();
                    out.push('\u{A0}');
                }
                _ => out.push('\\'),
            },
            _ => out.push(ch),
        }
    }
    out.trim().to_string()
}
