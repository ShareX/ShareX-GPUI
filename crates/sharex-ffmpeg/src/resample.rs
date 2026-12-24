use crate::error::check;
use crate::{sys, Frame, Result};
use std::ptr;

/// Converts sound to interleaved 32-bit float at one rate (libswresample): stereo, unless it is asked for one channel.
pub struct Resampler {
    context: *mut sys::SwrContext,
    /// The format, rate, channel count and channel mask the context was made for.
    source: Option<(i32, u32, i32, u64)>,
    rate: u32,
    channels: u8,
}

// SAFETY: the context is used by one thread at a time, through `&mut self`.
unsafe impl Send for Resampler {}

impl Resampler {
    pub fn new(rate: u32) -> Self {
        Self::with_channels(rate, 2)
    }

    /// One that gives `channels`, one or two.
    pub fn with_channels(rate: u32, channels: u8) -> Self {
        Self { context: ptr::null_mut(), source: None, rate, channels }
    }

    /// Adds `frame`'s sound to `out`.
    pub fn push(&mut self, frame: &Frame, out: &mut Vec<f32>) -> Result<()> {
        // SAFETY: a decoded sound frame has its layout and `extended_data`; the output buffer's room is given.
        unsafe {
            let f = &*frame.as_ptr();
            let source = (f.format, frame.sample_rate(), f.ch_layout.nb_channels, if f.ch_layout.order == sys::AV_CHANNEL_ORDER_NATIVE { f.ch_layout.u.mask } else { 0 });
            if self.source != Some(source) {
                self.reset();
                let mut wanted: sys::AVChannelLayout = std::mem::zeroed();
                sys::av_channel_layout_default(&mut wanted, self.channels.into());
                // A file that doesn't name its channels gets the usual layout for their number.
                let mut layout: sys::AVChannelLayout = std::mem::zeroed();
                if f.ch_layout.order == sys::AV_CHANNEL_ORDER_UNSPEC {
                    sys::av_channel_layout_default(&mut layout, f.ch_layout.nb_channels);
                } else {
                    check("reading the sound's channels", sys::av_channel_layout_copy(&mut layout, &f.ch_layout))?;
                }
                let made = sys::swr_alloc_set_opts2(
                    &mut self.context, &wanted, sys::AV_SAMPLE_FMT_FLT, self.rate as i32, &layout, f.format, f.sample_rate, 0, ptr::null_mut(),
                );
                sys::av_channel_layout_uninit(&mut layout);
                check("converting sound", made)?;
                check("converting sound", sys::swr_init(self.context))?;
                self.source = Some(source);
            }
            self.convert(f.extended_data.cast(), f.nb_samples, frame.sample_rate(), out)
        }
    }

    /// Adds the last few samples the filter still holds, at the end of the stream.
    pub fn finish(&mut self, out: &mut Vec<f32>) -> Result<()> {
        if self.context.is_null() {
            return Ok(());
        }
        // SAFETY: no input asks for what is left.
        unsafe { self.convert(ptr::null(), 0, self.rate, out) }
    }

    unsafe fn convert(&mut self, data: *const *const u8, samples: i32, rate: u32, out: &mut Vec<f32>) -> Result<()> {
        // SAFETY: the caller gives data for `samples` samples; the output has the room it says.
        unsafe {
            let waiting = sys::swr_get_delay(self.context, i64::from(rate.max(1)));
            let room = ((waiting + i64::from(samples)) * i64::from(self.rate) / i64::from(rate.max(1)) + 32).max(32) as usize;
            let start = out.len();
            let channels = usize::from(self.channels);
            out.resize(start + room * channels, 0.0);
            let target = [out.as_mut_ptr().add(start).cast::<u8>()];
            let made = sys::swr_convert(self.context, target.as_ptr().cast(), room as i32, data.cast(), samples);
            out.truncate(start + made.max(0) as usize * channels);
            check("converting sound", made).map(|_| ())
        }
    }

    /// Forgets what it holds, after a seek.
    pub fn reset(&mut self) {
        // SAFETY: frees the context this owns; null is fine.
        unsafe { sys::swr_free(&mut self.context) };
        self.source = None;
    }
}

impl Drop for Resampler {
    fn drop(&mut self) {
        self.reset();
    }
}
