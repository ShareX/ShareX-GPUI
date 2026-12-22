use crate::error::{check, AGAIN, END, INVALID};
use crate::{sys, Error, Frame, Input, Packet, Result};
use std::ptr::{self, NonNull};

#[derive(Clone, Copy, Debug, Default)]
pub struct DecodeOptions {
    /// Decoding threads; 0 lets FFmpeg choose.
    pub threads: u32,
    /// Decode on the GPU when it can. The pictures are copied back to memory.
    pub hardware: bool,
}

/// Turns a stream's packets into frames.
pub struct Decoder {
    context: NonNull<sys::AVCodecContext>,
    /// A picture still on the GPU.
    on_gpu: Option<Frame>,
}

// SAFETY: the context is used by one thread at a time, through `&mut self`.
unsafe impl Send for Decoder {}

/// The GPU decoder of each system, and the format its pictures have.
const HARDWARE: Option<(sys::AVHWDeviceType, sys::AVPixelFormat)> = if cfg!(windows) {
    Some((sys::AV_HWDEVICE_TYPE_D3D11VA, sys::AV_PIX_FMT_D3D11))
} else if cfg!(target_os = "macos") {
    Some((sys::AV_HWDEVICE_TYPE_VIDEOTOOLBOX, sys::AV_PIX_FMT_VIDEOTOOLBOX))
} else if cfg!(target_os = "linux") {
    Some((sys::AV_HWDEVICE_TYPE_VAAPI, sys::AV_PIX_FMT_VAAPI))
} else {
    None
};

/// Takes the GPU's format when the decoder offers it, and otherwise the first one that is in memory.
unsafe extern "C" fn choose_format(_: *mut sys::AVCodecContext, formats: *const sys::AVPixelFormat) -> sys::AVPixelFormat {
    // SAFETY: FFmpeg gives a list that ends in `AV_PIX_FMT_NONE`.
    unsafe {
        let list = || (0..).map(|i| *formats.add(i)).take_while(|&f| f != sys::AV_PIX_FMT_NONE);
        if let Some((_, wanted)) = HARDWARE
            && list().any(|f| f == wanted)
        {
            return wanted;
        }
        list()
            .find(|&f| {
                let d = sys::av_pix_fmt_desc_get(f);
                !d.is_null() && (*d).flags & u64::from(sys::AV_PIX_FMT_FLAG_HWACCEL) == 0
            })
            .unwrap_or(sys::AV_PIX_FMT_NONE)
    }
}

impl Decoder {
    pub fn open(input: &Input, stream: usize, options: DecodeOptions) -> Result<Self> {
        let parameters = input.parameters(stream).ok_or_else(|| Error::new("the file has no such stream"))?;
        // SAFETY: the parameters are those of an open file, and every pointer FFmpeg gives is checked.
        unsafe {
            let codec = sys::avcodec_find_decoder((*parameters).codec_id);
            if codec.is_null() {
                return Err(Error::new(format!("FFmpeg has no decoder for {}", input.streams()[stream].codec)));
            }
            let context = NonNull::new(sys::avcodec_alloc_context3(codec)).ok_or_else(|| Error::new("out of memory"))?;
            let decoder = Self { context, on_gpu: None };
            let c = context.as_ptr();
            check("reading the stream", sys::avcodec_parameters_to_context(c, parameters))?;
            (*c).pkt_timebase = input.streams()[stream].time_base.into();
            (*c).thread_count = options.threads as i32;
            if options.hardware
                && crate::load::has_va_api()
                && let Some((device, format)) = HARDWARE
                && supports(codec, device, format)
            {
                let mut reference = ptr::null_mut();
                // Without a usable GPU the decoder stays in software.
                if sys::av_hwdevice_ctx_create(&mut reference, device, ptr::null(), ptr::null_mut(), 0) >= 0 {
                    (*c).hw_device_ctx = reference;
                    (*c).get_format = Some(choose_format);
                }
            }
            check("opening the decoder", sys::avcodec_open2(c, codec, ptr::null_mut()))?;
            Ok(decoder)
        }
    }

    /// Gives the decoder a packet, or `None` at the end of the stream. False when it wants its frames taken first.
    pub fn send(&mut self, packet: Option<&Packet>) -> Result<bool> {
        let packet = packet.map_or(ptr::null_mut(), Packet::as_ptr);
        // SAFETY: an open context, and a valid packet or null.
        match unsafe { sys::avcodec_send_packet(self.context.as_ptr(), packet) } {
            AGAIN => Ok(false),
            END => Ok(true),
            code => check("decoding", code).map(|_| true),
        }
    }

    /// The next frame, or `None` when the decoder wants another packet or has given its last one. A damaged frame is left
    /// out; the ones after it still come.
    pub fn receive(&mut self) -> Result<Option<Frame>> {
        /// As many as decoder threads can have waiting at the end of a file.
        const MOST_DAMAGED: usize = 64;
        let frame = Frame::new()?;
        let mut damaged = 0;
        loop {
            // SAFETY: an open context and an empty frame.
            match unsafe { sys::avcodec_receive_frame(self.context.as_ptr(), frame.as_ptr()) } {
                AGAIN | END => return Ok(None),
                INVALID if damaged < MOST_DAMAGED => damaged += 1,
                code => {
                    check("decoding", code)?;
                    break;
                }
            }
        }
        if HARDWARE.is_none_or(|(_, format)| frame.format() != format) {
            return Ok(Some(frame));
        }
        // The copy in memory, with the times and colours of the one on the GPU, which is kept until the next so the
        // decoder can use its surface again.
        let copy = Frame::new()?;
        // SAFETY: both frames are valid, and the first is one of the GPU's.
        unsafe {
            check("copying from the GPU", sys::av_hwframe_transfer_data(copy.as_ptr(), frame.as_ptr(), 0))?;
            check("copying from the GPU", sys::av_frame_copy_props(copy.as_ptr(), frame.as_ptr()))?;
        }
        self.on_gpu = Some(frame);
        Ok(Some(copy))
    }

    /// Forgets what it has, after a seek.
    pub fn flush(&mut self) {
        self.on_gpu = None;
        // SAFETY: an open context.
        unsafe { sys::avcodec_flush_buffers(self.context.as_ptr()) }
    }

    /// Whether the last frame was decoded on the GPU.
    pub fn is_hardware(&self) -> bool {
        self.on_gpu.is_some()
    }
}

unsafe fn supports(codec: *const sys::AVCodec, device: sys::AVHWDeviceType, format: sys::AVPixelFormat) -> bool {
    // SAFETY: FFmpeg gives null after the last configuration.
    unsafe {
        (0..).map(|i| sys::avcodec_get_hw_config(codec, i)).take_while(|c| !c.is_null()).any(|c| {
            (*c).device_type == device && (*c).pix_fmt == format && (*c).methods & sys::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX != 0
        })
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let mut p = self.context.as_ptr();
        // SAFETY: frees the context this owns.
        unsafe { sys::avcodec_free_context(&mut p) }
    }
}
