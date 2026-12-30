use crate::error::{check, AGAIN, END};
use crate::input::{file_url, Dictionary};
use crate::{sys, D3d11Frames, Error, Frame, Input, Packet, Rational, Result, Upload};
use std::ffi::CString;
use std::path::Path;
use std::ptr::{self, NonNull};

/// What a video encoder is opened with.
#[derive(Clone, Debug)]
pub struct VideoSettings<'a> {
    pub width: u32,
    pub height: u32,
    pub frame_rate: Rational,
    pub format: sys::AVPixelFormat,
    /// Bits a second; 0 leaves it to `options` (a constant quality).
    pub bit_rate: u64,
    /// Frames between key frames; 0 leaves it to the encoder.
    pub key_interval: u32,
    /// The encoder's own options (`preset`, `crf`).
    pub options: &'a [(&'a str, String)],
}

/// What a sound encoder is opened with.
#[derive(Clone, Copy, Debug)]
pub struct AudioSettings {
    pub sample_rate: u32,
    /// Bits a second; 0 leaves it to the encoder, as one that loses nothing takes what it needs.
    pub bit_rate: u64,
    /// One or two.
    pub channels: u8,
    /// How many bits of 32-bit samples count, for an encoder that loses nothing; 0 is all of them.
    pub bits: u8,
    /// The quality on the encoder's own scale, instead of a bit rate.
    pub quality: Option<u8>,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { sample_rate: 48_000, bit_rate: 0, channels: 2, bits: 0, quality: None }
    }
}

/// Turns frames into packets.
pub struct Encoder(NonNull<sys::AVCodecContext>);

// SAFETY: the context is used by one thread at a time, through `&mut self`.
unsafe impl Send for Encoder {}

impl Encoder {
    fn new(name: &str) -> Result<(Self, *const sys::AVCodec)> {
        crate::init()?;
        let c_name = CString::new(name).map_err(|_| Error::new("an encoder's name has a NUL character"))?;
        // SAFETY: a NUL-terminated name; null when there is no such encoder.
        unsafe {
            let codec = sys::avcodec_find_encoder_by_name(c_name.as_ptr());
            if codec.is_null() {
                return Err(Error::new(format!("FFmpeg has no {name} encoder")));
            }
            NonNull::new(sys::avcodec_alloc_context3(codec)).map(|c| (Self(c), codec)).ok_or_else(|| Error::new("out of memory"))
        }
    }

    /// Opens the video encoder `name` (`libx264`, `h264_nvenc`) for a file in `output`'s format. Pictures are BT.709 in the
    /// limited range, and frame `n` has the time `n`.
    pub fn video(name: &str, output: &Output, s: &VideoSettings) -> Result<Self> {
        Self::open_video(name, output, s, None, None)
    }

    /// [`Self::video`] for pictures that `upload` has put in a graphics card's memory (`h264_vaapi`).
    pub fn video_uploaded(name: &str, output: &Output, s: &VideoSettings, upload: &Upload) -> Result<Self> {
        Self::open_video(name, output, &VideoSettings { format: sys::AV_PIX_FMT_VAAPI, ..s.clone() }, None, Some(upload.frames()))
    }

    /// [`Self::video`] for pictures from `frames`, which stay on the graphics card (`h264_nvenc`, `h264_amf`).
    pub fn video_on_d3d11(name: &str, output: &Output, s: &VideoSettings, frames: &D3d11Frames) -> Result<Self> {
        Self::open_video(name, output, &VideoSettings { format: sys::AV_PIX_FMT_D3D11, ..s.clone() }, None, Some(frames.as_ptr()))
    }

    /// [`Self::video`] for pictures like `like`: of its size, format, colours and pixel shape, with times in `time_base`.
    pub fn video_like(name: &str, output: &Output, s: &VideoSettings, like: &Frame, time_base: Rational) -> Result<Self> {
        let s = VideoSettings { width: like.width(), height: like.height(), format: like.format(), ..s.clone() };
        Self::open_video(name, output, &s, Some((like, time_base)), None)
    }

    fn open_video(name: &str, output: &Output, s: &VideoSettings, like: Option<(&Frame, Rational)>, on_card: Option<*mut sys::AVBufferRef>) -> Result<Self> {
        let (encoder, codec) = Self::new(name)?;
        if (name.ends_with("_qsv") || name.ends_with("_vaapi")) && !crate::load::has_va_api() {
            return Err(Error::new(format!("{name} needs VA-API's libraries")));
        }
        let mut options = Dictionary::default();
        for (key, value) in s.options {
            options.set(key, value)?;
        }
        let c = encoder.0.as_ptr();
        // SAFETY: a fresh context; `avcodec_open2` checks every setting.
        unsafe {
            (*c).width = s.width as i32;
            (*c).height = s.height as i32;
            (*c).time_base = s.frame_rate.inverse().into();
            (*c).framerate = s.frame_rate.into();
            (*c).sample_aspect_ratio = Rational::new(1, 1).into();
            (*c).pix_fmt = s.format;
            if let Some(frames) = on_card {
                // The encoder frees this reference with itself.
                (*c).hw_frames_ctx = sys::av_buffer_ref(frames);
            }
            (*c).bit_rate = s.bit_rate as i64;
            if s.key_interval > 0 {
                (*c).gop_size = s.key_interval as i32;
            }
            let d = sys::av_pix_fmt_desc_get(s.format);
            if let Some((frame, time_base)) = like {
                let f = &*frame.as_ptr();
                (*c).time_base = time_base.into();
                if Rational::from(f.sample_aspect_ratio).is_positive() {
                    (*c).sample_aspect_ratio = f.sample_aspect_ratio;
                }
                // RGB's own matrix is none for pictures that were converted from it.
                (*c).colorspace = if f.colorspace == sys::AVCOL_SPC_RGB && !frame.is_rgb() { sys::AVCOL_SPC_UNSPECIFIED } else { f.colorspace };
                (*c).color_primaries = f.color_primaries;
                (*c).color_trc = f.color_trc;
                (*c).color_range = f.color_range;
            } else if !d.is_null() && (*d).flags & u64::from(sys::AV_PIX_FMT_FLAG_RGB | sys::AV_PIX_FMT_FLAG_PAL) == 0 {
                (*c).colorspace = sys::AVCOL_SPC_BT709;
                (*c).color_primaries = sys::AVCOL_PRI_BT709;
                (*c).color_trc = sys::AVCOL_TRC_BT709;
                (*c).color_range = sys::AVCOL_RANGE_MPEG;
            }
            output.prepare(c);
            check(&format!("opening {name}"), sys::avcodec_open2(c, codec, &mut options.0))?;
        }
        Ok(encoder)
    }

    /// Opens the sound encoder `name` (`aac`).
    pub fn audio(name: &str, output: &Output, format: sys::AVSampleFormat, s: AudioSettings) -> Result<Self> {
        let (encoder, codec) = Self::new(name)?;
        let c = encoder.0.as_ptr();
        // SAFETY: as in `video`.
        unsafe {
            (*c).sample_fmt = format;
            (*c).sample_rate = s.sample_rate as i32;
            (*c).bit_rate = if name == "aac" { s.bit_rate.min(most_aac(&s)) } else { s.bit_rate } as i64;
            if let Some(quality) = s.quality {
                (*c).flags |= sys::AV_CODEC_FLAG_QSCALE as i32;
                (*c).global_quality = i32::from(quality) * sys::FF_QP2LAMBDA as i32;
            }
            (*c).time_base = Rational::new(1, s.sample_rate as i32).into();
            (*c).bits_per_raw_sample = s.bits.into();
            sys::av_channel_layout_default(&mut (*c).ch_layout, s.channels.into());
            output.prepare(c);
            check(&format!("opening {name}"), sys::avcodec_open2(c, codec, ptr::null_mut()))?;
        }
        Ok(encoder)
    }

    /// Whether FFmpeg has the encoder `name`. It can still refuse to open, as one for a graphics card that isn't there.
    pub fn exists(name: &str) -> bool {
        Self::new(name).is_ok()
    }

    /// The names of the pixel formats the encoder `name` takes, those of graphics cards' own memory left out.
    pub fn pixel_formats(name: &str) -> Result<Vec<String>> {
        let (_, codec) = Self::new(name)?;
        let (mut formats, mut count) = (ptr::null(), 0);
        // SAFETY: FFmpeg gives `count` formats that live as long as the library, or null for any format.
        unsafe {
            check("reading the encoder's formats", sys::avcodec_get_supported_config(ptr::null(), codec, sys::AV_CODEC_CONFIG_PIX_FORMAT, 0, &mut formats, &mut count))?;
            if formats.is_null() {
                return Ok(Vec::new());
            }
            let formats = std::slice::from_raw_parts(formats.cast::<sys::AVPixelFormat>(), count.max(0) as usize);
            let described = formats.iter().map(|&f| sys::av_pix_fmt_desc_get(f)).filter(|d| !d.is_null());
            let in_memory = described.filter(|d| (**d).flags & u64::from(sys::AV_PIX_FMT_FLAG_HWACCEL) == 0);
            Ok(in_memory.map(|d| std::ffi::CStr::from_ptr((*d).name).to_string_lossy().into_owned()).collect())
        }
    }

    /// How many samples each sound frame must have, or `None` when any number will do.
    pub fn frame_size(&self) -> Option<usize> {
        // SAFETY: an open context.
        let size = unsafe { self.0.as_ref().frame_size };
        (size > 0).then_some(size as usize)
    }

    pub fn time_base(&self) -> Rational {
        // SAFETY: an open context.
        unsafe { self.0.as_ref().time_base.into() }
    }

    /// Encodes a frame (`None` ends the stream) and writes the packets that come out to `stream` of `output`.
    pub fn encode(&mut self, frame: Option<&Frame>, output: &mut Output, stream: usize) -> Result<()> {
        let c = self.0.as_ptr();
        let frame = frame.map_or(ptr::null_mut(), Frame::as_ptr);
        // SAFETY: an open context, and a valid frame or null. Some encoders read a constant quality from each frame.
        unsafe {
            if !frame.is_null() && (*c).flags & sys::AV_CODEC_FLAG_QSCALE as i32 != 0 {
                (*frame).quality = (*c).global_quality;
            }
        }
        let mut packet = Packet::new()?;
        // SAFETY: an open context, and a valid frame or null.
        check("encoding", unsafe { sys::avcodec_send_frame(c, frame) })?;
        loop {
            // SAFETY: an open context and an empty packet.
            match unsafe { sys::avcodec_receive_packet(c, packet.as_ptr()) } {
                AGAIN | END => return Ok(()),
                code => check("encoding", code)?,
            };
            output.write(&mut packet, stream, self.time_base())?;
        }
    }
}

/// The most bits a second FFmpeg 9.1's AAC encoder gets: with more than about 3700 for each frame of 1024 samples it never
/// comes back from some sound in one channel.
fn most_aac(s: &AudioSettings) -> u64 {
    const FRAME: u64 = 3000;
    if s.channels == 1 { FRAME * u64::from(s.sample_rate) / 1024 } else { u64::MAX }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let mut p = self.0.as_ptr();
        // SAFETY: frees the context this owns.
        unsafe { sys::avcodec_free_context(&mut p) }
    }
}

/// A media file being written: add its streams, [`Self::begin`], write, [`Self::finish`].
pub struct Output {
    context: NonNull<sys::AVFormatContext>,
    begun: bool,
    /// The last decoding time of each stream that is copied, in its time base.
    copied: Vec<Option<i64>>,
}

// SAFETY: the context is used by one thread at a time, through `&mut self`.
unsafe impl Send for Output {}

impl Output {
    /// Creates the file in the container `format` (`mp4`).
    pub fn create(path: &Path, format: &str) -> Result<Self> {
        Self::create_in(path, Some(format))
    }

    /// Creates the file in the container its extension stands for.
    pub fn create_by_name(path: &Path) -> Result<Self> {
        Self::create_in(path, None)
    }

    fn create_in(path: &Path, format: Option<&str>) -> Result<Self> {
        crate::init()?;
        let url = file_url(path)?;
        let format = format.map(CString::new).transpose().map_err(|_| Error::new("a format's name has a NUL character"))?;
        let format = format.as_ref().map_or(ptr::null(), |f| f.as_ptr());
        let mut made = ptr::null_mut();
        // SAFETY: NUL-terminated names; on failure `made` stays null.
        unsafe {
            check("creating the file", sys::avformat_alloc_output_context2(&mut made, ptr::null(), format, url.as_ptr()))?;
            let context = NonNull::new(made).ok_or_else(|| Error::new("out of memory"))?;
            let output = Self { context, begun: false, copied: Vec::new() };
            check("creating the file", sys::avio_open2(&mut (*context.as_ptr()).pb, url.as_ptr(), sys::AVIO_FLAG_WRITE as i32, ptr::null(), ptr::null_mut()))?;
            Ok(output)
        }
    }

    /// A container that is written nowhere, to try an encoder with.
    pub fn nowhere() -> Result<Self> {
        crate::init()?;
        let mut made = ptr::null_mut();
        // SAFETY: a NUL-terminated name; on failure `made` stays null. This container has no file to open.
        check("making a container", unsafe { sys::avformat_alloc_output_context2(&mut made, ptr::null(), c"null".as_ptr(), ptr::null()) })?;
        let context = NonNull::new(made).ok_or_else(|| Error::new("out of memory"))?;
        Ok(Self { context, begun: false, copied: Vec::new() })
    }

    /// FFmpeg's name of the container (`mp4`).
    pub fn format(&self) -> &str {
        // SAFETY: a context has its format, whose name is a string that lives as long as the library.
        unsafe { std::ffi::CStr::from_ptr((*self.context.as_ref().oformat).name) }.to_str().unwrap_or_default()
    }

    /// Settings an encoder needs for this container.
    unsafe fn prepare(&self, encoder: *mut sys::AVCodecContext) {
        // SAFETY: both contexts are valid.
        unsafe {
            if (*self.context.as_ref().oformat).flags & sys::AVFMT_GLOBALHEADER as i32 != 0 {
                (*encoder).flags |= sys::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
            }
        }
    }

    /// Adds a stream for what `encoder` makes and gives its index.
    pub fn add(&mut self, encoder: &Encoder) -> Result<usize> {
        let c = encoder.0.as_ptr();
        // SAFETY: a context that has not begun, and an open encoder.
        unsafe {
            let stream = sys::avformat_new_stream(self.context.as_ptr(), ptr::null());
            if stream.is_null() {
                return Err(Error::new("out of memory"));
            }
            check("adding a stream", sys::avcodec_parameters_from_context((*stream).codecpar, c))?;
            (*stream).time_base = (*c).time_base;
            (*stream).avg_frame_rate = (*c).framerate;
            let aspect = Rational::from((*c).sample_aspect_ratio);
            if aspect.is_positive() && aspect.num != aspect.den {
                (*stream).sample_aspect_ratio = (*c).sample_aspect_ratio;
            }
            // The tag QuickTime and Apple's players know HEVC by.
            if (*(*stream).codecpar).codec_id == sys::AV_CODEC_ID_HEVC {
                (*(*stream).codecpar).codec_tag = u32::from_le_bytes(*b"hvc1");
            }
            Ok((*stream).index as usize)
        }
    }

    /// Adds a stream for the packets of one of `input`'s, which [`Self::copy`] writes as they are, and gives its index.
    pub fn add_copy(&mut self, input: &Input, stream: usize) -> Result<usize> {
        let from = input.raw_stream(stream).ok_or_else(|| Error::new("the file has no such stream"))?;
        // SAFETY: a context that has not begun, and a stream of an open file, whose parameters FFmpeg copies.
        unsafe {
            let to = sys::avformat_new_stream(self.context.as_ptr(), ptr::null());
            if to.is_null() {
                return Err(Error::new("out of memory"));
            }
            check("adding a stream", sys::avcodec_parameters_copy((*to).codecpar, from.codecpar))?;
            // The name of the codec in the file, when this container knows it by the same or has none for it. Otherwise the
            // container gives its own.
            let (id, tag) = ((*from.codecpar).codec_id, (*from.codecpar).codec_tag);
            let tags = (*self.context.as_ref().oformat).codec_tag;
            let mut other = 0;
            let known = tags.is_null() || sys::av_codec_get_id(tags, tag) == id || sys::av_codec_get_tag2(tags, id, &mut other) == 0;
            (*(*to).codecpar).codec_tag = if known { tag } else { 0 };
            (*to).time_base = from.time_base;
            (*to).avg_frame_rate = from.avg_frame_rate;
            (*to).r_frame_rate = from.r_frame_rate;
            (*to).sample_aspect_ratio = from.sample_aspect_ratio;
            Ok((*to).index as usize)
        }
    }

    /// Adds a stream of subtitles that are plain text (`AV_CODEC_ID_SUBRIP`, `AV_CODEC_ID_WEBVTT`), with times in
    /// `time_base`, for [`Self::copy`].
    pub fn add_text(&mut self, codec: sys::AVCodecID, time_base: Rational) -> Result<usize> {
        // SAFETY: a context that has not begun.
        unsafe {
            let stream = sys::avformat_new_stream(self.context.as_ptr(), ptr::null());
            if stream.is_null() {
                return Err(Error::new("out of memory"));
            }
            (*(*stream).codecpar).codec_type = sys::AVMEDIA_TYPE_SUBTITLE;
            (*(*stream).codecpar).codec_id = codec;
            (*stream).time_base = time_base.into();
            Ok((*stream).index as usize)
        }
    }

    /// Takes over what `input` says about its stream `from` (its language, whether it is the default) for the stream `to`.
    /// Before [`Self::begin`].
    pub fn describe(&mut self, to: usize, input: &Input, from: usize) -> Result<()> {
        let Some(source) = input.raw_stream(from) else { return Ok(()) };
        // SAFETY: `to` is a stream `add` or `add_copy` gave; FFmpeg copies the entries.
        unsafe {
            let stream = *self.context.as_ref().streams.add(to);
            (*stream).disposition = source.disposition;
            check("copying the tags", sys::av_dict_copy(&mut (*stream).metadata, input.entries(Some(from)), 0)).map(|_| ())
        }
    }

    /// Takes over the file's own tags, except when it was made. Before [`Self::begin`].
    pub fn copy_file_tags(&mut self, input: &Input) -> Result<()> {
        // SAFETY: a context that has not begun; FFmpeg copies the entries, and a null value removes one.
        unsafe {
            let tags = &mut (*self.context.as_ptr()).metadata;
            check("copying the tags", sys::av_dict_copy(tags, input.entries(None), 0))?;
            check("copying the tags", sys::av_dict_set(tags, c"creation_time".as_ptr(), ptr::null(), 0)).map(|_| ())
        }
    }

    /// Takes over the file's chapters. Before [`Self::begin`].
    pub fn copy_chapters(&mut self, input: &Input) -> Result<()> {
        let chapters = input.chapters();
        // From where the first stream begins, as the streams' times are.
        let first = input.start().unwrap_or(0.0);
        // SAFETY: memory from FFmpeg's allocator, which it frees with the context, as it does the entries copied; every
        // chapter is whole before the context counts it.
        unsafe {
            let list = sys::av_malloc(size_of::<*mut sys::AVChapter>() * chapters.len().max(1)).cast::<*mut sys::AVChapter>();
            if list.is_null() {
                return Err(Error::new("out of memory"));
            }
            (*self.context.as_ptr()).chapters = list;
            for (i, from) in chapters.iter().enumerate() {
                let to = sys::av_malloc(size_of::<sys::AVChapter>()).cast::<sys::AVChapter>();
                if to.is_null() {
                    return Err(Error::new("out of memory"));
                }
                let shift = (first / Rational::from(from.time_base).as_f64()).round() as i64;
                to.write(sys::AVChapter { start: (from.start - shift).max(0), end: (from.end - shift).max(0), metadata: ptr::null_mut(), ..**from });
                list.add(i).write(to);
                (*self.context.as_ptr()).nb_chapters = i as u32 + 1;
                check("copying the chapters", sys::av_dict_copy(&mut (*to).metadata, from.metadata, 0))?;
            }
        }
        Ok(())
    }

    /// Takes over what `input` says about itself (title, artist). Before [`Self::begin`].
    pub fn copy_tags(&mut self, input: &Input) -> Result<()> {
        // SAFETY: a context that has not begun, and an open file, whose entries FFmpeg copies.
        unsafe {
            for tags in input.tags() {
                check("copying the tags", sys::av_dict_copy(&mut (*self.context.as_ptr()).metadata, tags, 0))?;
            }
        }
        Ok(())
    }

    /// Writes the file's header. `options` are the container's own (`movflags`).
    pub fn begin(&mut self, options: &[(&str, &str)]) -> Result<()> {
        let mut dictionary = Dictionary::default();
        for (key, value) in options {
            dictionary.set(key, value)?;
        }
        // SAFETY: a context with its file open.
        check("writing the file", unsafe { sys::avformat_write_header(self.context.as_ptr(), &mut dictionary.0) })?;
        self.begun = true;
        Ok(())
    }

    /// Writes a packet of a file, whose times are in `time_base`, to `stream`, which is one of [`Self::add_copy`]'s.
    /// Times that go backwards, which a container refuses, are put right.
    pub fn copy(&mut self, packet: &mut Packet, stream: usize, time_base: Rational) -> Result<()> {
        // SAFETY: the stream is one `add_copy` gave.
        let (to, strict) = unsafe {
            let c = self.context.as_ref();
            ((**c.streams.add(stream)).time_base, (*c.oformat).flags & sys::AVFMT_TS_NONSTRICT as i32 == 0)
        };
        // SAFETY: a valid packet.
        unsafe { sys::av_packet_rescale_ts(packet.as_ptr(), time_base.into(), to) };
        self.copied.resize(self.copied.len().max(stream + 1), None);
        let shown = packet.time().0;
        let mut decoded = packet.decode_time().or(shown).unwrap_or(0);
        if let Some(last) = self.copied[stream] {
            decoded = decoded.max(last + i64::from(strict));
        }
        self.copied[stream] = Some(decoded);
        packet.set_times(shown.map(|s| s.max(decoded)), decoded);
        self.write(packet, stream, to.into())
    }

    fn write(&mut self, packet: &mut Packet, stream: usize, time_base: Rational) -> Result<()> {
        // SAFETY: the stream is one `add` gave; FFmpeg takes the packet's data.
        unsafe {
            let s = *self.context.as_ref().streams.add(stream);
            sys::av_packet_rescale_ts(packet.as_ptr(), time_base.into(), (*s).time_base);
            (*packet.as_ptr()).stream_index = stream as i32;
            check("writing the file", sys::av_interleaved_write_frame(self.context.as_ptr(), packet.as_ptr())).map(|_| ())
        }
    }

    /// Writes the end of the file and closes it.
    pub fn finish(self) -> Result<()> {
        if self.begun {
            // SAFETY: a context whose header was written.
            check("finishing the file", unsafe { sys::av_write_trailer(self.context.as_ptr()) })?;
        }
        // SAFETY: closes the file; a full disk can show only here.
        check("closing the file", unsafe { sys::avio_closep(&mut (*self.context.as_ptr()).pb) }).map(|_| ())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: closes the file if it still is open and frees the context this owns.
        unsafe {
            sys::avio_closep(&mut (*self.context.as_ptr()).pb);
            sys::avformat_free_context(self.context.as_ptr());
        }
    }
}
