//! Sound for the device: any layout and format converted to two channels of floats at the
//! device's rate (swresample mixes the others down), and a chain of FFmpeg's filters over
//! that (speed without a change of pitch, an equalizer, evening out the loudness).
//!
//! - <https://ffmpeg.org/doxygen/trunk/group__lswr.html>
//! - <https://ffmpeg.org/ffmpeg-filters.html#atempo>

use core::ffi::c_int;

use super::*;

fn stereo(a: &Api) -> AVChannelLayout {
    // SAFETY: an all-zero layout is the empty one, which FFmpeg fills.
    let mut l: AVChannelLayout = unsafe { core::mem::zeroed() };
    // SAFETY: a layout of our own.
    unsafe { (a.av_channel_layout_default)(&mut l, 2) };
    l
}

/// What a frame of sound is: format, rate, channels and their order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Shape(i32, i32, i32, u64);

fn shape(f: &Frame) -> Shape {
    let g = f.get();
    // SAFETY: the mask is the union's member for a native order, and read as a number
    // whatever the order is.
    let mask = unsafe { g.ch_layout.u.mask };
    Shape(g.format, g.sample_rate, g.ch_layout.nb_channels, mask)
}

/// Converts sound to two channels of floats (`SwrContext`).
pub struct Resampler {
    swr: *mut SwrContext,
    from: Shape,
    rate: u32,
}

// SAFETY: used by one thread at a time.
unsafe impl Send for Resampler {}

impl Resampler {
    /// For sound like `f`, to `rate` samples a second.
    pub fn new(f: &Frame, rate: u32) -> Result<Self> {
        let a = api()?;
        let out = stereo(a);
        let g = f.get();
        // SAFETY: layouts of our own (copied, so FFmpeg's may be of any order), freed here;
        // the context is ours and freed on drop.
        unsafe {
            let mut inl: AVChannelLayout = core::mem::zeroed();
            if g.ch_layout.order == AV_CHANNEL_ORDER_UNSPEC || g.ch_layout.nb_channels <= 0 {
                (a.av_channel_layout_default)(&mut inl, g.ch_layout.nb_channels.max(1));
            } else {
                check((a.av_channel_layout_copy)(&mut inl, &g.ch_layout))?;
            }
            let mut swr: *mut SwrContext = core::ptr::null_mut();
            let r = (a.swr_alloc_set_opts2)(
                &mut swr,
                &out,
                AV_SAMPLE_FMT_FLT,
                rate as c_int,
                &inl,
                g.format,
                g.sample_rate,
                0,
                core::ptr::null_mut(),
            );
            (a.av_channel_layout_uninit)(&mut inl);
            check(r)?;
            let me = Self {
                swr,
                from: shape(f),
                rate,
            };
            check((a.swr_init)(swr))?;
            Ok(me)
        }
    }

    /// Whether `f` is sound this was made for.
    pub fn fits(&self, f: &Frame, rate: u32) -> bool {
        self.from == shape(f) && self.rate == rate
    }

    /// Adds `f`, converted, to `out` (left, right, left, ...).
    pub fn run(&mut self, f: &Frame, out: &mut Vec<f32>) -> Result<()> {
        let a = api()?;
        let n = f.samples();
        let in_rate = f.sample_rate().max(1) as u64;
        // SAFETY: our own context.
        let waiting = unsafe { (a.swr_get_delay)(self.swr, i64::from(self.rate)) }.max(0) as u64;
        let room = (n as u64 * u64::from(self.rate)).div_ceil(in_rate) + waiting + 32;
        let at = out.len();
        out.resize(at + room as usize * 2, 0.0);
        let mut to = out[at..].as_mut_ptr().cast::<u8>();
        // SAFETY: room for `room` frames of two floats; the input is the frame's own planes
        // (`extended_data`) of `n` samples.
        let made = unsafe {
            (a.swr_convert)(
                self.swr,
                &mut to,
                room as c_int,
                f.get().extended_data as *const *const u8,
                n as c_int,
            )
        };
        let made = check(made).inspect_err(|_| out.truncate(at))?;
        out.truncate(at + made as usize * 2);
        Ok(())
    }
}

impl Drop for Resampler {
    fn drop(&mut self) {
        if let Ok(a) = api() {
            // SAFETY: our own context, freed once.
            unsafe { (a.swr_free)(&mut self.swr) };
        }
    }
}

/// A chain of FFmpeg's sound filters over two channels of floats.
pub struct AudioFilter {
    graph: *mut AVFilterGraph,
    src: *mut AVFilterContext,
    sink: *mut AVFilterContext,
    rate: u32,
    frame: Frame,
    pts: i64,
}

// SAFETY: used by one thread at a time.
unsafe impl Send for AudioFilter {}

impl AudioFilter {
    /// `chain` is in FFmpeg's words ("atempo=1.5,dynaudnorm"); the sound comes out as it
    /// went in.
    pub fn new(chain: &str, rate: u32) -> Result<Self> {
        let a = api()?;
        let args = format!(
            "sample_rate={rate}:sample_fmt=flt:channel_layout=stereo:time_base=1/{rate}"
        );
        let whole = format!(
            "{chain},aformat=sample_fmts=flt:channel_layouts=stereo:sample_rates={rate}"
        );
        // SAFETY: the graph is ours (freed on drop, with its filters); the in- and outputs
        // are freed here; strings outlive the calls and the names are copied by FFmpeg.
        unsafe {
            let graph = (a.avfilter_graph_alloc)();
            if graph.is_null() {
                return Err(Error::new("out of memory"));
            }
            let mut me = Self {
                graph,
                src: core::ptr::null_mut(),
                sink: core::ptr::null_mut(),
                rate,
                frame: Frame::new()?,
                pts: 0,
            };
            let abuffer = (a.avfilter_get_by_name)(c"abuffer".as_ptr());
            let abuffersink = (a.avfilter_get_by_name)(c"abuffersink".as_ptr());
            let args = c(&args);
            check((a.avfilter_graph_create_filter)(
                &mut me.src,
                abuffer,
                c"in".as_ptr(),
                args.as_ptr(),
                core::ptr::null_mut(),
                graph,
            ))?;
            check((a.avfilter_graph_create_filter)(
                &mut me.sink,
                abuffersink,
                c"out".as_ptr(),
                core::ptr::null(),
                core::ptr::null_mut(),
                graph,
            ))?;
            link(a, graph, me.src, me.sink, &whole)?;
            check((a.avfilter_graph_config)(graph, core::ptr::null_mut()))?;
            Ok(me)
        }
    }

    /// Gives frames (left, right, ...).
    pub fn push(&mut self, samples: &[f32]) -> Result<()> {
        let a = api()?;
        let n = samples.len() / 2;
        if n == 0 {
            return Ok(());
        }
        let f = self.frame.0;
        // SAFETY: our own frame, given a buffer for `n` frames of two floats, which are
        // copied in; the source takes the frame's reference.
        unsafe {
            (a.av_frame_unref)(f);
            (*f).nb_samples = n as c_int;
            (*f).format = AV_SAMPLE_FMT_FLT;
            (*f).sample_rate = self.rate as c_int;
            (*f).ch_layout = stereo(a);
            (*f).pts = self.pts;
            check((a.av_frame_get_buffer)(f, 0))?;
            core::ptr::copy_nonoverlapping(samples.as_ptr(), (*f).data[0].cast::<f32>(), n * 2);
            self.pts += n as i64;
            check((a.av_buffersrc_add_frame_flags)(self.src, f, 0))?;
        }
        Ok(())
    }

    /// Adds what came out to `out`.
    pub fn pull(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let a = api()?;
        let f = self.frame.0;
        loop {
            // SAFETY: our own sink and frame; the frame's samples are read before it is
            // cleared again.
            unsafe {
                let r = (a.av_buffersink_get_frame)(self.sink, f);
                if r == EAGAIN || r == EOF {
                    return Ok(());
                }
                check(r)?;
                let n = (*f).nb_samples.max(0) as usize;
                let data = core::slice::from_raw_parts((*f).data[0].cast::<f32>(), n * 2);
                out.extend_from_slice(data);
                (a.av_frame_unref)(f);
            }
        }
    }
}

impl Drop for AudioFilter {
    fn drop(&mut self) {
        if let Ok(a) = api() {
            // SAFETY: our own graph, freed once with its filters.
            unsafe { (a.avfilter_graph_free)(&mut self.graph) };
        }
    }
}

/// Puts `chain` between `src` and `sink` (both of `graph`).
///
/// # Safety
/// Live filters of a live graph.
pub(super) unsafe fn link(
    a: &Api,
    graph: *mut AVFilterGraph,
    src: *mut AVFilterContext,
    sink: *mut AVFilterContext,
    chain: &str,
) -> Result<()> {
    // SAFETY: as the caller promises; the in- and outputs are allocated here and freed
    // below; their names are FFmpeg's copies.
    unsafe {
        let mut outputs = (a.avfilter_inout_alloc)();
        let mut inputs = (a.avfilter_inout_alloc)();
        if outputs.is_null() || inputs.is_null() {
            (a.avfilter_inout_free)(&mut outputs);
            (a.avfilter_inout_free)(&mut inputs);
            return Err(Error::new("out of memory"));
        }
        (*outputs).name = (a.av_strdup)(c"in".as_ptr());
        (*outputs).filter_ctx = src;
        (*outputs).pad_idx = 0;
        (*outputs).next = core::ptr::null_mut();
        (*inputs).name = (a.av_strdup)(c"out".as_ptr());
        (*inputs).filter_ctx = sink;
        (*inputs).pad_idx = 0;
        (*inputs).next = core::ptr::null_mut();
        let chain = c(chain);
        let r = (a.avfilter_graph_parse_ptr)(
            graph,
            chain.as_ptr(),
            &mut inputs,
            &mut outputs,
            core::ptr::null_mut(),
        );
        (a.avfilter_inout_free)(&mut inputs);
        (a.avfilter_inout_free)(&mut outputs);
        check(r).map(|_| ())
    }
}

/// Whether FFmpeg has a filter of that name.
pub fn has_filter(name: &str) -> bool {
    let Ok(a) = api() else { return false };
    let n = c(name);
    // SAFETY: a lookup in FFmpeg's static list.
    !unsafe { (a.avfilter_get_by_name)(n.as_ptr()) }.is_null()
}
