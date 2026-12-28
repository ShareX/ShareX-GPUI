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
        crate::init()?;
        if !crate::load::has_va_api() {
            return Err(Error::new("VA-API's libraries are missing"));
        }
        let name = device.to_str().and_then(|d| CString::new(d).ok()).ok_or_else(|| Error::new("the graphics card's name is not valid"))?;
        let mut card = ptr::null_mut();
        // SAFETY: a NUL-terminated name; the graph takes references of its own, so the one made here is given back.
        unsafe {
            check("opening the graphics card", sys::av_hwdevice_ctx_create(&mut card, sys::AV_HWDEVICE_TYPE_VAAPI, name.as_ptr(), ptr::null_mut(), 0))?;
            let graph = FilterGraph::like_on(like, time_base, card, "hwupload");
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
}
