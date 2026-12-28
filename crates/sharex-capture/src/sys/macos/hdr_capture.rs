//! macOS HDR frames for screenshot colour correction (#1795).
//!
//! Each EDR display the capture crosses is read with ScreenCaptureKit's local-display HDR
//! screenshot preset (`SCStreamConfigurationPresetCaptureHDRScreenshotLocalDisplay`,
//! `SCCaptureDynamicRangeHDRLocalDisplay`). The image is `RGhA` half floats. Tone mapping is
//! [`crate::sys::macos_hdr`], which is tested without a display. A display that fails, or a
//! system older than macOS 15, is left as the ordinary capture.

use crate::PixelRect;
use crate::hdr::{CorrectedOutput, HdrFormat};
use crate::sys::macos_hdr::{self, DisplayCandidate, EdrHeadroom};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_app_kit::NSScreen;
use objc2_core_graphics::{CGColorSpace, CGDataProvider, CGImage};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCCaptureDynamicRange, SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent,
    SCStreamConfiguration, SCStreamConfigurationPreset, SCWindow,
};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

/// How long one ScreenCaptureKit call may take before that display is skipped.
const SCK_TIMEOUT: Duration = Duration::from_secs(8);

/// `SCShareableContent` is handed to the completion callback, which may run on another thread,
/// and is then used here. ScreenCaptureKit's objects are thread-safe ref-counted Objective-C
/// objects, the same way `sharex-record` sends them across threads.
struct SendContent(Retained<SCShareableContent>);

// SAFETY: `SCShareableContent` is a thread-safe ScreenCaptureKit object.
unsafe impl Send for SendContent {}

/// The corrected frames of the EDR displays `rect` crosses. Displays that fail are left out.
pub(crate) fn corrected_outputs(rect: PixelRect) -> Vec<CorrectedOutput> {
    if !objc2::available!(macos = 15.0) {
        log::debug!("HDR screenshots need macOS 15; leaving the capture as it is");
        return Vec::new();
    }
    let Ok(monitors) = crate::monitors() else {
        return Vec::new();
    };
    let headroom = edr_headroom();
    let displays: Vec<DisplayCandidate> = monitors
        .iter()
        .filter_map(|m| Some(DisplayCandidate { id: m.id, bounds: m.bounds, headroom: *headroom.get(&m.id)? }))
        .collect();
    let wanted = macos_hdr::displays_to_correct(rect, &displays);
    if wanted.is_empty() {
        return Vec::new();
    }
    let Some(content) = shareable_content() else {
        return Vec::new();
    };
    let shareable = unsafe { content.0.displays() };
    let mut corrected = Vec::new();
    for display in wanted {
        let id = display.id;
        let Some(sc_display) = shareable
            .iter()
            .find(|candidate| unsafe { candidate.displayID() } == id)
        else {
            log::debug!("no ScreenCaptureKit display for id {id}");
            continue;
        };
        match capture_display(&sc_display, *display) {
            Some(output) => corrected.push(output),
            None => log::warn!("HDR capture failed for display {id}"),
        }
    }
    corrected
}

fn edr_headroom() -> HashMap<u32, EdrHeadroom> {
    if MainThreadMarker::new().is_some() {
        return read_screens();
    }
    // `NSScreen` is main-thread only. Sync dispatch to the main queue deadlocks when this thread
    // already is that queue, which the marker above keeps from happening.
    let found = Mutex::new(HashMap::new());
    dispatch2::DispatchQueue::main().exec_sync(|| {
        *found.lock().expect("EDR headroom lock") = read_screens();
    });
    found.into_inner().expect("EDR headroom lock")
}

fn read_screens() -> HashMap<u32, EdrHeadroom> {
    let Some(marker) = MainThreadMarker::new() else {
        return HashMap::new();
    };
    let mut found = HashMap::new();
    for screen in NSScreen::screens(marker).iter() {
        let id = screen.CGDirectDisplayID();
        if id == 0 {
            continue;
        }
        found.insert(
            id,
            EdrHeadroom {
                potential: screen.maximumPotentialExtendedDynamicRangeColorComponentValue() as f32,
                current: screen.maximumExtendedDynamicRangeColorComponentValue() as f32,
            },
        );
    }
    found
}

fn shareable_content() -> Option<SendContent> {
    let (tx, rx) = mpsc::sync_channel(1);
    let tx = Mutex::new(Some(tx));
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let result = if !error.is_null() {
                log::warn!(
                    "ScreenCaptureKit content: {}",
                    unsafe { &*error }.localizedDescription()
                );
                None
            } else if content.is_null() {
                log::warn!("ScreenCaptureKit content returned nothing");
                None
            } else {
                unsafe { Retained::retain(content) }.map(SendContent)
            };
            if let Some(sender) = tx.lock().ok().and_then(|mut guard| guard.take()) {
                let _ = sender.send(result);
            }
        },
    );
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&*block) };
    match rx.recv_timeout(SCK_TIMEOUT) {
        Ok(content) => content,
        Err(_) => {
            log::warn!("timed out waiting for ScreenCaptureKit content");
            None
        }
    }
}

fn capture_display(display: &SCDisplay, candidate: DisplayCandidate) -> Option<CorrectedOutput> {
    let bounds = candidate.bounds;
    if bounds.width == 0 || bounds.height == 0 {
        return None;
    }
    let config = unsafe {
        SCStreamConfiguration::streamConfigurationWithPreset(
            SCStreamConfigurationPreset::CaptureHDRScreenshotLocalDisplay,
        )
    };
    unsafe {
        config.setWidth(bounds.width as usize);
        config.setHeight(bounds.height as usize);
        config.setShowsCursor(false);
        config.setCaptureDynamicRange(SCCaptureDynamicRange::HDRLocalDisplay);
    }
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            display,
            &NSArray::<SCWindow>::array(),
        )
    };
    let (tx, rx) = mpsc::sync_channel(1);
    let tx = Mutex::new(Some(tx));
    let block = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        let shot = read_hdr_image(image, error);
        if let Some(sender) = tx.lock().ok().and_then(|mut guard| guard.take()) {
            let _ = sender.send(shot);
        }
    });
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&*block),
        )
    };
    let shot = match rx.recv_timeout(SCK_TIMEOUT) {
        Ok(shot) => shot?,
        Err(_) => {
            log::warn!("timed out waiting for an HDR screenshot");
            return None;
        }
    };
    let tone = macos_hdr::tone_map_rgba_half(
        &shot.data,
        shot.width,
        shot.height,
        shot.bytes_per_row,
        shot.format,
        candidate.headroom,
    )?;
    macos_hdr::corrected_output(tone, bounds)
}

struct HdrShot {
    data: Vec<u8>,
    width: u32,
    height: u32,
    bytes_per_row: usize,
    format: HdrFormat,
}

fn read_hdr_image(image: *mut CGImage, error: *mut NSError) -> Option<HdrShot> {
    if !error.is_null() {
        log::warn!(
            "HDR screenshot failed: {}",
            unsafe { &*error }.localizedDescription()
        );
        return None;
    }
    let image = unsafe { image.as_ref() }?;
    let view = Some(image);
    let bits_per_component = CGImage::bits_per_component(view);
    let bits_per_pixel = CGImage::bits_per_pixel(view);
    let bitmap_info = CGImage::bitmap_info(view).0;
    if !macos_hdr::is_rgba_half(bits_per_component, bits_per_pixel, bitmap_info) {
        log::debug!(
            "HDR screenshot was not RGBA half ({bits_per_component} bits, {bits_per_pixel} per pixel, bitmap info {bitmap_info:#x})"
        );
        return None;
    }
    let space = CGColorSpace::name(CGImage::color_space(view).as_deref()).map(|name| name.to_string());
    log::debug!("HDR screenshot in the colour space {space:?}");
    let format = macos_hdr::half_format(space.as_deref())?;
    let provider = CGImage::data_provider(view);
    let data = CGDataProvider::data(provider.as_deref())?.to_vec();
    Some(HdrShot {
        width: u32::try_from(CGImage::width(view)).ok()?,
        height: u32::try_from(CGImage::height(view)).ok()?,
        bytes_per_row: CGImage::bytes_per_row(view),
        format,
        data,
    })
}
