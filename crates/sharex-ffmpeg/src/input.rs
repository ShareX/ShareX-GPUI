use crate::error::{check, END};
use crate::{rescale, sys, Error, Packet, Rational, Result, NO_PTS};
use std::ffi::{CStr, CString};
use std::path::Path;
use std::ptr::{self, NonNull};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Video,
    Audio,
    Subtitle,
    Other,
}

/// What a stream of a file holds.
#[derive(Clone, Debug)]
pub struct Stream {
    pub index: usize,
    pub kind: Kind,
    /// FFmpeg's name of the codec (`h264`).
    pub codec: String,
    pub time_base: Rational,
    /// The first timestamp, in the time base; zero when unknown.
    pub start: i64,
    /// The length in seconds, when the stream or its file says. [`Input::length`] finds it out when neither does.
    pub duration: Option<f64>,
    pub width: u32,
    pub height: u32,
    /// The pixel's shape.
    pub sample_aspect: Rational,
    /// Clockwise turn to show the picture upright: 0, 90, 180 or 270.
    pub rotation: u32,
    pub frame_rate: Option<Rational>,
    /// How many pictures are decoded before the first is shown, as later ones build on them.
    pub delay: u32,
    /// A cover picture rather than a video.
    pub attached_picture: bool,
    pub sample_rate: u32,
    pub channels: u32,
}

/// An open media file.
pub struct Input {
    context: NonNull<sys::AVFormatContext>,
    streams: Vec<Stream>,
}

// SAFETY: the context is used by one thread at a time, through `&mut self`.
unsafe impl Send for Input {}

impl Input {
    /// Opens a file on this computer. A playlist in it can't make FFmpeg open anything over the network.
    pub fn open(path: &Path) -> Result<Self> {
        crate::init()?;
        let url = file_url(path)?;
        let mut options = Dictionary::default();
        options.set("protocol_whitelist", "file,crypto,data")?;
        let mut opened = ptr::null_mut();
        // SAFETY: a NUL-terminated name and a dictionary FFmpeg takes entries from; on failure `opened` stays null.
        check("opening the file", unsafe { sys::avformat_open_input(&mut opened, url.as_ptr(), ptr::null(), &mut options.0) })?;
        let context = NonNull::new(opened).ok_or_else(|| Error::new("the file could not be opened"))?;
        let mut input = Self { context, streams: Vec::new() };
        // SAFETY: an open context.
        check("reading the file", unsafe { sys::avformat_find_stream_info(context.as_ptr(), ptr::null_mut()) })?;
        // SAFETY: FFmpeg keeps `nb_streams` valid pointers in `streams`.
        input.streams = unsafe {
            let c = context.as_ref();
            (0..c.nb_streams as usize).map(|i| describe(&**c.streams.add(i), c)).collect()
        };
        Ok(input)
    }

    pub fn streams(&self) -> &[Stream] {
        &self.streams
    }

    /// When the first of the streams begins, in seconds: what the FFmpeg program and the Video trimmer count a place in the file from.
    pub fn start(&self) -> Option<f64> {
        // SAFETY: an open context.
        let start = unsafe { self.context.as_ref().start_time };
        (start != NO_PTS).then(|| start as f64 / f64::from(sys::AV_TIME_BASE))
    }

    /// The file's length in seconds, unless it is only a guess from its size.
    pub fn duration(&self) -> Option<f64> {
        // SAFETY: an open context.
        let context = unsafe { self.context.as_ref() };
        let known = context.duration != NO_PTS && context.duration > 0 && context.duration_estimation_method != sys::AVFMT_DURATION_FROM_BITRATE;
        known.then(|| context.duration as f64 / f64::from(sys::AV_TIME_BASE))
    }

    /// Bits a second of the whole file, when FFmpeg knows.
    pub fn bit_rate(&self) -> Option<u64> {
        // SAFETY: an open context.
        u64::try_from(unsafe { self.context.as_ref() }.bit_rate).ok().filter(|&b| b > 0)
    }

    /// The stream FFmpeg takes for the file's main one of `kind`, cover pictures left out.
    pub fn best(&self, kind: Kind) -> Option<&Stream> {
        let media = match kind {
            Kind::Video => sys::AVMEDIA_TYPE_VIDEO,
            Kind::Audio => sys::AVMEDIA_TYPE_AUDIO,
            Kind::Subtitle | Kind::Other => return None,
        };
        // SAFETY: an open context; no decoder is asked for.
        let index = unsafe { sys::av_find_best_stream(self.context.as_ptr(), media, -1, -1, ptr::null_mut(), 0) };
        let best = usize::try_from(index).ok().and_then(|i| self.streams.get(i)).filter(|s| !s.attached_picture);
        best.or_else(|| self.streams.iter().find(|s| s.kind == kind && !s.attached_picture))
    }

    /// The length of a stream in seconds. When the file doesn't say, as one a browser recorded or whose recording was broken
    /// off, it is read to its end, where it is left with only this stream. `None` when there is nothing in the stream.
    pub fn length(&mut self, stream: usize) -> Result<Option<f64>> {
        let Some(s) = self.streams.get(stream).cloned() else { return Ok(None) };
        if s.duration.is_some() {
            return Ok(s.duration);
        }
        self.keep_only(&[stream]);
        let mut packet = Packet::new()?;
        let frame = s.frame_rate.map_or(0.0, |r| 1.0 / r.as_f64());
        // Without times the lengths add up.
        let (mut end, mut sum) = (0f64, 0f64);
        // A file that breaks off ends there.
        while self.read(&mut packet).unwrap_or(false) {
            if packet.stream() != stream {
                continue;
            }
            let (time, length) = packet.time();
            let length = if length > 0 { length as f64 * s.time_base.as_f64() } else { frame };
            sum += length;
            let starts = time.map_or(sum - length, |t| (t - s.start) as f64 * s.time_base.as_f64());
            end = end.max(starts + length);
        }
        Ok((end > 0.0).then_some(end))
    }

    /// Makes the demuxer drop every stream but `keep`.
    pub fn keep_only(&mut self, keep: &[usize]) {
        for i in 0..self.streams.len() {
            let discard = if keep.contains(&i) { sys::AVDISCARD_DEFAULT } else { sys::AVDISCARD_ALL };
            // SAFETY: `i` is one of the context's streams.
            unsafe { (**self.context.as_ref().streams.add(i)).discard = discard };
        }
    }

    /// The next packet, or false at the end of the file.
    pub fn read(&mut self, packet: &mut Packet) -> Result<bool> {
        packet.clear();
        // SAFETY: an open context and an empty packet.
        match unsafe { sys::av_read_frame(self.context.as_ptr(), packet.as_ptr()) } {
            END => Ok(false),
            code => check("reading the file", code).map(|_| true),
        }
    }

    /// Moves to the key frame at or before `timestamp` (in the stream's time base), or to the first one after it.
    pub fn seek(&mut self, stream: usize, timestamp: i64) -> Result<()> {
        // SAFETY: an open context; FFmpeg checks the stream index.
        unsafe {
            if sys::av_seek_frame(self.context.as_ptr(), stream as i32, timestamp, sys::AVSEEK_FLAG_BACKWARD as i32) >= 0 {
                return Ok(());
            }
            check("seeking", sys::avformat_seek_file(self.context.as_ptr(), stream as i32, i64::MIN, timestamp, i64::MAX, 0)).map(|_| ())
        }
    }

    /// What the file says about itself: its own tags, and those of its sound, where some formats keep them.
    pub(crate) fn tags(&self) -> Vec<*const sys::AVDictionary> {
        // SAFETY: an open context, and the index of one of its streams.
        unsafe {
            let sound = self.best(Kind::Audio).map(|s| (**self.context.as_ref().streams.add(s.index)).metadata.cast_const());
            sound.into_iter().chain([self.context.as_ref().metadata.cast_const()]).filter(|t| !t.is_null()).collect()
        }
    }

    /// The entries of one stream (its language), or of the file (title, artist).
    pub(crate) fn entries(&self, stream: Option<usize>) -> *const sys::AVDictionary {
        // SAFETY: an open context, and the index is checked against its streams.
        unsafe {
            match stream {
                Some(i) if i < self.streams.len() => (**self.context.as_ref().streams.add(i)).metadata,
                Some(_) => ptr::null(),
                None => self.context.as_ref().metadata,
            }
        }
    }

    pub(crate) fn chapters(&self) -> Vec<&sys::AVChapter> {
        // SAFETY: FFmpeg keeps `nb_chapters` valid pointers in `chapters`, as long as the context.
        unsafe {
            let c = self.context.as_ref();
            (0..c.nb_chapters as usize).map(|i| &**c.chapters.add(i)).filter(|c| Rational::from(c.time_base).is_positive()).collect()
        }
    }

    pub(crate) fn raw_stream(&self, stream: usize) -> Option<&sys::AVStream> {
        // SAFETY: the index is checked against the context's streams, which live as long as it.
        (stream < self.streams.len()).then(|| unsafe { &**self.context.as_ref().streams.add(stream) })
    }

    pub(crate) fn parameters(&self, stream: usize) -> Option<*const sys::AVCodecParameters> {
        // SAFETY: the index is checked against the context's streams.
        (stream < self.streams.len()).then(|| unsafe { (**self.context.as_ref().streams.add(stream)).codecpar.cast_const() })
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        let mut context = self.context.as_ptr();
        // SAFETY: closes the context this owns.
        unsafe { sys::avformat_close_input(&mut context) }
    }
}

unsafe fn describe(s: &sys::AVStream, context: &sys::AVFormatContext) -> Stream {
    // SAFETY: a stream of an open file has its codec parameters.
    unsafe {
        let p = &*s.codecpar;
        let time_base = Rational::from(s.time_base);
        let micros = Rational::new(1, sys::AV_TIME_BASE as i32);
        let duration = if s.duration != NO_PTS && s.duration > 0 {
            Some(s.duration as f64 * time_base.as_f64())
        } else {
            (context.duration != NO_PTS && context.duration > 0).then(|| context.duration as f64 * micros.as_f64())
        };
        // Worked out from the file's size and the sound's first packets it can be far off.
        let duration = duration.filter(|_| context.duration_estimation_method != sys::AVFMT_DURATION_FROM_BITRATE);
        let rate = Rational::from(sys::av_guess_frame_rate((&raw const *context).cast_mut(), (&raw const *s).cast_mut(), ptr::null_mut()));
        let aspect = Rational::from(p.sample_aspect_ratio);
        Stream {
            index: s.index as usize,
            kind: match p.codec_type {
                sys::AVMEDIA_TYPE_VIDEO => Kind::Video,
                sys::AVMEDIA_TYPE_AUDIO => Kind::Audio,
                sys::AVMEDIA_TYPE_SUBTITLE => Kind::Subtitle,
                _ => Kind::Other,
            },
            codec: CStr::from_ptr(sys::avcodec_get_name(p.codec_id)).to_string_lossy().into_owned(),
            time_base,
            start: if s.start_time != NO_PTS {
                s.start_time
            } else if context.start_time != NO_PTS && time_base.is_positive() {
                rescale(context.start_time, micros, time_base)
            } else {
                0
            },
            duration,
            width: p.width.max(0) as u32,
            height: p.height.max(0) as u32,
            sample_aspect: if aspect.is_positive() { aspect } else { Rational::new(1, 1) },
            rotation: rotation(p),
            frame_rate: rate.is_positive().then_some(rate),
            delay: p.video_delay.max(0) as u32,
            attached_picture: s.disposition & sys::AV_DISPOSITION_ATTACHED_PIC as i32 != 0,
            sample_rate: p.sample_rate.max(0) as u32,
            channels: p.ch_layout.nb_channels.max(0) as u32,
        }
    }
}

/// The turn a phone's display matrix asks for, to the nearest quarter.
unsafe fn rotation(p: &sys::AVCodecParameters) -> u32 {
    // SAFETY: the side data list is the parameters' own; a display matrix is nine 32-bit numbers, checked here.
    unsafe {
        let data = sys::av_packet_side_data_get(p.coded_side_data, p.nb_coded_side_data, sys::AV_PKT_DATA_DISPLAYMATRIX);
        if data.is_null() || (*data).size < 36 {
            return 0;
        }
        // FFmpeg gives the counterclockwise turn of the picture.
        let degrees = -sys::av_display_rotation_get((*data).data.cast());
        if !degrees.is_finite() {
            return 0;
        }
        ((degrees / 90.0).round() as i32).rem_euclid(4) as u32 * 90
    }
}

/// `file:<path>`, so nothing in a file's name is read as another protocol.
pub(crate) fn file_url(path: &Path) -> Result<CString> {
    let text = path.to_str().ok_or_else(|| Error::new("the file's name is not valid Unicode"))?;
    CString::new(format!("file:{text}")).map_err(|_| Error::new("the file's name has a NUL character"))
}

/// Options for FFmpeg's functions (`AVDictionary`).
pub(crate) struct Dictionary(pub(crate) *mut sys::AVDictionary);

impl Default for Dictionary {
    fn default() -> Self {
        Self(ptr::null_mut())
    }
}

impl Dictionary {
    pub(crate) fn set(&mut self, key: &str, value: &str) -> Result<()> {
        let bad = |_| Error::new("an option has a NUL character");
        let (key, value) = (CString::new(key).map_err(bad)?, CString::new(value).map_err(bad)?);
        // SAFETY: NUL-terminated strings, which FFmpeg copies.
        check("setting an option", unsafe { sys::av_dict_set(&mut self.0, key.as_ptr(), value.as_ptr(), 0) }).map(|_| ())
    }
}

impl Drop for Dictionary {
    fn drop(&mut self) {
        // SAFETY: frees the entries this owns, if any; null is fine.
        unsafe { sys::av_dict_free(&mut self.0) }
    }
}
