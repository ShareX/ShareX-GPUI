use crate::error::check;
use crate::{sys, Error, FilterGraph, Frame, Rational, Result};
use std::ffi::CString;
use std::path::Path;
use std::ptr;

/// Puts pictures in a graphics card's memory, where its encoder takes them from (VA-API, on Linux).
pub struct Upload(FilterGraph);

impl Upload {
    /// For pictures like `like`, in NV12, on the card with the render node `device` (`/dev/dri/renderD128`).
    pub fn vaapi(device: &Path, like: &Frame, time_base: Rational) -> Result<Self> {
        Self::vaapi_with_filters(device, like, time_base, "hwupload")
    }

    /// Uploads BGRA frames like `bgra_like` straight to the card and converts them to BT.709 limited-range NV12
    /// on VA-API's video processor (`scale_vaapi`), avoiding CPU `sws_scale`.
    pub fn vaapi_bgra_to_nv12(device: &Path, bgra_like: &Frame, time_base: Rational) -> Result<Self> {
        Self::vaapi_with_filters(
            device,
            bgra_like,
            time_base,
            "hwupload,scale_vaapi=format=nv12:out_color_matrix=bt709:out_range=tv",
        )
    }

    fn vaapi_with_filters(device: &Path, like: &Frame, time_base: Rational, filters: &str) -> Result<Self> {
        crate::init()?;
        if !crate::load::has_va_api() {
            return Err(Error::new("VA-API's libraries are missing"));
        }
        let name = device.to_str().and_then(|d| CString::new(d).ok()).ok_or_else(|| Error::new("the graphics card's name is not valid"))?;
        let mut card = ptr::null_mut();
        // SAFETY: a NUL-terminated name; the graph takes references of its own, so the one made here is given back.
        unsafe {
            check("opening the graphics card", sys::av_hwdevice_ctx_create(&mut card, sys::AV_HWDEVICE_TYPE_VAAPI, name.as_ptr(), ptr::null_mut(), 0))?;
            let graph = FilterGraph::like_on(like, time_base, card, filters);
            sys::av_buffer_unref(&mut card);
            graph.map(Self)
        }
    }

    pub fn put(&mut self, frame: &Frame) -> Result<Frame> {
        self.0.push(Some(frame))?;
        self.0.pull()?.ok_or_else(|| Error::new("the graphics card took no picture"))
    }

    pub(crate) fn frames(&self) -> *mut sys::AVBufferRef {
        self.0.frames()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vaapi_upload_initializes_hw_device_before_filter_init() {
        let device = Path::new("/dev/dri/renderD128");
        if !device.exists() || crate::init().is_err() || !crate::load::has_va_api() {
            return;
        }
        let mut frame = Frame::video(sys::AV_PIX_FMT_NV12, 320, 180).unwrap();
        frame.set_color(sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG);
        let mut upload = match Upload::vaapi(device, &frame, Rational::new(1, 30)) {
            Ok(upload) => upload,
            Err(err) => {
                // Verify we never hit the old EINVAL from missing hw_device_ctx in hwupload_init.
                assert!(!format!("{err:#}").contains("Invalid argument"), "hwupload failed with EINVAL: {err:#}");
                return;
            }
        };
        let uploaded = upload.put(&frame).unwrap();
        assert_eq!(uploaded.format(), sys::AV_PIX_FMT_VAAPI);
    }

    #[test]
    fn vaapi_bgra_to_nv12_converts_on_gpu() {
        let device = Path::new("/dev/dri/renderD128");
        if !device.exists() || crate::init().is_err() || !crate::load::has_va_api() {
            return;
        }
        let mut frame = Frame::video(sys::AV_PIX_FMT_BGRA, 320, 180).unwrap();
        frame.set_color(sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_JPEG);
        let mut upload = match Upload::vaapi_bgra_to_nv12(device, &frame, Rational::new(1, 30)) {
            Ok(upload) => upload,
            Err(err) => {
                // Verify we never hit EINVAL from missing hw_device_ctx in hwupload_init.
                assert!(!format!("{err:#}").contains("Invalid argument"), "scale_vaapi chain failed with EINVAL: {err:#}");
                return;
            }
        };
        let uploaded = upload.put(&frame).unwrap();
        assert_eq!(uploaded.format(), sys::AV_PIX_FMT_VAAPI);
    }
}
