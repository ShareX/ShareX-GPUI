//! Printing an image (`TaskHelpers.PrintImage`, `PrintHelper`): the Print window first, unless "Don't show print
//! settings dialog" is on; then the system's print dialog when "Show Windows print dialog" is on (or the default
//! printer, or the "Default printer override"), and one page with the image placed by the print settings.
//!
//! A page is drawn as `PrintHelper.RenderImagePage` does: white, three pixels per hundredth of an inch, the image inside
//! the margin, turned a quarter when its orientation is not the page's ("Auto rotate image"), and scaled to fit ("Auto
//! scale image", larger only with "Allow image to enlarge", centred with "Center image position"), or at one hundredth
//! of an inch per pixel otherwise.
//!
//! Windows prints with GDI and macOS with `NSPrintOperation` ([`crate::sys::print`]); on Linux there is no printing yet,
//! as in the reference, whose `PrintHelper.Print` needs Windows.

use crate::state::AppState;
use gpui::App;
use image::RgbaImage;
use serde_json::Value;
use sharex_core::settings::ApplicationConfig;
use std::sync::Arc;

/// Pixels per hundredth of an inch on a rendered page.
const SUPERSAMPLE: u32 = 3;

/// `PrintSettings` (`ApplicationConfig.PrintSettings`). Its `TextFont` stays in the config's other values for
/// round-tripping only (#1765): 22.5 prints only images (`PrintHelper(string)` has no caller and no window sets the
/// font), so there is no text printing to use it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintSettings {
    /// In hundredths of an inch, on every side.
    pub margin: i32,
    pub auto_rotate_image: bool,
    pub auto_scale_image: bool,
    pub allow_enlarge_image: bool,
    pub center_image: bool,
    pub show_print_dialog: bool,
    pub default_printer_override: String,
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            margin: 5,
            auto_rotate_image: true,
            auto_scale_image: true,
            allow_enlarge_image: false,
            center_image: false,
            show_print_dialog: true,
            default_printer_override: String::new(),
        }
    }
}

impl PrintSettings {
    /// The settings as stored, each missing value at its default.
    pub fn load(config: &ApplicationConfig) -> Self {
        let d = Self::default();
        Self {
            margin: config.other_i64("PrintSettings.Margin", i64::from(d.margin)).clamp(0, 1000) as i32,
            auto_rotate_image: config.other_bool("PrintSettings.AutoRotateImage", d.auto_rotate_image),
            auto_scale_image: config.other_bool("PrintSettings.AutoScaleImage", d.auto_scale_image),
            allow_enlarge_image: config.other_bool("PrintSettings.AllowEnlargeImage", d.allow_enlarge_image),
            center_image: config.other_bool("PrintSettings.CenterImage", d.center_image),
            show_print_dialog: config.other_bool("PrintSettings.ShowPrintDialog", d.show_print_dialog),
            default_printer_override: config.other_str("PrintSettings.DefaultPrinterOverride"),
        }
    }

    /// Stores the options the Print window changes (the reference edits the settings object itself).
    pub fn store_options(&self, config: &mut ApplicationConfig) {
        config.set_other("PrintSettings.Margin", Value::from(self.margin));
        config.set_other("PrintSettings.AutoRotateImage", Value::Bool(self.auto_rotate_image));
        config.set_other("PrintSettings.AutoScaleImage", Value::Bool(self.auto_scale_image));
        config.set_other("PrintSettings.AllowEnlargeImage", Value::Bool(self.allow_enlarge_image));
        config.set_other("PrintSettings.CenterImage", Value::Bool(self.center_image));
    }
}

/// `PrintHelper.RenderImagePage`: `source` on a white page of `page` hundredths of an inch, drawn at
/// [`SUPERSAMPLE`] pixels per hundredth.
pub fn render_image_page(source: &RgbaImage, page: (u32, u32), settings: &PrintSettings) -> RgbaImage {
    let (page_w, page_h) = page;
    let mut out = RgbaImage::from_pixel(page_w * SUPERSAMPLE, page_h * SUPERSAMPLE, image::Rgba([255, 255, 255, 255]));
    // `rectangle.Inflate(-Margin, -Margin)`.
    let margin = i64::from(settings.margin);
    let (rx, ry) = (margin, margin);
    let (rw, rh) = (i64::from(page_w) - 2 * margin, i64::from(page_h) - 2 * margin);
    if rw <= 0 || rh <= 0 || source.width() == 0 || source.height() == 0 {
        return out;
    }
    let rotate = settings.auto_rotate_image
        && ((rw > rh && source.width() < source.height()) || (rw < rh && source.width() > source.height()));
    let rotated;
    let image = if rotate {
        // `RotateFlipInPlace(rotated, 1)`: a quarter turn clockwise.
        rotated = image::imageops::rotate90(source);
        &rotated
    } else {
        source
    };
    let (iw, ih) = (image.width() as f64, image.height() as f64);
    let (x, y, w, h) = if settings.auto_scale_image {
        let mut scale = (rw as f64 / iw).min(rh as f64 / ih);
        if !settings.allow_enlarge_image {
            scale = scale.min(1.0);
        }
        let (w, h) = (iw * scale, ih * scale);
        let (mut x, mut y) = (rx as f64, ry as f64);
        if settings.center_image {
            x += (rw as f64 - w) / 2.0;
            y += (rh as f64 - h) / 2.0;
        }
        (x, y, w, h)
    } else {
        (rx as f64, ry as f64, iw, ih)
    };
    let s = f64::from(SUPERSAMPLE);
    let (dw, dh) = (((w * s).round() as i64).max(1), ((h * s).round() as i64).max(1));
    let (ox, oy) = ((x * s).round() as i64, (y * s).round() as i64);
    // `canvas.ClipRect(rectangle)`: only the page pixels inside the margin and under the image are drawn, each sampled
    // from the image where it lands, so nothing larger than the page is ever made.
    let clip = ((rx as f64 * s) as i64, (ry as f64 * s) as i64, ((rx + rw) as f64 * s) as i64, ((ry + rh) as f64 * s) as i64);
    let (x0, y0) = (clip.0.max(ox), clip.1.max(oy));
    let (x1, y1) = (clip.2.min(ox + dw).min(i64::from(out.width())), clip.3.min(oy + dh).min(i64::from(out.height())));
    let (sx, sy) = (iw / dw as f64, ih / dh as f64);
    for ty in y0.max(0)..y1 {
        let (fy0, fy1) = ((ty - oy) as f64 * sy, (ty - oy + 1) as f64 * sy);
        for tx in x0.max(0)..x1 {
            let (fx0, fx1) = ((tx - ox) as f64 * sx, (tx - ox + 1) as f64 * sx);
            let [r, g, b, a] = sample(image, fx0, fx1, fy0, fy1);
            if a <= 0.0 {
                continue;
            }
            // Premultiplied over white-backed paper.
            let dst = out.get_pixel_mut(tx as u32, ty as u32);
            for (c, v) in [r, g, b].into_iter().enumerate() {
                dst[c] = (v + f64::from(dst[c]) * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// The image's colour over the source span `[x0, x1) x [y0, y1)`, premultiplied (red, green and blue times alpha, alpha
/// from 0 to 1), so transparent pixels add no colour: the average of the pixels the span covers when it covers more than
/// one (shrinking), bilinear at its centre otherwise (enlarging).
fn sample(image: &RgbaImage, x0: f64, x1: f64, y0: f64, y1: f64) -> [f64; 4] {
    let (w, h) = (image.width() as i64, image.height() as i64);
    let premul = |x: i64, y: i64| {
        let p = image.get_pixel(x.clamp(0, w - 1) as u32, y.clamp(0, h - 1) as u32);
        let a = f64::from(p[3]) / 255.0;
        [f64::from(p[0]) * a, f64::from(p[1]) * a, f64::from(p[2]) * a, a]
    };
    if x1 - x0 > 1.0 || y1 - y0 > 1.0 {
        let (ax, bx) = ((x0.floor() as i64).max(0), (x1.ceil() as i64).min(w).max(1));
        let (ay, by) = ((y0.floor() as i64).max(0), (y1.ceil() as i64).min(h).max(1));
        let mut sum = [0.0; 4];
        let mut n = 0.0;
        for y in ay..by {
            for x in ax..bx {
                let v = premul(x, y);
                for c in 0..4 {
                    sum[c] += v[c];
                }
                n += 1.0;
            }
        }
        return if n > 0.0 { sum.map(|v| v / n) } else { [0.0; 4] };
    }
    let (cx, cy) = ((x0 + x1) / 2.0 - 0.5, (y0 + y1) / 2.0 - 0.5);
    let (fx, fy) = (cx.floor(), cy.floor());
    let (tx, ty) = (cx - fx, cy - fy);
    let (ix, iy) = (fx as i64, fy as i64);
    let (p00, p10, p01, p11) = (premul(ix, iy), premul(ix + 1, iy), premul(ix, iy + 1), premul(ix + 1, iy + 1));
    let mut out = [0.0; 4];
    for c in 0..4 {
        let top = p00[c] * (1.0 - tx) + p10[c] * tx;
        let bottom = p01[c] * (1.0 - tx) + p11[c] * tx;
        out[c] = top * (1.0 - ty) + bottom * ty;
    }
    out
}

/// `TaskHelpers.PrintImage`: the Print window, or straight to the printer with "Don't show print settings dialog".
pub fn print_image(image: Arc<RgbaImage>, cx: &mut App) {
    let config = &AppState::get(cx).config;
    let settings = PrintSettings::load(config);
    if config.other_bool("DontShowPrintSettingsDialog", false) {
        print(image, settings, cx);
    } else {
        // `owner: MainWindowIntegration.Instance`.
        crate::print_window::show(image, settings, false, crate::main_window::handle(cx), cx);
    }
}

/// `PrintHelper.Print` with the active window as the print dialog's owner, or ShareX's hidden owner window.
pub fn print(image: Arc<RgbaImage>, settings: PrintSettings, cx: &mut App) {
    let owner = cx.active_window().and_then(|w| w.update(cx, |_, window, _| crate::platform::native_handle(window)).ok()).filter(|h| *h != 0);
    print_then(image, settings, owner, |_| {}, cx);
}

/// `PrintHelper.Print`: on a thread of its own, as the system's print dialog and the spooler block, owned by `owner`
/// (the print dialog needs one: one of ShareX's windows without it); `then` runs once it is over. An invalid
/// "Default printer override" prints on the default printer after saying so (`PrintHelper_Invalid_printer_message`).
pub fn print_then(image: Arc<RgbaImage>, settings: PrintSettings, owner: Option<isize>, then: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    if !crate::sys::print::AVAILABLE {
        log::warn!("printing is not available on this platform");
        then(cx);
        return;
    }
    // Without one, any of ShareX's windows (the main window is always there, perhaps hidden).
    let owner = owner.or_else(|| cx.windows().into_iter().find_map(|w| w.update(cx, |_, window, _| crate::platform::native_handle(window)).ok().filter(|h| *h != 0))).unwrap_or(0);
    let (sender, receiver) = async_channel::bounded(1);
    let job_settings = settings.clone();
    let spawned = std::thread::Builder::new().name("sharex-print".into()).spawn(move || {
        let result = crate::sys::print::print_page(owner, job_settings.show_print_dialog, &job_settings.default_printer_override, &|page| {
            render_image_page(&image, page, &job_settings)
        });
        let _ = sender.send_blocking(result);
    });
    if let Err(e) = spawned {
        log::error!("cannot start printing: {e}");
        then(cx);
        return;
    }
    cx.spawn(async move |cx| {
        let Ok(result) = receiver.recv().await else { return cx.update(then) };
        cx.update(|cx| then(cx));
        cx.update(|cx| match result {
            Ok(outcome) => {
                if outcome.invalid_override {
                    let message = sharex_l10n::tr(sharex_l10n::helpers::PrintHelper_Invalid_printer_message).replace("{0}", &settings.default_printer_override);
                    let caption = sharex_l10n::tr(sharex_l10n::helpers::PrintHelper_Invalid_printer_name);
                    let mb = crate::message_box::MessageBox::new(message, caption, crate::message_box::Buttons::Ok).icon(crate::message_box::Icon::Information);
                    crate::message_box::show_over_active(mb, |_, _, _| {}, cx);
                }
            }
            Err(e) => {
                log::error!("printing failed: {e}");
                let text = sharex_l10n::tr(sharex_l10n::helpers::PrintHelper_Printing_failed).replace("{0}", &e);
                crate::message_box::show_over_active(crate::message_box::MessageBox::error(text), |_, _, _| {}, cx);
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 0, 255]))
    }

    /// The black area on a page: its left, top, right and bottom, in page pixels.
    fn ink(page: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
        let mut b: Option<(u32, u32, u32, u32)> = None;
        for (x, y, p) in page.enumerate_pixels() {
            if p[0] < 128 {
                b = Some(match b {
                    None => (x, y, x, y),
                    Some((l, t, r, bo)) => (l.min(x), t.min(y), r.max(x), bo.max(y)),
                });
            }
        }
        b
    }

    #[test]
    fn a_small_image_stays_its_size_inside_the_margin() {
        // 100 x 50 pixels on a 400 x 300 page: not enlarged, at the margin's corner.
        let page = render_image_page(&solid(100, 50), (400, 300), &PrintSettings::default());
        assert_eq!((page.width(), page.height()), (1200, 900));
        assert_eq!(ink(&page), Some((15, 15, 15 + 300 - 1, 15 + 150 - 1)));
    }

    #[test]
    fn centering_and_enlarging_fill_the_page() {
        let settings = PrintSettings { allow_enlarge_image: true, center_image: true, margin: 0, ..Default::default() };
        // 200 x 100 on a 400 x 300 page: scaled by 2 to 400 x 200, centred vertically.
        let page = render_image_page(&solid(200, 100), (400, 300), &settings);
        assert_eq!(ink(&page), Some((0, 150, 1199, 749)));
    }

    #[test]
    fn a_portrait_image_turns_on_a_landscape_page() {
        let settings = PrintSettings { margin: 0, allow_enlarge_image: true, ..Default::default() };
        // 50 x 200 on 400 x 100: turned to 200 x 50, then scaled by 2 to 400 x 100.
        let page = render_image_page(&solid(50, 200), (400, 100), &settings);
        assert_eq!(ink(&page), Some((0, 0, 1199, 299)));
        // Without auto rotate it stays upright: scaled to 25 x 100.
        let upright = render_image_page(&solid(50, 200), (400, 100), &PrintSettings { auto_rotate_image: false, ..settings });
        assert_eq!(ink(&upright), Some((0, 0, 74, 299)));
    }

    #[test]
    fn without_auto_scale_the_image_is_clipped_to_the_margin() {
        let settings = PrintSettings { auto_scale_image: false, margin: 10, ..Default::default() };
        let page = render_image_page(&solid(1000, 1000), (100, 100), &settings);
        assert_eq!(ink(&page), Some((30, 30, 269, 269)));
    }

    #[test]
    fn transparent_pixels_leave_no_dark_fringe() {
        // A white square in a transparent frame, shrunk: the frame's (0, 0, 0, 0) pixels must not darken the edge.
        let mut image = RgbaImage::from_pixel(40, 40, image::Rgba([0, 0, 0, 0]));
        for y in 10..30 {
            for x in 10..30 {
                image.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        let settings = PrintSettings { margin: 0, ..Default::default() };
        let page = render_image_page(&image, (20, 20), &settings);
        assert!(page.pixels().all(|p| p[0] == 255 && p[1] == 255 && p[2] == 255), "the page stays white");
    }

    #[test]
    fn a_huge_image_without_auto_scale_draws_only_what_fits() {
        // Not enlarged to its full size first: a page of 100 x 100 takes only its own pixels.
        let settings = PrintSettings { auto_scale_image: false, margin: 0, ..Default::default() };
        let page = render_image_page(&solid(3_000, 3_000), (100, 100), &settings);
        assert_eq!(ink(&page), Some((0, 0, 299, 299)));
    }

    #[test]
    fn a_margin_wider_than_the_page_prints_a_blank_page() {
        let settings = PrintSettings { margin: 60, ..Default::default() };
        assert_eq!(ink(&render_image_page(&solid(10, 10), (100, 100), &settings)), None);
    }

    #[test]
    fn the_settings_round_trip_through_the_config() {
        let mut config = ApplicationConfig::default();
        assert_eq!(PrintSettings::load(&config), PrintSettings::default());
        let changed = PrintSettings { margin: 20, auto_rotate_image: false, center_image: true, ..Default::default() };
        changed.store_options(&mut config);
        assert_eq!(PrintSettings::load(&config), changed);
    }
}
