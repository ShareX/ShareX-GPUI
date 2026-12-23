//! Printing one page on Windows, as `PrintHelper.Print` does with `PrintDocument`: the system's print dialog
//! (`PrintDlgEx`, as `WindowsPrintDialog` shows it) or the default printer, the "Default printer override" when it names
//! a printer, and the rendered page drawn over the whole sheet with `StretchDIBits` (`WindowsPrintInterop.DrawImage`).

use sharex_l10n::{helpers as s, tr};
use super::windows::{from_wide, wide};
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, GetLastError, GlobalFree, HGLOBAL};
use windows_sys::Win32::Graphics::Gdi::DEVMODEW;
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows_sys::Win32::Graphics::Gdi::{
    CreateDCW, DeleteDC, GetDeviceCaps, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, LOGPIXELSX, LOGPIXELSY,
    PHYSICALHEIGHT, PHYSICALWIDTH, SRCCOPY,
};
use windows_sys::Win32::Graphics::Printing::{ClosePrinter, GetDefaultPrinterW, OpenPrinterW, PRINTER_HANDLE};
use windows_sys::Win32::Storage::Xps::{AbortDoc, EndDoc, EndPage, StartDocW, StartPage, DOCINFOW};
use windows_sys::Win32::UI::Controls::Dialogs::{
    PrintDlgExW, PD_NOCURRENTPAGE, PD_NOPAGENUMS, PD_NOSELECTION, PD_PRINTTOFILE, PD_RESULT_PRINT, PD_RETURNDC, PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGEXW,
    START_PAGE_GENERAL,
};

/// Whether this system prints.
pub const AVAILABLE: bool = true;

/// How a print went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrintOutcome {
    /// The page went to the printer; false when the print dialog was cancelled.
    pub printed: bool,
    /// The "Default printer override" names no printer, so the printer chosen otherwise was used.
    pub invalid_override: bool,
}

/// Whether a printer of this name is installed (`PrinterSettings.IsValid`).
fn printer_exists(name: &str) -> bool {
    let name = wide(name);
    let mut handle: PRINTER_HANDLE = unsafe { std::mem::zeroed() };
    unsafe {
        if OpenPrinterW(name.as_ptr(), &mut handle, std::ptr::null()) != 0 {
            ClosePrinter(handle);
            true
        } else {
            false
        }
    }
}

fn default_printer() -> Option<String> {
    let mut len = 0u32;
    unsafe {
        GetDefaultPrinterW(std::ptr::null_mut(), &mut len);
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        if GetDefaultPrinterW(buf.as_mut_ptr(), &mut len) == 0 {
            return None;
        }
        Some(from_wide(&buf))
    }
}

/// A printer device context, deleted when it goes, on every path.
struct Dc(HDC);

impl Drop for Dc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { DeleteDC(self.0) };
        }
    }
}

/// A printer's device context, with the page setup, copies and orientation of `devmode` when there is one.
fn printer_dc(name: &str, devmode: Option<&DEVMODEW>) -> Dc {
    let driver = wide("WINSPOOL");
    let device = wide(name);
    // The public part of the dialog's settings only: another printer's driver data would not fit this one.
    let mut copy = devmode.copied();
    if let Some(d) = copy.as_mut() {
        d.dmDriverExtra = 0;
        d.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    }
    let pdm = copy.as_ref().map_or(std::ptr::null(), |d| d as *const DEVMODEW);
    Dc(unsafe { CreateDCW(driver.as_ptr(), device.as_ptr(), std::ptr::null(), pdm) })
}

/// What the print dialog chose.
struct DialogChoice {
    dc: Dc,
    /// "Print to file" (`PrinterSettings.PrintToFile`).
    to_file: bool,
    /// The page setup, copies and orientation, for a printer the override puts in its place.
    devmode: Option<DEVMODEW>,
}

/// `WindowsPrintDialog.Show`: the printer, copies and page setup the user picks, as a device context; `None` when
/// cancelled.
fn dialog_dc(owner: isize) -> Result<Option<DialogChoice>, String> {
    let mut data: PRINTDLGEXW = unsafe { std::mem::zeroed() };
    data.lStructSize = std::mem::size_of::<PRINTDLGEXW>() as u32;
    data.hwndOwner = owner as _;
    data.Flags = PD_RETURNDC | PD_NOSELECTION | PD_NOPAGENUMS | PD_USEDEVMODECOPIESANDCOLLATE | PD_NOCURRENTPAGE;
    data.nMinPage = 1;
    data.nMaxPage = 9999;
    data.nCopies = 1;
    data.nStartPage = START_PAGE_GENERAL;
    let hr = unsafe { PrintDlgExW(&mut data) };
    let dc = Dc(data.hDC);
    let devmode = unsafe { read_devmode(data.hDevMode) };
    unsafe {
        if !data.hDevMode.is_null() {
            GlobalFree(data.hDevMode);
        }
        if !data.hDevNames.is_null() {
            GlobalFree(data.hDevNames);
        }
    }
    if hr < 0 {
        return Err(tr(s::PrintHelper_Dialog_failed).replace("{0}", &format!("0x{hr:08X}")));
    }
    if data.dwResultAction != PD_RESULT_PRINT || dc.0.is_null() {
        return Ok(None);
    }
    Ok(Some(DialogChoice { dc, to_file: data.Flags & PD_PRINTTOFILE != 0, devmode }))
}

/// The public part of a `DEVMODE` handle.
unsafe fn read_devmode(handle: HGLOBAL) -> Option<DEVMODEW> {
    if handle.is_null() {
        return None;
    }
    unsafe {
        let p = GlobalLock(handle) as *const DEVMODEW;
        if p.is_null() {
            return None;
        }
        let d = std::ptr::read_unaligned(p);
        GlobalUnlock(handle);
        Some(d)
    }
}

/// Prints one page: `render` gets the sheet's size in hundredths of an inch (`PageBounds`) and returns the page at any
/// size, which is stretched over the whole sheet.
pub fn print_page(owner: isize, show_dialog: bool, printer_override: &str, render: &dyn Fn((u32, u32)) -> image::RgbaImage) -> Result<PrintOutcome, String> {
    // The print dialog's property sheets need COM on this thread, released when the print is over.
    struct Com(bool);
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                unsafe { windows::Win32::System::Com::CoUninitialize() };
            }
        }
    }
    let _com = Com(unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) }.is_ok());
    let mut outcome = PrintOutcome::default();
    let mut to_file = false;
    let mut devmode = None;
    let mut dc = Dc(std::ptr::null_mut());
    if show_dialog {
        match dialog_dc(owner)? {
            Some(choice) => {
                dc = choice.dc;
                to_file = choice.to_file;
                devmode = choice.devmode;
            }
            None => return Ok(outcome),
        }
    }
    // `TryDefaultPrinterOverride`: the override replaces the printer, also the one picked in the dialog, which keeps its
    // copies and page setup.
    let override_name = printer_override.trim();
    if !override_name.is_empty() {
        let replacement = if printer_exists(override_name) { printer_dc(override_name, devmode.as_ref()) } else { Dc(std::ptr::null_mut()) };
        if replacement.0.is_null() {
            outcome.invalid_override = true;
        } else {
            dc = replacement;
        }
    }
    if dc.0.is_null() {
        let name = default_printer().ok_or_else(|| tr(s::PrintHelper_No_printer_installed).to_string())?;
        dc = printer_dc(&name, None);
    }
    if dc.0.is_null() {
        return Err(tr(s::PrintHelper_Printer_not_opened).into());
    }
    outcome.printed = draw_page(&dc, to_file, render)?;
    Ok(outcome)
}

/// Prints the page as one job. False when the user cancelled it: "Print to file" asks for the file's name as the job
/// starts.
fn draw_page(dc: &Dc, to_file: bool, render: &dyn Fn((u32, u32)) -> image::RgbaImage) -> Result<bool, String> {
    let dc = dc.0;
    let (width, height, dpi_x, dpi_y) = unsafe {
        (GetDeviceCaps(dc, PHYSICALWIDTH as i32), GetDeviceCaps(dc, PHYSICALHEIGHT as i32), GetDeviceCaps(dc, LOGPIXELSX as i32), GetDeviceCaps(dc, LOGPIXELSY as i32))
    };
    if width <= 0 || height <= 0 || dpi_x <= 0 || dpi_y <= 0 {
        return Err(tr(s::PrintHelper_No_page_size).into());
    }
    // `PageBounds` in hundredths of an inch.
    let page = ((i64::from(width) * 100 / i64::from(dpi_x)) as u32, (i64::from(height) * 100 / i64::from(dpi_y)) as u32);
    let image = render(page);
    let (w, h) = (image.width(), image.height());
    // BGRA rows, top to bottom (a negative height).
    let mut bgra = image.into_raw();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: -(h as i32),
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..unsafe { std::mem::zeroed() }
    };
    let name = wide("document");
    // "Print to file": the `FILE:` port, which asks for the file's name.
    let file_port = wide("FILE:");
    let output = if to_file { file_port.as_ptr() } else { std::ptr::null() };
    let doc = DOCINFOW { cbSize: std::mem::size_of::<DOCINFOW>() as i32, lpszDocName: name.as_ptr(), lpszOutput: output, lpszDatatype: std::ptr::null(), fwType: 0 };
    unsafe {
        if StartDocW(dc, &doc) <= 0 {
            if GetLastError() == ERROR_CANCELLED {
                return Ok(false);
            }
            return Err(tr(s::PrintHelper_Job_not_started).into());
        }
        if StartPage(dc) <= 0 {
            AbortDoc(dc);
            return Err(tr(s::PrintHelper_Page_not_printed).into());
        }
        // `PageBounds` scaled by the printer's resolution over the whole sheet, from the printable area's corner.
        let drawn = StretchDIBits(dc, 0, 0, width, height, 0, 0, w as i32, h as i32, bgra.as_ptr().cast(), &info, DIB_RGB_COLORS, SRCCOPY);
        if drawn <= 0 {
            // No blank sheet for a page that could not be drawn.
            AbortDoc(dc);
            log::error!("StretchDIBits drew nothing on the printer page");
            return Err(tr(s::PrintHelper_Page_not_printed).into());
        }
        // The spooler can still refuse the page here, a full disk for one.
        if EndPage(dc) <= 0 {
            AbortDoc(dc);
            return Err(tr(s::PrintHelper_Page_not_printed).into());
        }
        if EndDoc(dc) <= 0 {
            return Err(tr(s::PrintHelper_Job_failed).into());
        }
    }
    Ok(true)
}

/// The default printer's sheet in hundredths of an inch (`DefaultPageSettings.Bounds`), for the preview.
pub fn default_page_size() -> Option<(u32, u32)> {
    let name = default_printer()?;
    let dc = printer_dc(&name, None);
    if dc.0.is_null() {
        return None;
    }
    let (w, h, dx, dy) = unsafe {
        (GetDeviceCaps(dc.0, PHYSICALWIDTH as i32), GetDeviceCaps(dc.0, PHYSICALHEIGHT as i32), GetDeviceCaps(dc.0, LOGPIXELSX as i32), GetDeviceCaps(dc.0, LOGPIXELSY as i32))
    };
    (w > 0 && h > 0 && dx > 0 && dy > 0).then(|| ((i64::from(w) * 100 / i64::from(dx)) as u32, (i64::from(h) * 100 / i64::from(dy)) as u32))
}
