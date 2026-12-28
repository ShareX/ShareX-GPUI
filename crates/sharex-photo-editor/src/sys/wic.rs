//! HEIF and AVIF images through the Windows Imaging Component's HEIF decoder (#1022), which decodes HEVC- and
//! AV1-coded images where Windows' HEVC and AV1 codecs are installed.
//!
//! C# lists these formats but can't open them: its fallback is GDI+, which has no HEIF codec (#1028). This decodes
//! them the way that fallback would have handed them on: frame 0, as the decoder gives it (the HEIF decoder applies
//! the file's `irot` and `imir` itself and returns 8-bit pixels), converted to straight BGRA, with the file's colour
//! profile beside them.

use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatHeif, GUID_WICPixelFormat32bppBGRA, IWICBitmapFrameDecode, IWICImagingFactory,
    WICColorContextProfile, WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};

use super::SystemImage;

/// COM for the calling thread, released when dropped if this call initialised it. A thread already in a
/// single-threaded apartment (`RPC_E_CHANGED_MODE`) keeps it: WIC's components run in either.
struct Com(bool);

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Decodes a HEIF file (HEIC, AVIF) to straight BGRA, or `None` where WIC can't: no HEIF decoder or no codec for the
/// image's coding on this Windows, or a damaged, cut-off or too large file.
pub(crate) fn decode_heif(bytes: &[u8], max_bytes: u64) -> Option<SystemImage> {
    // WIC's buffer sizes are `u32`, and the bindings panic on a longer slice: a file of 4 GiB or more fails instead.
    u32::try_from(bytes.len()).ok()?;
    let _com = Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        // The HEIF decoder by name, so only the HEIF container comes this way whatever the file is called.
        let decoder = factory.CreateDecoder(&GUID_ContainerFormatHeif, std::ptr::null()).ok()?;
        let stream = factory.CreateStream().ok()?;
        // The stream reads `bytes` in place; it and the decoder are dropped before this returns.
        stream.InitializeFromMemory(bytes).ok()?;
        decoder.Initialize(&stream, WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height).ok()?;
        // tiny-skia's limit on a row, the decode limit on the whole image, and WIC's own: its buffer size is a `u32`.
        if width == 0 || height == 0 || width > i32::MAX as u32 / 4 {
            return None;
        }
        let total = u64::from(width) * u64::from(height) * 4;
        if total > max_bytes || u32::try_from(total).is_err() {
            return None;
        }
        let source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &frame).ok()?;
        let mut bgra = vec![0u8; usize::try_from(total).ok()?];
        source.CopyPixels(std::ptr::null(), width * 4, &mut bgra).ok()?;
        Some(SystemImage { width, height, bgra, profile: colour_profile(&factory, &frame) })
    }
}

/// The ICC profile of `frame`. A phone's photo has one (Display P3).
fn colour_profile(factory: &IWICImagingFactory, frame: &IWICBitmapFrameDecode) -> Option<Vec<u8>> {
    // SAFETY: each call writes at most what the slice it is given holds.
    unsafe {
        let mut contexts = [Some(factory.CreateColorContext().ok()?)];
        let mut count = 0;
        frame.GetColorContexts(&mut contexts, &mut count).ok()?;
        let [context] = contexts;
        let context = context.filter(|_| count > 0)?;
        if context.GetType().ok()? != WICColorContextProfile {
            return None;
        }
        let mut length = 0;
        // With no room for the profile this fails, and says how much it needs.
        let _ = context.GetProfileBytes(&mut [], &mut length);
        let mut profile = vec![0; length as usize];
        context.GetProfileBytes(&mut profile, &mut length).ok()?;
        Some(profile).filter(|profile| !profile.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageEncoder as _;

    /// Any of WIC's decoders gives the profile the same way, and there is a PNG one on every Windows.
    #[test]
    fn the_profile_of_a_file_is_read() {
        let profile = moxcms::ColorProfile::new_display_p3().encode().unwrap();
        let png = |profile: Option<Vec<u8>>| {
            let mut png = Vec::new();
            let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
            if let Some(profile) = profile {
                encoder.set_icc_profile(profile).unwrap();
            }
            encoder.write_image(&[1, 2, 3], 1, 1, image::ExtendedColorType::Rgb8).unwrap();
            png
        };
        let read = |bytes: &[u8]| unsafe {
            let _com = Com(CoInitializeEx(None, COINIT_MULTITHREADED).is_ok());
            let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
            let stream = factory.CreateStream().unwrap();
            stream.InitializeFromMemory(bytes).unwrap();
            let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).unwrap();
            colour_profile(&factory, &decoder.GetFrame(0).unwrap())
        };
        assert_eq!(read(&png(Some(profile.clone()))), Some(profile));
        assert_eq!(read(&png(None)), None);
    }
}
