use crate::error::check;
use crate::{sys, Error, Frame, Result};
use std::ptr;

/// Converts pictures between pixel formats and sizes (libswscale). Keeps its tables while the formats and sizes stay.
pub struct Scaler {
    context: *mut sys::SwsContext,
    key: Option<Key>,
}

/// `SwsFlags`: `SWS_BILINEAR`.
const BILINEAR: i32 = 1 << 1;

/// Extra readable bytes required past the end of an input image plane for `sws_scale`
/// (pinned FFmpeg `libavutil/frame.h`: `swscale` can read up to 16 bytes beyond the planes).
pub const SWSCALE_INPUT_PADDING: usize = 16;

/// The formats, sizes and colours a context was made for.
type Key = (i32, u32, u32, i32, u32, u32, i32, i32);

// SAFETY: the context is used by one thread at a time, through `&mut self`.
unsafe impl Send for Scaler {}

impl Default for Scaler {
    fn default() -> Self {
        Self { context: ptr::null_mut(), key: None }
    }
}

impl Scaler {
    /// `source` in `format` at `width` x `height`, keeping its time.
    pub fn convert(&mut self, source: &Frame, format: sys::AVPixelFormat, width: u32, height: u32) -> Result<Frame> {
        let out = Frame::video(format, width, height)?;
        let key = (source.format(), source.width(), source.height(), format, width, height, source.color_space(), source.color_range());
        // SAFETY: every size and format is the frames' own, and FFmpeg gives null for a conversion it can't do.
        unsafe {
            self.ensure_context(key)?;
            sys::av_frame_copy_props(out.as_ptr(), source.as_ptr());
            let (s, d) = (&*source.as_ptr(), &*out.as_ptr());
            check(
                "converting a picture",
                sys::sws_scale(self.context, s.data.as_ptr().cast(), s.linesize.as_ptr(), 0, s.height, d.data.as_ptr(), d.linesize.as_ptr()),
            )?;
        }
        Ok(out)
    }

    /// Converts tightly packed BGRA bytes (BT.709, limited range) directly into `format` without an intermediate copy.
    ///
    /// Callers must supply at least [`SWSCALE_INPUT_PADDING`] readable bytes after the last pixel row
    /// because `sws_scale` can read up to 16 bytes beyond the input plane.
    pub fn convert_bgra_bytes(
        &mut self,
        bgra: &[u8],
        src_width: u32,
        src_height: u32,
        format: sys::AVPixelFormat,
        width: u32,
        height: u32,
    ) -> Result<Frame> {
        let stride = src_width.checked_mul(4).and_then(|r| i32::try_from(r).ok()).ok_or_else(|| Error::new("picture stride overflow"))?;
        let image_bytes = (stride as usize).checked_mul(src_height as usize).ok_or_else(|| Error::new("picture size overflow"))?;
        let needed = image_bytes.checked_add(SWSCALE_INPUT_PADDING).ok_or_else(|| Error::new("picture size overflow"))?;
        if bgra.len() < needed {
            return Err(Error::new("the picture is smaller than the padded video buffer"));
        }
        let mut out = Frame::video(format, width, height)?;
        out.set_color(sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG);
        let key = (sys::AV_PIX_FMT_BGRA, src_width, src_height, format, width, height, sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG);
        let src_data: [*const u8; 4] = [bgra.as_ptr(), ptr::null(), ptr::null(), ptr::null()];
        let src_linesize: [i32; 4] = [stride, 0, 0, 0];
        // SAFETY: `bgra` holds at least `stride * src_height + SWSCALE_INPUT_PADDING` readable bytes;
        // `sws_scale` only reads `src_data`.
        unsafe {
            self.ensure_context(key)?;
            let d = &*out.as_ptr();
            check(
                "converting a picture",
                sys::sws_scale(self.context, src_data.as_ptr(), src_linesize.as_ptr(), 0, src_height as i32, d.data.as_ptr(), d.linesize.as_ptr()),
            )?;
        }
        Ok(out)
    }

    unsafe fn ensure_context(&mut self, key: Key) -> Result<()> {
        if self.key == Some(key) {
            return Ok(());
        }
        unsafe {
            self.free();
            self.context = sys::sws_getContext(
                key.1 as i32, key.2 as i32, key.0, key.4 as i32, key.5 as i32, key.3, BILINEAR, ptr::null_mut(), ptr::null_mut(), ptr::null(),
            );
            if self.context.is_null() {
                return Err(Error::new("FFmpeg can't convert this picture format"));
            }
            // The matrix and range of the source, which swscale would take for BT.601 limited. A converted picture
            // keeps the source's matrix; an RGB one has no matrix.
            let matrix = sys::sws_getCoefficients(coefficients(key.6, key.2));
            let full = i32::from(key.7 == sys::AVCOL_RANGE_JPEG);
            sys::sws_setColorspaceDetails(self.context, matrix, full, matrix, full, 0, 1 << 16, 1 << 16);
            self.key = Some(key);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convert_bgra_bytes_requires_swscale_padding() {
        if crate::init().is_err() {
            return;
        }
        let (w, h) = (16u32, 16u32);
        let image_bytes = (w * h * 4) as usize;
        let mut scaler = Scaler::default();

        let unpadded = vec![0u8; image_bytes];
        assert!(scaler.convert_bgra_bytes(&unpadded, w, h, sys::AV_PIX_FMT_NV12, w, h).is_err());

        let short_pad = vec![0u8; image_bytes + SWSCALE_INPUT_PADDING - 1];
        assert!(scaler.convert_bgra_bytes(&short_pad, w, h, sys::AV_PIX_FMT_NV12, w, h).is_err());

        let padded = vec![0u8; image_bytes + SWSCALE_INPUT_PADDING];
        let out = scaler.convert_bgra_bytes(&padded, w, h, sys::AV_PIX_FMT_NV12, w, h).unwrap();
        assert_eq!((out.width(), out.height()), (w, h));
    }
}
