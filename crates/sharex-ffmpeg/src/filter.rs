use crate::error::{check, AGAIN, END};
use crate::{sys, Error, Frame, Rational, Result};
use std::ffi::CString;
use std::ptr;

/// A chain of FFmpeg filters with one input and one output, written as on FFmpeg's command line (`atempo=1.5`).
pub struct FilterGraph {
    graph: *mut sys::AVFilterGraph,
    source: *mut sys::AVFilterContext,
    /// The input for a palette, when there is one.
    palette: *mut sys::AVFilterContext,
    sink: *mut sys::AVFilterContext,
}

// SAFETY: the graph is used by one thread at a time, through `&mut self`.
unsafe impl Send for FilterGraph {}

impl FilterGraph {
    /// Filters of interleaved 32-bit float stereo sound at `rate`; what comes out has the same format.
    pub fn audio(rate: u32, filters: &str) -> Result<Self> {
        let source = format!("time_base=1/{rate}:sample_rate={rate}:sample_fmt=flt:channel_layout=stereo");
        Self::build(c"abuffer", &source, c"abuffersink", None, ptr::null_mut(), &format!("{filters},aformat=sample_fmts=flt:sample_rates={rate}:channel_layouts=stereo"))
    }

    /// Filters of `width` x `height` pictures in `format`.
    pub fn video(format: sys::AVPixelFormat, width: u32, height: u32, frame_rate: Rational, filters: &str) -> Result<Self> {
        let source = format!("video_size={width}x{height}:pix_fmt={format}:time_base={}/{}:pixel_aspect=1/1", frame_rate.den, frame_rate.num);
        Self::build(c"buffer", &source, c"buffersink", None, ptr::null_mut(), filters)
    }

    /// Filters of pictures like `frame`, whose times are in `time_base`. `aspect` is their pixels' shape when they don't say.
    pub fn like(frame: &Frame, time_base: Rational, aspect: Rational, filters: &str) -> Result<Self> {
        Self::build(c"buffer", &Self::source_like(frame, time_base, aspect), c"buffersink", None, ptr::null_mut(), filters)
    }

    /// [`Self::like`], with the picture of a palette as a second input: the filters call them `[in]` and `[palette]`.
    pub fn like_with_palette(frame: &Frame, time_base: Rational, aspect: Rational, palette: &Frame, filters: &str) -> Result<Self> {
        let second = Self::source_like(palette, time_base, Rational::new(1, 1));
        let graph = Self::build(c"buffer", &Self::source_like(frame, time_base, aspect), c"buffersink", Some(&second), ptr::null_mut(), filters)?;
        // SAFETY: a built graph and a valid frame, which FFmpeg takes its own reference to; null ends the input.
        unsafe {
            check("filtering", sys::av_buffersrc_add_frame_flags(graph.palette, palette.as_ptr(), sys::AV_BUFFERSRC_FLAG_KEEP_REF))?;
            check("filtering", sys::av_buffersrc_add_frame_flags(graph.palette, ptr::null_mut(), 0))?;
        }
        Ok(graph)
    }

    /// [`Self::like`], with filters that work on `device`, which is still the caller's.
    ///
    /// # Safety
    /// `device` is one FFmpeg made (`av_hwdevice_ctx_create`).
    pub(crate) unsafe fn like_on(frame: &Frame, time_base: Rational, device: *mut sys::AVBufferRef, filters: &str) -> Result<Self> {
        Self::build(c"buffer", &Self::source_like(frame, time_base, Rational::new(1, 1)), c"buffersink", None, device, filters)
    }

    /// The graphics card's memory that the pictures come out in, which stays the graph's. Null when they are in the computer's.
    pub(crate) fn frames(&self) -> *mut sys::AVBufferRef {
        // SAFETY: a built graph.
        unsafe { sys::av_buffersink_get_hw_frames_ctx(self.sink) }
    }

    fn source_like(frame: &Frame, time_base: Rational, aspect: Rational) -> String {
        // SAFETY: a valid frame.
        let own = Rational::from(unsafe { (*frame.as_ptr()).sample_aspect_ratio });
        let aspect = if own.is_positive() { own } else { aspect };
        format!(
            "video_size={}x{}:pix_fmt={}:time_base={}/{}:pixel_aspect={}/{}:colorspace={}:range={}",
            frame.width(), frame.height(), frame.format(), time_base.num, time_base.den, aspect.num, aspect.den, frame.color_space(), frame.color_range(),
        )
    }

    /// What the times of the frames that come out are counted in.
    pub fn time_base(&self) -> Rational {
        // SAFETY: a built graph.
        unsafe { sys::av_buffersink_get_time_base(self.sink) }.into()
    }

    fn build(source_name: &std::ffi::CStr, source_args: &str, sink_name: &std::ffi::CStr, palette: Option<&str>, device: *mut sys::AVBufferRef, filters: &str) -> Result<Self> {
        crate::init()?;
        let nul = |_| Error::new("a filter has a NUL character");
        let (source_args, filters) = (CString::new(source_args).map_err(nul)?, CString::new(filters).map_err(nul)?);
        let palette = palette.map(CString::new).transpose().map_err(nul)?;
        // SAFETY: every pointer FFmpeg gives is checked, names are NUL-terminated, and `graph` frees its filters.
        unsafe {
            let mut graph = Self { graph: sys::avfilter_graph_alloc(), source: ptr::null_mut(), palette: ptr::null_mut(), sink: ptr::null_mut() };
            if graph.graph.is_null() {
                return Err(Error::new("out of memory"));
            }
            // A few threads at most: the editor runs one graph for each clip that needs one.
            (*graph.graph).nb_threads = 2;
            check(
                "making a filter",
                sys::avfilter_graph_create_filter(&mut graph.source, sys::avfilter_get_by_name(source_name.as_ptr()), c"in".as_ptr(), source_args.as_ptr(), ptr::null_mut(), graph.graph),
            )?;
            check(
                "making a filter",
                sys::avfilter_graph_create_filter(&mut graph.sink, sys::avfilter_get_by_name(sink_name.as_ptr()), c"out".as_ptr(), ptr::null(), ptr::null_mut(), graph.graph),
            )?;
            let filters_str = filters.to_str().map_err(|_| Error::new("a filter is not valid UTF-8"))?;
            if !device.is_null() && palette.is_none() && !filters_str.contains(';') {
                // `avfilter_graph_parse_ptr` runs `avfilter_graph_segment_init` before returning, which makes
                // `hwupload_init` fail with `EINVAL` when `hw_device_ctx` is still null.
                let mut prev = graph.source;
                for (index, segment) in filters_str.split(',').enumerate() {
                    let segment = segment.trim();
                    let (name, args) = match segment.split_once('=') {
                        Some((n, a)) => (n.trim(), Some(CString::new(a.trim()).map_err(nul)?)),
                        None => (segment, None),
                    };
                    let name_c = CString::new(name).map_err(nul)?;
                    let filter = sys::avfilter_get_by_name(name_c.as_ptr());
                    if filter.is_null() {
                        return Err(Error::new(format!("unknown filter: {name}")));
                    }
                    let inst_name = CString::new(format!("hw{index}")).map_err(nul)?;
                    let ctx = sys::avfilter_graph_alloc_filter(graph.graph, filter, inst_name.as_ptr());
                    if ctx.is_null() {
                        return Err(Error::new("out of memory"));
                    }
                    (*ctx).hw_device_ctx = sys::av_buffer_ref(device);
                    if (*ctx).hw_device_ctx.is_null() {
                        return Err(Error::new("out of memory"));
                    }
                    let args_ptr = args.as_ref().map_or(ptr::null(), |a| a.as_ptr());
                    check("making a filter", sys::avfilter_init_str(ctx, args_ptr))?;
                    check("joining the filters", sys::avfilter_link(prev, 0, ctx, 0))?;
                    prev = ctx;
                }
                check("joining the filters", sys::avfilter_link(prev, 0, graph.sink, 0))?;
            } else {
                let mut outputs = Ends::new(c"in", graph.source)?;
                if let Some(args) = &palette {
                    check(
                        "making a filter",
                        sys::avfilter_graph_create_filter(&mut graph.palette, sys::avfilter_get_by_name(source_name.as_ptr()), c"palette".as_ptr(), args.as_ptr(), ptr::null_mut(), graph.graph),
                    )?;
                    let mut second = Ends::new(c"palette", graph.palette)?;
                    // The list owns it now.
                    (*outputs.0).next = std::mem::replace(&mut second.0, ptr::null_mut());
                }
                let mut inputs = Ends::new(c"out", graph.sink)?;
                check("reading the filters", sys::avfilter_graph_parse_ptr(graph.graph, filters.as_ptr(), &mut inputs.0, &mut outputs.0, ptr::null_mut()))?;
                if !device.is_null() {
                    for i in 0..(*graph.graph).nb_filters as usize {
                        (**(*graph.graph).filters.add(i)).hw_device_ctx = sys::av_buffer_ref(device);
                    }
                }
            }
            check("joining the filters", sys::avfilter_graph_config(graph.graph, ptr::null_mut()))?;
            Ok(graph)
        }
    }

    /// Gives the graph a frame, or `None` at the end.
    pub fn push(&mut self, frame: Option<&Frame>) -> Result<()> {
        let frame = frame.map_or(ptr::null_mut(), Frame::as_ptr);
        // SAFETY: a built graph, and a valid frame (which FFmpeg takes its own reference to) or null.
        check("filtering", unsafe { sys::av_buffersrc_add_frame_flags(self.source, frame, sys::AV_BUFFERSRC_FLAG_KEEP_REF) }).map(|_| ())
    }

    /// The next filtered frame, or `None` when the graph wants more or has ended.
    pub fn pull(&mut self) -> Result<Option<Frame>> {
        let frame = Frame::new()?;
        // SAFETY: a built graph and an empty frame.
        match unsafe { sys::av_buffersink_get_frame(self.sink, frame.as_ptr()) } {
            AGAIN | END => Ok(None),
            code => check("filtering", code).map(|_| Some(frame)),
        }
    }
}

impl Drop for FilterGraph {
    fn drop(&mut self) {
        // SAFETY: frees the graph this owns and its filters; null is fine.
        unsafe { sys::avfilter_graph_free(&mut self.graph) }
    }
}

/// One named open end of the filter chain (`AVFilterInOut`).
struct Ends(*mut sys::AVFilterInOut);

impl Ends {
    unsafe fn new(name: &std::ffi::CStr, filter: *mut sys::AVFilterContext) -> Result<Self> {
        // SAFETY: the name is copied into memory FFmpeg frees with the list.
        unsafe {
            let ends = Self(sys::avfilter_inout_alloc());
            let bytes = name.to_bytes_with_nul();
            let copy = sys::av_malloc(bytes.len()).cast::<u8>();
            if ends.0.is_null() || copy.is_null() {
                return Err(Error::new("out of memory"));
            }
            ptr::copy_nonoverlapping(bytes.as_ptr(), copy, bytes.len());
            (*ends.0).name = copy.cast();
            (*ends.0).filter_ctx = filter;
            (*ends.0).pad_idx = 0;
            (*ends.0).next = ptr::null_mut();
            Ok(ends)
        }
    }
}

impl Drop for Ends {
    fn drop(&mut self) {
        // SAFETY: frees what the parser left of the list; null is fine.
        unsafe { sys::avfilter_inout_free(&mut self.0) }
    }
}
