use crate::error::check;
use crate::{sys, Error, Result, NO_PTS};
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
        Self::sound(format, rate, 2, samples)
    }

    /// A block of `samples` samples of `channels` channels with its own buffer.
    pub fn sound(format: sys::AVSampleFormat, rate: u32, channels: u8, samples: usize) -> Result<Self> {
        let frame = Self::new()?;
        // SAFETY: as in `video`.
        unsafe {
            let f = frame.as_ptr();
            (*f).format = format;
            (*f).sample_rate = rate as i32;
            (*f).nb_samples = samples as i32;
            sys::av_channel_layout_default(&mut (*f).ch_layout, channels.into());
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

    /// Ensures this frame owns an unshared writable buffer before writing into its planes in place.
    /// Zero-cost when no other reference exists; allocates a fresh backing buffer only if shared.
    pub fn make_writable(&mut self) -> Result<()> {
        // SAFETY: a valid frame this owns.
        check("making a picture writable", unsafe { sys::av_frame_make_writable(self.as_ptr()) }).map(|_| ())
    }

    /// Whether nothing else, such as an encoder, still reads its data.
    pub fn is_writable(&self) -> bool {
        // SAFETY: a valid frame this owns, whose reference counts are read.
        unsafe { sys::av_frame_is_writable(self.as_ptr()) > 0 }
    }

    pub fn color_space(&self) -> sys::AVColorSpace {
        self.raw().colorspace
    }

    pub fn color_range(&self) -> sys::AVColorRange {
        self.raw().color_range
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

    pub fn set_pts(&mut self, pts: i64) {
        // SAFETY: a valid frame this owns.
        unsafe { (*self.as_ptr()).pts = pts }
    }

    /// Makes a decoded picture one to encode: at `pts`, shown no longer than `longest`, and of the kind (key frame or
    /// not) that the encoder likes.
    pub fn renew(&mut self, pts: i64, longest: Option<i64>) {
        // SAFETY: a valid frame this owns.
        unsafe {
            let f = &mut *self.as_ptr();
            f.pts = pts;
            f.pict_type = sys::AV_PICTURE_TYPE_NONE;
            if let Some(longest) = longest {
                f.duration = f.duration.min(longest);
            }
        }
    }

    /// Whether its pixels are RGB, also by a palette.
    pub fn is_rgb(&self) -> bool {
        // SAFETY: null for a format FFmpeg doesn't know, and a description that is always there otherwise.
        unsafe {
            let d = sys::av_pix_fmt_desc_get(self.format());
            !d.is_null() && (*d).flags & u64::from(sys::AV_PIX_FMT_FLAG_RGB | sys::AV_PIX_FMT_FLAG_PAL) != 0
        }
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

    /// Fills a block from [`Self::sound`] with interleaved samples of its channels, in whichever format it has: 16-bit,
    /// 32-bit or float, interleaved or in planes. Whole numbers stop at the loudest there is.
    pub fn fill(&mut self, interleaved: &[f32]) {
        let f = self.raw();
        let (format, count, channels) = (f.format, self.samples(), f.ch_layout.nb_channels.max(1) as usize);
        assert_eq!(interleaved.len(), count * channels);
        let planar = matches!(format, sys::AV_SAMPLE_FMT_FLTP | sys::AV_SAMPLE_FMT_S16P | sys::AV_SAMPLE_FMT_S32P);
        let planes = if planar { channels } else { 1 };
        for (plane, &data) in f.data.iter().enumerate().take(planes) {
            let samples = interleaved.iter().skip(plane).step_by(planes).copied();
            let length = count * channels / planes;
            // SAFETY: the frame's buffer is its own and holds `length` samples of its format in each of its planes.
            unsafe {
                match format {
                    sys::AV_SAMPLE_FMT_FLT | sys::AV_SAMPLE_FMT_FLTP => std::slice::from_raw_parts_mut(data.cast::<f32>(), length).iter_mut().zip(samples).for_each(|(to, s)| *to = s),
                    sys::AV_SAMPLE_FMT_S16 | sys::AV_SAMPLE_FMT_S16P => std::slice::from_raw_parts_mut(data.cast::<i16>(), length).iter_mut().zip(samples).for_each(|(to, s)| *to = (s * 32_768.0).round() as i16),
                    // Of 24 bits, which is what a float has.
                    sys::AV_SAMPLE_FMT_S32 | sys::AV_SAMPLE_FMT_S32P => std::slice::from_raw_parts_mut(data.cast::<i32>(), length).iter_mut().zip(samples).for_each(|(to, s)| *to = ((f64::from(s) * 8_388_608.0).round() as i32).clamp(-8_388_608, 8_388_607) << 8),
                    _ => panic!("sound in format {format} can't be filled"),
                }
            }
        }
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

    /// When it is shown or heard, if it says, and for how long (0 when it doesn't say), in the stream's time base.
    pub fn time(&self) -> (Option<i64>, i64) {
        // SAFETY: a valid packet.
        let p = unsafe { self.0.as_ref() };
        ((p.pts != NO_PTS).then_some(p.pts), p.duration)
    }

    pub fn data(&self) -> &[u8] {
        // SAFETY: a valid packet has `size` bytes at `data`, or none.
        unsafe {
            let p = self.0.as_ref();
            if p.data.is_null() { &[] } else { std::slice::from_raw_parts(p.data, p.size.max(0) as usize) }
        }
    }

    /// Makes it one with a copy of `data`, shown at `at` for `length`.
    pub fn hold(&mut self, data: &[u8], at: i64, length: i64) -> Result<()> {
        self.clear();
        let size = i32::try_from(data.len()).map_err(|_| Error::new("too much data for a packet"))?;
        // SAFETY: an empty packet, which gets room for `size` bytes of its own.
        unsafe {
            check("making a packet", sys::av_new_packet(self.as_ptr(), size))?;
            let p = &mut *self.as_ptr();
            std::ptr::copy_nonoverlapping(data.as_ptr(), p.data, data.len());
            (p.pts, p.dts, p.duration) = (at, at, length);
            p.flags |= sys::AV_PKT_FLAG_KEY as i32;
        }
        Ok(())
    }

    /// Raw packet flags (`AV_PKT_FLAG_*`).
    pub fn flags(&self) -> i32 {
        // SAFETY: a valid packet.
        unsafe { self.0.as_ref().flags }
    }

    /// When it must be decoded, if it says.
    pub fn decode_time(&self) -> Option<i64> {
        // SAFETY: a valid packet.
        let dts = unsafe { self.0.as_ref() }.dts;
        (dts != NO_PTS).then_some(dts)
    }

    pub fn set_times(&mut self, shown: Option<i64>, decoded: i64) {
        // SAFETY: a valid packet this owns.
        unsafe {
            (*self.as_ptr()).pts = shown.unwrap_or(NO_PTS);
            (*self.as_ptr()).dts = decoded;
        }
    }

    /// Whether decoding can begin with it.
    pub fn is_key(&self) -> bool {
        // SAFETY: a valid packet.
        unsafe { self.0.as_ref() }.flags & sys::AV_PKT_FLAG_KEY as i32 != 0
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        let mut p = self.as_ptr();
        // SAFETY: frees the packet this owns.
        unsafe { sys::av_packet_free(&mut p) }
    }
}
