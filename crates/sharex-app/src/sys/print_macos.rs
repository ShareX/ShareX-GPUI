//! Printing one page on macOS with AppKit's `NSPrintOperation`, as `PrintHelper.Print` does on Windows: the system's
//! print panel unless "Don't show Windows print dialog" is ticked, or else the default printer; the "Default printer
//! override" when it names a printer; and the rendered page as an image over the whole sheet. The reference can't print
//! here (`PrintHelper.Print` throws `PlatformNotSupportedException` off Windows, D179).
//!
//! As Windows draws the page after its print dialog, for the device chosen there, the print panel runs first; the page
//! is then rendered on the print thread for the paper and orientation chosen in it, and printed with those settings and
//! no second panel. The panel and the print operation run on the main thread, as AppKit needs, from the main run loop
//! rather than as blocks on the main dispatch queue, so GPUI's tasks and window frames, which that queue runs, go on
//! while the panel is open and the job spools.

use sharex_l10n::{helpers as s, tr};
use objc2::rc::Retained;
use objc2::{AnyThread as _, MainThreadMarker, MainThreadOnly as _};
use objc2_app_kit::{
    NSImage, NSImageScaling, NSImageView, NSModalResponseOK, NSPaperOrientation, NSPrintInfo, NSPrintOperation, NSPrintPanel, NSPrintPanelOptions,
    NSPrinter, NSPrintingPaginationMode,
};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, NSString};
use std::ffi::c_void;

/// Whether this system prints.
pub const AVAILABLE: bool = true;

/// How a print went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrintOutcome {
    /// The page went to the printer; false when the print panel was cancelled.
    pub printed: bool,
    /// The "Default printer override" names no printer, so the printer chosen otherwise was used.
    pub invalid_override: bool,
}

/// Points (1/72 inch) as hundredths of an inch.
fn hundredths(points: f64) -> u32 {
    (points * 100.0 / 72.0).round().max(1.0) as u32
}

/// A sheet in hundredths of an inch.
fn sheet(size: NSSize) -> (u32, u32) {
    (hundredths(size.width), hundredths(size.height))
}

/// The sheet as it is printed: wider than high in landscape, higher than wide in portrait.
fn oriented(size: NSSize, orientation: NSPaperOrientation) -> NSSize {
    let landscape = orientation == NSPaperOrientation::Landscape;
    if landscape == (size.width > size.height) || size.width == size.height {
        size
    } else {
        NSSize::new(size.height, size.width)
    }
}

/// The settings for one job, and whether the override named no printer. The override replaces the printer (the
/// print panel starts on it); without the panel, the default printer prints, and there must be one.
fn job_info(show_dialog: bool, printer_override: &str) -> Result<(Retained<NSPrintInfo>, bool), String> {
    let info = NSPrintInfo::new();
    let mut invalid_override = false;
    let mut printer: Option<Retained<NSPrinter>> = None;
    let override_name = printer_override.trim();
    if !override_name.is_empty() {
        printer = NSPrinter::printerWithName(&NSString::from_str(override_name));
        invalid_override = printer.is_none();
    }
    if printer.is_none() && !show_dialog {
        printer = Some(NSPrintInfo::defaultPrinter().ok_or_else(|| sharex_l10n::tr(sharex_l10n::helpers::PrintHelper_No_printer_installed).to_string())?);
    }
    if let Some(printer) = printer {
        info.setPrinter(&printer);
    }
    // The page fills the sheet: no margins and one sheet. The view is the whole sheet, so a printer that can't print to
    // the edge may leave the page's edges off (not checked on paper); centring only places a page smaller than the
    // sheet.
    info.setLeftMargin(0.0);
    info.setRightMargin(0.0);
    info.setTopMargin(0.0);
    info.setBottomMargin(0.0);
    info.setHorizontalPagination(NSPrintingPaginationMode::Fit);
    info.setVerticalPagination(NSPrintingPaginationMode::Fit);
    info.setHorizontallyCentered(true);
    info.setVerticallyCentered(true);
    Ok((info, invalid_override))
}

/// A job's settings carried from the panel, through the print thread, to the print operation, with the sheet they
/// give in hundredths of an inch and whether the override named no printer. `info` is read, changed and released only
/// on the main thread: when the page can't be rendered, the settings go back there to be dropped.
struct JobSettings {
    info: Retained<NSPrintInfo>,
    page: (u32, u32),
    invalid_override: bool,
}

// SAFETY: see above: `info` is used and released only on the main thread, inside `on_main`.
unsafe impl Send for JobSettings {}

impl JobSettings {
    fn into_info(self) -> Retained<NSPrintInfo> {
        self.info
    }
}

unsafe extern "C" {
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopPerformBlock(run_loop: *mut c_void, mode: *const c_void, block: &block2::Block<dyn Fn()>);
    fn CFRunLoopWakeUp(run_loop: *mut c_void);
    static kCFRunLoopCommonModes: *const c_void;
}

/// Takes the job out of its slot, runs it and stores its result; the addresses are the slots in [`on_main`].
unsafe fn run_slot<G: FnOnce(MainThreadMarker) -> T, T>(job: usize, result: usize) {
    // SAFETY: the caller passes the slots of `on_main`, which outlive this call, on the main thread.
    let (job, result) = unsafe { (&mut *(job as *mut Option<G>), &mut *(result as *mut Option<T>)) };
    if let Some(job) = job.take() {
        *result = Some(job(unsafe { MainThreadMarker::new_unchecked() }));
    }
}

/// `run_slot` for the types of these two slots.
fn slot_runner<G: FnOnce(MainThreadMarker) -> T, T>(_: &Option<G>, _: &Option<T>) -> unsafe fn(usize, usize) {
    run_slot::<G, T>
}

/// Runs `f` on the main thread and waits for it. It runs from the main run loop in its common modes, which modal
/// panels' loops also run, not as a block on the main dispatch queue: a panel's modal loop inside a queue block would
/// hold the queue, and GPUI's foreground tasks and frames with it. A panic in `f` comes back as an error instead of
/// unwinding into AppKit.
fn on_main<R: Send, F: FnOnce(MainThreadMarker) -> R + Send>(f: F) -> Result<R, String> {
    let caught = move |mtm: MainThreadMarker| {
        sharex_panic::catch_unwind(std::panic::AssertUnwindSafe(move || f(mtm))).map_err(|_| tr(s::PrintHelper_Job_failed).to_string())
    };
    if let Some(mtm) = MainThreadMarker::new() {
        return caught(mtm);
    }
    let mut job = Some(caught);
    let mut result: Option<Result<R, String>> = None;
    let run = slot_runner(&job, &result);
    let (job_at, result_at) = ((&raw mut job) as usize, (&raw mut result) as usize);
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let block = block2::RcBlock::new(move || {
        // SAFETY: the slots live until `finished` below has this block's signal; CFRunLoop runs it once, on the main
        // thread.
        unsafe { run(job_at, result_at) };
        let _ = done.send(());
    });
    // SAFETY: the main run loop lives as long as the process; the run loop keeps its own copy of the block.
    unsafe {
        let main = CFRunLoopGetMain();
        CFRunLoopPerformBlock(main, kCFRunLoopCommonModes, &block);
        CFRunLoopWakeUp(main);
    }
    drop(block);
    finished.recv().map_err(|_| tr(s::PrintHelper_Job_not_started).to_string())?;
    result.ok_or_else(|| tr(s::PrintHelper_Job_not_started).to_string())?
}

/// One print job at a time: a second job's panel or operation would run inside the first's modal loop, where AppKit
/// raises `NSPrintOperationExistsException`, which can't unwind through Rust.
static PRINTING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Prints one page: `render` gets the sheet's size in hundredths of an inch and returns the page at any size, which is
/// stretched over the whole sheet. `_owner` is not needed: the print panel is the app's own. Call it from a thread of
/// its own, never the main thread: the panel's and the operation's modal loops run on the main thread while this waits,
/// and a job started while another is printing waits for it to end.
pub fn print_page(_owner: isize, show_dialog: bool, printer_override: &str, render: &dyn Fn((u32, u32)) -> image::RgbaImage) -> Result<PrintOutcome, String> {
    if MainThreadMarker::new().is_some() {
        // The modal loops would run inside a GPUI callback, and a second job would wait on the main thread for the first.
        debug_assert!(false, "print_page runs on a thread of its own");
        return Err(tr(s::PrintHelper_Job_not_started).into());
    }
    let _printing = PRINTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let override_name = printer_override.to_owned();
    // The panel first (`WindowsPrintDialog.Show`), so the page is laid out for the paper and orientation chosen in it.
    let chosen = on_main(move |mtm| -> Result<Option<JobSettings>, String> {
        let (info, invalid_override) = job_info(show_dialog, &override_name)?;
        if show_dialog {
            let panel = NSPrintPanel::printPanel(mtm);
            // The printer, copies, paper and orientation; no page range for one page (`PD_NOPAGENUMS` on Windows).
            panel.setOptions(NSPrintPanelOptions::ShowsCopies | NSPrintPanelOptions::ShowsPaperSize | NSPrintPanelOptions::ShowsOrientation);
            if panel.runModalWithPrintInfo(&info) != NSModalResponseOK {
                return Ok(None);
            }
        }
        let page = sheet(oriented(info.paperSize(), info.orientation()));
        Ok(Some(JobSettings { info, page, invalid_override }))
    })??;
    let Some(settings) = chosen else {
        return Ok(PrintOutcome::default());
    };
    let (page, invalid_override) = (settings.page, settings.invalid_override);
    let encoded = match sharex_panic::catch_unwind(std::panic::AssertUnwindSafe(|| encode_page(render(page)))) {
        Ok(Ok(encoded)) => encoded,
        failed => {
            let error = match failed {
                Ok(Err(e)) => e,
                _ => tr(s::PrintHelper_Page_not_printed).to_string(),
            };
            // The settings are released on the main thread, as they are used there.
            let _ = on_main(move |_| drop(settings));
            return Err(error);
        }
    };
    let printed = on_main(move |mtm| -> Result<bool, String> {
        let info = settings.into_info();
        let paper = oriented(info.paperSize(), info.orientation());
        let image = NSImage::initWithData(NSImage::alloc(), &NSData::from_vec(encoded)).ok_or_else(|| tr(s::PrintHelper_Page_not_printed).to_string())?;
        let view = NSImageView::initWithFrame(NSImageView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), paper));
        view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
        view.setImage(Some(&image));
        let operation = NSPrintOperation::printOperationWithView_printInfo(&view, &info);
        // The panel, if any, has run: its choices are in `info`.
        operation.setShowsPrintPanel(false);
        operation.setShowsProgressPanel(true);
        // `PrintDocument.DocumentName`'s default.
        operation.setJobTitle(Some(&NSString::from_str("document")));
        Ok(operation.runOperation())
    })??;
    if !printed {
        // With the panel already closed, this is a job that failed, or was cancelled in its progress panel.
        return Err(tr(s::PrintHelper_Job_failed).into());
    }
    Ok(PrintOutcome { printed, invalid_override })
}

/// The page as a BMP, opaque so the image is three bytes a pixel.
fn encode_page(page: image::RgbaImage) -> Result<Vec<u8>, String> {
    let rgb = image::DynamicImage::ImageRgba8(page).to_rgb8();
    let mut encoded = std::io::Cursor::new(Vec::new());
    rgb.write_to(&mut encoded, image::ImageFormat::Bmp).map_err(|e| {
        log::error!("the page could not be prepared for printing: {e}");
        tr(s::PrintHelper_Page_not_printed).to_string()
    })?;
    Ok(encoded.into_inner())
}

/// The default sheet in hundredths of an inch, for the preview: the default printer's paper, or the locale's (A4 or
/// US Letter) when there is no printer.
pub fn default_page_size() -> Option<(u32, u32)> {
    let size = NSPrintInfo::new().paperSize();
    (size.width > 0.0 && size.height > 0.0).then(|| sheet(size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_are_hundredths_of_an_inch() {
        // A4 and US Letter.
        assert_eq!(sheet(NSSize::new(595.0, 842.0)), (826, 1169));
        assert_eq!(sheet(NSSize::new(612.0, 792.0)), (850, 1100));
        assert_eq!(hundredths(0.0), 1);
    }

    #[test]
    fn a_page_size_is_always_there() {
        let (w, h) = default_page_size().expect("a paper size");
        assert!(w > 500 && h > 500, "{w} x {h}");
    }

    #[test]
    fn landscape_sheets_are_wider_than_high() {
        let a4 = NSSize::new(595.0, 842.0);
        let wide = NSSize::new(842.0, 595.0);
        assert_eq!(oriented(a4, NSPaperOrientation::Portrait), a4);
        assert_eq!(oriented(a4, NSPaperOrientation::Landscape), wide);
        assert_eq!(oriented(wide, NSPaperOrientation::Landscape), wide);
        assert_eq!(oriented(wide, NSPaperOrientation::Portrait), a4);
    }

    /// The override needs no printer to be told apart: a name no printer has is reported, an empty one is not.
    #[test]
    fn an_override_naming_no_printer_is_reported() {
        let (_, invalid) = job_info(true, "no such printer").expect("settings with the panel");
        assert!(invalid);
        let (_, invalid) = job_info(true, "  ").expect("settings with the panel");
        assert!(!invalid);
    }
}
