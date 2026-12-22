use crate::error::check;
use crate::{sys, Error, Frame, Result};
use std::ptr;

/// Converts pictures between pixel formats and sizes (libswscale). Keeps its tables while the formats and sizes stay.
pub struct Scaler {
    context: *mut sys::SwsContext,
    key: Option<Key>,
}

/// `SwsFlags`: `SWS_BILINEAR` and `SWS_BICUBIC`.
const BILINEAR: i32 = 1 << 1;
const BICUBIC: i32 = 1 << 2;

/// The formats, sizes and colours a context was made for.
type Key = (i32, u32, u32, i32, u32, u32, i32, i32, bool);

// SAFETY: the context is used by one thread at a time, through `&mut self`.
unsafe impl Send for Scaler {}

impl Default for Scaler {
    fn default() -> Self {
        Self { context: ptr::null_mut(), key: None }
    }
}

impl Scaler {
    /// `source` in `format` at `width` x `height`, keeping its time. `smooth` scales with a bicubic filter rather than the
    /// faster bilinear one.
    pub fn convert(&mut self, source: &Frame, format: sys::AVPixelFormat, width: u32, height: u32, smooth: bool) -> Result<Frame> {
        let mut out = Frame::video(format, width, height)?;
        self.convert_into(source, &mut out, smooth)?;
        Ok(out)
    }

    /// [`Self::convert`] into a picture the caller has.
    pub fn convert_into(&mut self, source: &Frame, out: &mut Frame, smooth: bool) -> Result<()> {
        let key = (source.format(), source.width(), source.height(), out.format(), out.width(), out.height(), source.color_space(), source.color_range(), smooth);
        // SAFETY: every size and format is the frames' own, and FFmpeg gives null for a conversion it can't do.
        unsafe {
            if self.key != Some(key) {
                self.free();
                let flags = if smooth { BICUBIC } else { BILINEAR };
                self.context = sys::sws_getContext(
                    key.1 as i32, key.2 as i32, key.0, key.4 as i32, key.5 as i32, key.3, flags, ptr::null_mut(), ptr::null_mut(), ptr::null(),
                );
                if self.context.is_null() {
                    return Err(Error::new("FFmpeg can't convert this picture format"));
                }
                // The matrix and range of the source, which swscale would take for BT.601 limited. A converted picture
                // keeps the source's matrix; an RGB one has no matrix.
                let matrix = sys::sws_getCoefficients(coefficients(source.color_space(), source.height()));
                let full = |f: &Frame| i32::from(f.color_range() == sys::AVCOL_RANGE_JPEG);
                sys::sws_setColorspaceDetails(self.context, matrix, full(source), matrix, full(source), 0, 1 << 16, 1 << 16);
                self.key = Some(key);
            }
            sys::av_frame_copy_props(out.as_ptr(), source.as_ptr());
            let (s, d) = (&*source.as_ptr(), &*out.as_ptr());
            check(
                "converting a picture",
                sys::sws_scale(self.context, s.data.as_ptr().cast(), s.linesize.as_ptr(), 0, s.height, d.data.as_ptr(), d.linesize.as_ptr()),
            )?;
        }
        Ok(())
    }

    fn free(&mut self) {
        // SAFETY: frees the context this owns; null is fine.
        unsafe { sys::sws_freeContext(self.context) };
        self.context = ptr::null_mut();
        self.key = None;
    }
}

/// swscale's number for a colour matrix. An unknown one is BT.709 for HD pictures and BT.601 for smaller ones, as players
/// take it.
fn coefficients(space: sys::AVColorSpace, height: u32) -> i32 {
    (match space {
        sys::AVCOL_SPC_BT709 => sys::SWS_CS_ITU709,
        sys::AVCOL_SPC_BT2020_NCL | sys::AVCOL_SPC_BT2020_CL => sys::SWS_CS_BT2020,
        sys::AVCOL_SPC_SMPTE170M | sys::AVCOL_SPC_BT470BG => sys::SWS_CS_ITU601,
        sys::AVCOL_SPC_SMPTE240M => sys::SWS_CS_SMPTE240M,
        _ if height >= 720 => sys::SWS_CS_ITU709,
        _ => sys::SWS_CS_ITU601,
    }) as i32
}

impl Drop for Scaler {
    fn drop(&mut self) {
        self.free();
    }
}
