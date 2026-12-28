use crate::error::check;
use crate::{sys, Error, Frame, Result};
use std::ffi::{c_int, c_uint, c_void};
use std::ptr::{self, NonNull};

/// The start of `AVHWDeviceContext` (`libavutil/hwcontext.h`), written by hand as the next ones, because Direct3D's headers
/// are only on Windows.
#[repr(C)]
struct DeviceContext {
    class: *const c_void,
    kind: sys::AVHWDeviceType,
    of_kind: *mut c_void,
}

/// The start of `AVD3D11VADeviceContext` (`libavutil/hwcontext_d3d11va.h`).
#[repr(C)]
struct D3d11Device {
    device: *mut c_void,
}

/// `AVHWFramesContext` (`libavutil/hwcontext.h`).
#[repr(C)]
struct FramesContext {
    class: *const c_void,
    device_ref: *mut sys::AVBufferRef,
    device: *mut c_void,
    of_kind: *mut c_void,
    free: *const c_void,
    user_opaque: *mut c_void,
    pool: *mut c_void,
    initial_pool_size: c_int,
    format: sys::AVPixelFormat,
    sw_format: sys::AVPixelFormat,
    width: c_int,
    height: c_int,
}

/// The start of `AVD3D11VAFramesContext` (`libavutil/hwcontext_d3d11va.h`).
#[repr(C)]
struct D3d11Textures {
    texture: *mut c_void,
    bind_flags: c_uint,
}

const D3D11_BIND_SHADER_RESOURCE: c_uint = 0x8;
const D3D11_BIND_RENDER_TARGET: c_uint = 0x20;

/// `IUnknown`'s functions, which begin every COM object's.
#[repr(C)]
struct Unknown {
    query_interface: *const c_void,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// A reference to one of FFmpeg's objects, given back when it goes.
struct Reference(NonNull<sys::AVBufferRef>);

impl Reference {
    fn new(made: *mut sys::AVBufferRef) -> Result<Self> {
        NonNull::new(made).map(Self).ok_or_else(|| Error::new("out of memory"))
    }

    fn data<T>(&self) -> *mut T {
        // SAFETY: a valid reference.
        unsafe { self.0.as_ref().data.cast() }
    }
}

impl Drop for Reference {
    fn drop(&mut self) {
        let mut p = self.0.as_ptr();
        // SAFETY: gives back the reference this owns.
        unsafe { sys::av_buffer_unref(&mut p) }
    }
}

/// Textures of a Direct3D 11 device for pictures in NV12, which are drawn on the graphics card and which its encoder takes
/// from there (NVENC, AMF). Only on Windows: `new` fails elsewhere. A texture is used again when its frame is gone everywhere.
pub struct D3d11Frames(Reference);

// SAFETY: FFmpeg counts references and hands out textures under locks of its own, and Direct3D devices are free-threaded.
unsafe impl Send for D3d11Frames {}

impl D3d11Frames {
    /// # Safety
    /// `device` is a valid `ID3D11Device`, whose context is protected for use by many threads (`ID3D11Multithread`).
    pub unsafe fn new(device: *mut c_void, width: u32, height: u32) -> Result<Self> {
        crate::init()?;
        // SAFETY: the structs are FFmpeg's own of this major version, which `init` has checked, and are set before their `init`.
        // FFmpeg releases the device with its context, so it gets a reference of its own.
        unsafe {
            let card = Reference::new(sys::av_hwdevice_ctx_alloc(sys::AV_HWDEVICE_TYPE_D3D11VA))?;
            let of_kind = (*card.data::<DeviceContext>()).of_kind.cast::<D3d11Device>();
            ((**device.cast::<*const Unknown>()).add_ref)(device);
            (*of_kind).device = device;
            check("opening the graphics card", sys::av_hwdevice_ctx_init(card.0.as_ptr()))?;

            let frames = Reference::new(sys::av_hwframe_ctx_alloc(card.0.as_ptr()))?;
            let f = &mut *frames.data::<FramesContext>();
            f.format = sys::AV_PIX_FMT_D3D11;
            f.sw_format = sys::AV_PIX_FMT_NV12;
            f.width = width as c_int;
            f.height = height as c_int;
            // With no size given up front each picture is a texture of its own, made when none is free.
            (*f.of_kind.cast::<D3d11Textures>()).bind_flags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
            check("making room on the graphics card", sys::av_hwframe_ctx_init(frames.0.as_ptr()))?;
            Ok(Self(frames))
        }
    }

    /// A picture to draw, whose texture ([`Frame::d3d11_texture`]) holds anything until then. Its colours are BT.709 in the
    /// limited range.
    pub fn take(&self) -> Result<Frame> {
        let mut frame = Frame::new()?;
        // SAFETY: an initialized context and an empty frame.
        check("taking a picture on the graphics card", unsafe { sys::av_hwframe_get_buffer(self.as_ptr(), frame.as_ptr(), 0) })?;
        frame.set_color(sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG);
        Ok(frame)
    }

    pub(crate) fn as_ptr(&self) -> *mut sys::AVBufferRef {
        self.0.0.as_ptr()
    }
}

impl Frame {
    /// The `ID3D11Texture2D` of a picture from [`D3d11Frames::take`], which lives as long as the frame. Null for others.
    pub fn d3d11_texture(&self) -> *mut c_void {
        if self.format() != sys::AV_PIX_FMT_D3D11 {
            return ptr::null_mut();
        }
        // SAFETY: a valid frame.
        unsafe { (*self.as_ptr()).data[0].cast() }
    }
}
