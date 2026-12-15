//! Pictures in memory: converted to BGRA at any size (`SwsContext`: previews, and formats the
//! shaders don't read), and FFmpeg's video filters (deinterlacing with `bwdif`).
//!
//! - <https://ffmpeg.org/doxygen/trunk/group__libsws.html>
//! - <https://ffmpeg.org/ffmpeg-filters.html#bwdif>

use core::ffi::c_int;

use super::*;
use crate::Pixels;

/// Converts pictures to BGRA, of the size asked for.
pub struct Scaler {
    sws: *mut SwsContext,
    key: (i32, i32, i32, u32, u32),
}

// SAFETY: used by one thread at a time.
unsafe impl Send for Scaler {}

impl Default for Scaler {
    fn default() -> Self {
        Self {
            sws: core::ptr::null_mut(),
            key: (0, 0, 0, 0, 0),
        }
    }
}

impl Scaler {
    /// The picture of a frame in memory as `width` x `height` pixels of BGRA (opaque).
    pub fn bgra(&mut self, f: &Frame, width: u32, height: u32) -> Result<Pixels> {
        let a = api()?;
        if f.on_gpu() {
            return self.bgra(&f.to_memory()?, width, height);
        }
        let g = f.get();
        let (w, h) = (width.max(1), height.max(1));
        let key = (g.width, g.height, g.format, w, h);
        if key != self.key || self.sws.is_null() {
            self.free();
            // SAFETY: sizes and formats of a decoded frame; no filters or parameters.
            self.sws = unsafe {
                (a.sws_getContext)(
                    g.width,
                    g.height,
                    g.format,
                    w as c_int,
                    h as c_int,
                    AV_PIX_FMT_BGRA,
                    SWS_BILINEAR as c_int,
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    core::ptr::null(),
                )
            };
            if self.sws.is_null() {
                return Err(Error::new(format!(
                    "Pictures of {} can't be converted.",
                    f.pixel_format_name()
                )));
            }
            self.key = key;
        }
        let mut data = vec![0u8; (w * h * 4) as usize];
        let dst = [
            data.as_mut_ptr(),
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            core::ptr::null_mut(),
        ];
        let pitch = [(w * 4) as c_int, 0, 0, 0];
        // SAFETY: the frame's planes and pitches as FFmpeg gave them; `data` has `h` rows of
        // `w * 4` bytes.
        let r = unsafe {
            (a.sws_scale)(
                self.sws,
                g.data.as_ptr() as *const *const u8,
                g.linesize.as_ptr(),
                0,
                g.height,
                dst.as_ptr(),
                pitch.as_ptr(),
            )
        };
        check(r)?;
        for p in data.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        Ok(Pixels {
            width: w,
            height: h,
            data,
        })
    }

    fn free(&mut self) {
        if self.sws.is_null() {
            return;
        }
        if let Ok(a) = api() {
            // SAFETY: our own context, freed once.
            unsafe { (a.sws_freeContext)(self.sws) };
        }
        self.sws = core::ptr::null_mut();
    }
}

impl Drop for Scaler {
    fn drop(&mut self) {
        self.free();
    }
}

/// A chain of FFmpeg's video filters, for pictures in memory.
pub struct VideoFilter {
    graph: *mut AVFilterGraph,
    src: *mut AVFilterContext,
    sink: *mut AVFilterContext,
    /// What the pictures were made for.
    key: (i32, i32, i32),
}

// SAFETY: used by one thread at a time.
unsafe impl Send for VideoFilter {}

impl VideoFilter {
    /// For pictures like `f`, whose times are counted in `time_base`.
    pub fn new(f: &Frame, time_base: (i32, i32), chain: &str) -> Result<Self> {
        let a = api()?;
        let g = f.get();
        let sar = ratio(g.sample_aspect_ratio).unwrap_or((1, 1));
        let args = format!(
            "video_size={}x{}:pix_fmt={}:time_base={}/{}:pixel_aspect={}/{}",
            g.width,
            g.height,
            g.format,
            time_base.0.max(1),
            time_base.1.max(1),
            sar.0,
            sar.1
        );
        // SAFETY: as in `AudioFilter::new`.
        unsafe {
            let graph = (a.avfilter_graph_alloc)();
            if graph.is_null() {
                return Err(Error::new("out of memory"));
            }
            let mut me = Self {
                graph,
                src: core::ptr::null_mut(),
                sink: core::ptr::null_mut(),
                key: (g.width, g.height, g.format),
            };
            let buffer = (a.avfilter_get_by_name)(c"buffer".as_ptr());
            let buffersink = (a.avfilter_get_by_name)(c"buffersink".as_ptr());
            let args = c(&args);
            check((a.avfilter_graph_create_filter)(
                &mut me.src,
                buffer,
                c"in".as_ptr(),
                args.as_ptr(),
                core::ptr::null_mut(),
                graph,
            ))?;
            check((a.avfilter_graph_create_filter)(
                &mut me.sink,
                buffersink,
                c"out".as_ptr(),
                core::ptr::null(),
                core::ptr::null_mut(),
                graph,
            ))?;
            super::audio::link(a, graph, me.src, me.sink, chain)?;
            check((a.avfilter_graph_config)(graph, core::ptr::null_mut()))?;
            Ok(me)
        }
    }

    pub fn fits(&self, f: &Frame) -> bool {
        let g = f.get();
        self.key == (g.width, g.height, g.format)
    }

    /// Gives a picture (the filter takes it; `f` is empty after).
    pub fn push(&mut self, f: &mut Frame) -> Result<()> {
        let a = api()?;
        // SAFETY: our own source and a live frame, whose reference it takes.
        check(unsafe { (a.av_buffersrc_add_frame_flags)(self.src, f.0, 0) }).map(|_| ())
    }

    /// The next picture that came out, into `f`.
    pub fn pull(&mut self, f: &mut Frame) -> Result<bool> {
        let a = api()?;
        // SAFETY: our own sink and frame.
        match unsafe { (a.av_buffersink_get_frame)(self.sink, f.0) } {
            EAGAIN | EOF => Ok(false),
            r => {
                check(r)?;
                // Its time is in the filter's time base: what the decoder guessed was not.
                // SAFETY: our own frame, just filled.
                unsafe { (*f.0).best_effort_timestamp = (*f.0).pts };
                Ok(true)
            }
        }
    }

    /// The time base of what comes out.
    pub fn time_base(&self) -> f64 {
        let Ok(a) = api() else { return 0.0 };
        // SAFETY: our own configured sink.
        seconds(unsafe { (a.av_buffersink_get_time_base)(self.sink) })
    }
}

impl Drop for VideoFilter {
    fn drop(&mut self) {
        if let Ok(a) = api() {
            // SAFETY: our own graph, freed once with its filters.
            unsafe { (a.avfilter_graph_free)(&mut self.graph) };
        }
    }
}
