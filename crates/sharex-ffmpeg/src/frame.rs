use crate::error::check;
use crate::{sys, Error, Rational, Result, NO_PTS};
use std::ptr::NonNull;

/// A decoded picture or block of sound (`AVFrame`). Its data is reference counted by FFmpeg.
pub struct Frame(NonNull<sys::AVFrame>);

// SAFETY: a frame belongs to one owner, its buffers' reference counts are atomic, and `&Frame` only reads.
unsafe impl Send for Frame {}
unsafe impl Sync for Frame {}

impl Frame {
    pub fn new() -> Result<Self> {
        // SAFETY: allocates, or gives null.
        NonNull::new(unsafe { sys::av_frame_alloc() }).map(Self).ok_or_else(|| Error::new("out of memory"))
    }

    /// A picture with its own buffer, for a caller that writes it.
    pub fn video(format: sys::AVPixelFormat, width: u32, height: u32) -> Result<Self> {
        let frame = Self::new()?;
        // SAFETY: a fresh frame; FFmpeg checks the size and format.
        unsafe {
            let f = frame.as_ptr();
            (*f).format = format;
            (*f).width = width as i32;
            (*f).height = height as i32;
            check("allocating a picture", sys::av_frame_get_buffer(f, 0))?;
        }
        Ok(frame)
    }

    /// A block of `samples` stereo samples with its own buffer.
    pub fn audio(format: sys::AVSampleFormat, rate: u32, samples: usize) -> Result<Self> {
        let frame = Self::new()?;
        // SAFETY: as in `video`.
        unsafe {
            let f = frame.as_ptr();
            (*f).format = format;
            (*f).sample_rate = rate as i32;
            (*f).nb_samples = samples as i32;
            sys::av_channel_layout_default(&mut (*f).ch_layout, 2);
            check("allocating sound", sys::av_frame_get_buffer(f, 0))?;
        }
        Ok(frame)
    }

    pub(crate) fn as_ptr(&self) -> *mut sys::AVFrame {
        self.0.as_ptr()
    }

    fn raw(&self) -> &sys::AVFrame {
        // SAFETY: the pointer is valid for the frame's life.
        unsafe { self.0.as_ref() }
    }

    /// Lets go of the data and clears every field.
    pub fn clear(&mut self) {
        // SAFETY: a valid frame.
        unsafe { sys::av_frame_unref(self.as_ptr()) }
    }

    /// Another reference to the same data.
    pub fn share(&self) -> Result<Self> {
        let copy = Self::new()?;
        // SAFETY: both frames are valid, and the new one is empty.
        check("sharing a frame", unsafe { sys::av_frame_ref(copy.as_ptr(), self.as_ptr()) })?;
        Ok(copy)
    }

    pub fn width(&self) -> u32 {
        self.raw().width.max(0) as u32
    }

    pub fn height(&self) -> u32 {
        self.raw().height.max(0) as u32
    }

    /// The pixel or sample format.
    pub fn format(&self) -> i32 {
        self.raw().format
    }

    pub fn samples(&self) -> usize {
        self.raw().nb_samples.max(0) as usize
    }

    pub fn sample_rate(&self) -> u32 {
        self.raw().sample_rate.max(0) as u32
    }

    pub fn color_space(&self) -> sys::AVColorSpace {
        self.raw().colorspace
    }

    pub fn color_range(&self) -> sys::AVColorRange {
        self.raw().color_range
    }

    pub fn color_transfer(&self) -> sys::AVColorTransferCharacteristic {
        self.raw().color_trc
    }

    pub fn set_color(&mut self, space: sys::AVColorSpace, range: sys::AVColorRange) {
        // SAFETY: a valid frame this owns.
        unsafe {
            (*self.as_ptr()).colorspace = space;
            (*self.as_ptr()).color_range = range;
        }
    }

    /// The best known timestamp in the stream's time base ([`NO_PTS`] when there is none).
    pub fn timestamp(&self) -> i64 {
        let f = self.raw();
        if f.best_effort_timestamp == NO_PTS { f.pts } else { f.best_effort_timestamp }
    }

    pub fn duration(&self) -> i64 {
        self.raw().duration
    }

    pub fn set_pts(&mut self, pts: i64) {
        // SAFETY: a valid frame this owns.
        unsafe { (*self.as_ptr()).pts = pts }
    }

    /// The distance between a plane's rows in bytes. Negative for a picture stored bottom row first.
    pub fn stride(&self, plane: usize) -> isize {
        self.raw().linesize.get(plane).copied().unwrap_or(0) as isize
    }

    /// `rows` rows of a plane, `stride` bytes each. `None` for a plane that isn't there, or one stored bottom row first.
    pub fn plane(&self, plane: usize, rows: usize) -> Option<&[u8]> {
        let f = self.raw();
        let data = *f.data.get(plane)?;
        let stride = usize::try_from(*f.linesize.get(plane)?).ok()?;
        if data.is_null() || rows > f.height.max(0) as usize {
            return None;
        }
        // SAFETY: a decoded picture's plane has at least `stride` bytes for each of its rows, and `rows` is at most the
        // picture's height.
        Some(unsafe { std::slice::from_raw_parts(data, stride * rows) })
    }

    /// [`Self::plane`] to write. The frame must not be shared (one from [`Self::video`]).
    pub fn plane_mut(&mut self, plane: usize, rows: usize) -> Option<&mut [u8]> {
        // SAFETY: makes a private copy of the data when it is shared.
        if unsafe { sys::av_frame_make_writable(self.as_ptr()) } < 0 {
            return None;
        }
        let slice = self.plane(plane, rows)?;
        // SAFETY: the data belongs to this frame alone now, and `&mut self` is the only way to it.
        Some(unsafe { std::slice::from_raw_parts_mut(slice.as_ptr().cast_mut(), slice.len()) })
    }

    /// Interleaved 32-bit float stereo samples (`AV_SAMPLE_FMT_FLT`), `None` for any other sound.
    pub fn stereo(&self) -> Option<&[f32]> {
        let f = self.raw();
        if f.format != sys::AV_SAMPLE_FMT_FLT || f.ch_layout.nb_channels != 2 || f.data[0].is_null() {
            return None;
        }
        // SAFETY: packed float stereo holds two floats a sample, aligned by FFmpeg's allocator.
        Some(unsafe { std::slice::from_raw_parts(f.data[0].cast(), self.samples() * 2) })
    }

    /// [`Self::stereo`] to write.
    pub fn stereo_mut(&mut self) -> Option<&mut [f32]> {
        // SAFETY: as in `plane_mut`.
        if unsafe { sys::av_frame_make_writable(self.as_ptr()) } < 0 {
            return None;
        }
        let slice = self.stereo()?;
        // SAFETY: as in `plane_mut`.
        Some(unsafe { std::slice::from_raw_parts_mut(slice.as_ptr().cast_mut(), slice.len()) })
    }

    /// Fills planar float stereo (`AV_SAMPLE_FMT_FLTP`, each channel in a plane of its own) from interleaved samples.
    pub fn fill_planar(&mut self, interleaved: &[f32]) {
        let f = self.raw();
        assert!(f.format == sys::AV_SAMPLE_FMT_FLTP && f.ch_layout.nb_channels == 2 && interleaved.len() == self.samples() * 2);
        // SAFETY: each plane has `samples` floats, and the frame's buffer is its own (`Frame::audio`).
        let (left, right) = unsafe {
            (std::slice::from_raw_parts_mut(f.data[0].cast::<f32>(), self.samples()), std::slice::from_raw_parts_mut(f.data[1].cast::<f32>(), self.samples()))
        };
        for (i, pair) in interleaved.as_chunks::<2>().0.iter().enumerate() {
            left[i] = pair[0];
            right[i] = pair[1];
        }
    }

    /// The pixel's shape, 1:1 when unknown.
    pub fn sample_aspect(&self) -> Rational {
        let r = Rational::from(self.raw().sample_aspect_ratio);
        if r.is_positive() { r } else { Rational::new(1, 1) }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let mut p = self.as_ptr();
        // SAFETY: frees the frame this owns.
        unsafe { sys::av_frame_free(&mut p) }
    }
}

/// A piece of compressed data (`AVPacket`).
pub struct Packet(NonNull<sys::AVPacket>);

// SAFETY: as for `Frame`.
unsafe impl Send for Packet {}

impl Packet {
    pub fn new() -> Result<Self> {
        // SAFETY: allocates, or gives null.
        NonNull::new(unsafe { sys::av_packet_alloc() }).map(Self).ok_or_else(|| Error::new("out of memory"))
    }

    pub(crate) fn as_ptr(&self) -> *mut sys::AVPacket {
        self.0.as_ptr()
    }

    pub(crate) fn clear(&mut self) {
        // SAFETY: a valid packet.
        unsafe { sys::av_packet_unref(self.as_ptr()) }
    }

    pub fn stream(&self) -> usize {
        // SAFETY: a valid packet.
        unsafe { self.0.as_ref().stream_index.max(0) as usize }
    }

    /// The presentation time in the stream's time base ([`NO_PTS`] when there is none).
    pub fn pts(&self) -> i64 {
        // SAFETY: a valid packet.
        unsafe { self.0.as_ref().pts }
    }

    pub fn is_key(&self) -> bool {
        // SAFETY: a valid packet.
        unsafe { self.0.as_ref().flags & sys::AV_PKT_FLAG_KEY as i32 != 0 }
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        let mut p = self.as_ptr();
        // SAFETY: frees the packet this owns.
        unsafe { sys::av_packet_free(&mut p) }
    }
}
