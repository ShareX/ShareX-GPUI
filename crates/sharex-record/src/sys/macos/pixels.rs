//! CPU access to CoreVideo pixel buffers.

use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane,
    CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress,
};
use std::ffi::c_void;

/// The bytes of an image or of one of its planes, and how many of them a row has.
type Rows<'a> = (&'a [u8], usize);
type RowsMut<'a> = (&'a mut [u8], usize);

/// A pixel buffer locked for the CPU to read, until it goes.
pub struct PixelReader<'a>(&'a CVPixelBuffer);

impl<'a> PixelReader<'a> {
    pub fn lock(buffer: &'a CVPixelBuffer) -> Option<Self> {
        (unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) } == 0).then_some(Self(buffer))
    }

    pub fn width(&self) -> u32 {
        CVPixelBufferGetWidth(self.0) as u32
    }

    pub fn height(&self) -> u32 {
        CVPixelBufferGetHeight(self.0) as u32
    }

    /// The image of a buffer without planes.
    pub fn image(&self) -> Option<Rows<'_>> {
        let (base, stride, len) = image_parts(self.0);
        // SAFETY: the buffer is locked, and has `len` bytes at `base`.
        (!base.is_null()).then(|| (unsafe { std::slice::from_raw_parts(base.cast(), len) }, stride))
    }

    /// The luma and chroma planes of an NV12 buffer.
    pub fn planes(&self) -> Option<[Rows<'_>; 2]> {
        let [(luma, luma_stride, luma_len), (chroma, chroma_stride, chroma_len)] = plane_parts(self.0)?;
        // SAFETY: the buffer is locked, and its planes have that many bytes there.
        Some(unsafe {
            [
                (std::slice::from_raw_parts(luma.cast(), luma_len), luma_stride),
                (std::slice::from_raw_parts(chroma.cast(), chroma_len), chroma_stride),
            ]
        })
    }
}

impl Drop for PixelReader<'_> {
    fn drop(&mut self) {
        unsafe { CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly) };
    }
}

/// A pixel buffer locked for the CPU to write, until it goes.
pub struct PixelWriter<'a>(&'a CVPixelBuffer);

impl<'a> PixelWriter<'a> {
    pub fn lock(buffer: &'a CVPixelBuffer) -> Option<Self> {
        (unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::empty()) } == 0).then_some(Self(buffer))
    }

    /// The image of a buffer without planes.
    pub fn image(&mut self) -> Option<RowsMut<'_>> {
        let (base, stride, len) = image_parts(self.0);
        // SAFETY: the buffer is locked for writing, and has `len` bytes at `base`.
        (!base.is_null()).then(|| (unsafe { std::slice::from_raw_parts_mut(base.cast(), len) }, stride))
    }

    /// The luma and chroma planes of an NV12 buffer.
    pub fn planes(&mut self) -> Option<[RowsMut<'_>; 2]> {
        let [(luma, luma_stride, luma_len), (chroma, chroma_stride, chroma_len)] = plane_parts(self.0)?;
        // SAFETY: the buffer is locked for writing, and its planes, which don't overlap, have that many bytes there.
        Some(unsafe {
            [
                (std::slice::from_raw_parts_mut(luma.cast(), luma_len), luma_stride),
                (std::slice::from_raw_parts_mut(chroma.cast(), chroma_len), chroma_stride),
            ]
        })
    }
}

impl Drop for PixelWriter<'_> {
    fn drop(&mut self) {
        unsafe { CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::empty()) };
    }
}

/// Where the image is, its bytes per row and its size in bytes.
fn image_parts(buffer: &CVPixelBuffer) -> (*mut c_void, usize, usize) {
    let stride = CVPixelBufferGetBytesPerRow(buffer);
    (CVPixelBufferGetBaseAddress(buffer), stride, stride * CVPixelBufferGetHeight(buffer))
}

/// [`image_parts`] of the first two planes, or none when the buffer hasn't got them.
fn plane_parts(buffer: &CVPixelBuffer) -> Option<[(*mut c_void, usize, usize); 2]> {
    if CVPixelBufferGetPlaneCount(buffer) < 2 {
        return None;
    }
    let parts = [0, 1].map(|plane| {
        let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, plane);
        (CVPixelBufferGetBaseAddressOfPlane(buffer, plane), stride, stride * CVPixelBufferGetHeightOfPlane(buffer, plane))
    });
    parts.iter().all(|(base, ..)| !base.is_null()).then_some(parts)
}
