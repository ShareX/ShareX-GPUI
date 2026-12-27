//! The Cursor tool's images (`WindowsCursorBitmapRenderer`): the split, no-move and pan cursors are bundled `.cur`
//! files; the others are the system cursors (Windows), or, where the platform gives none, drawn in code.

use image::RgbaImage;
use sharex_annotate::CursorType;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// `BundledCursors`.
fn bundled(t: CursorType) -> Option<&'static [u8]> {
    Some(match t {
        CursorType::HSplit => include_bytes!("../assets/cursors/hsplit.cur"),
        CursorType::VSplit => include_bytes!("../assets/cursors/vsplit.cur"),
        CursorType::NoMove2D => include_bytes!("../assets/cursors/nomove2d.cur"),
        CursorType::NoMoveHoriz => include_bytes!("../assets/cursors/nomoveh.cur"),
        CursorType::NoMoveVert => include_bytes!("../assets/cursors/nomovev.cur"),
        CursorType::PanEast => include_bytes!("../assets/cursors/east.cur"),
        CursorType::PanNE => include_bytes!("../assets/cursors/ne.cur"),
        CursorType::PanNorth => include_bytes!("../assets/cursors/north.cur"),
        CursorType::PanNW => include_bytes!("../assets/cursors/nw.cur"),
        CursorType::PanSE => include_bytes!("../assets/cursors/se.cur"),
        CursorType::PanSouth => include_bytes!("../assets/cursors/south.cur"),
        CursorType::PanSW => include_bytes!("../assets/cursors/sw.cur"),
        CursorType::PanWest => include_bytes!("../assets/cursors/west.cur"),
        _ => return None,
    })
}

/// `FallbackCursorIds`: the `IDC_*` ids of the system cursors.
fn system_id(t: CursorType) -> Option<u32> {
    Some(match t {
        CursorType::AppStarting => 32650,
        CursorType::Arrow | CursorType::Default => 32512,
        CursorType::Cross => 32515,
        CursorType::Hand => 32649,
        CursorType::Help => 32651,
        CursorType::IBeam => 32513,
        CursorType::No => 32648,
        CursorType::SizeAll => 32646,
        CursorType::SizeNESW => 32643,
        CursorType::SizeNS => 32645,
        CursorType::SizeNWSE => 32642,
        CursorType::SizeWE => 32644,
        CursorType::UpArrow => 32516,
        CursorType::WaitCursor => 32514,
        _ => return None,
    })
}

/// Decodes a `.cur` file (`sharex_ui::cursor::decode_cur`, shared with ShareX's own cursors).
pub fn decode_cur(data: &[u8]) -> Option<RgbaImage> {
    sharex_ui::cursor::decode_cur(data).map(|c| c.image)
}

/// The image of a cursor type (`CreateAnnotationBitmap`), cached: the bundled one, the system cursor, or one drawn in
/// code where the platform gives no system images (#1517).
pub fn cursor_image(t: CursorType) -> Option<RgbaImage> {
    static CACHE: OnceLock<Mutex<HashMap<CursorType, Option<RgbaImage>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    cache
        .entry(t)
        .or_insert_with(|| match bundled(t) {
            Some(data) => decode_cur(data),
            None => system_id(t).and_then(sharex_capture::system_cursor_image).or_else(|| crate::drawn_cursors::drawn_cursor(t)),
        })
        .clone()
}

/// The cursor fitted into a `size` square for the picker (`GetPreviewBitmap`: scaled to the square less 4 px, centred).
pub fn preview(t: CursorType, size: u32) -> Option<std::sync::Arc<gpui::RenderImage>> {
    thread_local! {
        static PREVIEWS: std::cell::RefCell<HashMap<(CursorType, u32), Option<std::sync::Arc<gpui::RenderImage>>>> = Default::default();
    }
    PREVIEWS.with(|p| {
        p.borrow_mut()
            .entry((t, size))
            .or_insert_with(|| {
                let image = cursor_image(t)?;
                let canvas = size.max(16);
                let fit = (canvas - 4) as f32;
                let scale = (fit / image.width() as f32).min(fit / image.height() as f32);
                let (w, h) = (((image.width() as f32 * scale).round() as u32).max(1), ((image.height() as f32 * scale).round() as u32).max(1));
                let scaled = sharex_imaging::resize_filtered(&image, w, h, image::imageops::FilterType::Triangle);
                let mut out = RgbaImage::new(canvas, canvas);
                image::imageops::overlay(&mut out, &scaled, ((canvas - w) / 2) as i64, ((canvas - h) / 2) as i64);
                Some(crate::surface::render_image(&out, 0, 0, canvas, canvas))
            })
            .clone()
    })
}

/// `CursorTypeDisplayNameConverter`.
pub fn display_name(t: CursorType) -> &'static str {
    use sharex_l10n::image_editor as s;
    sharex_l10n::tr(match t {
        CursorType::AppStarting => s::CursorTypeDisplayNameConverter_AppStarting,
        CursorType::Arrow => s::CursorTypeDisplayNameConverter_Arrow,
        CursorType::Cross => s::CursorTypeDisplayNameConverter_Cross,
        CursorType::Default => s::CursorTypeDisplayNameConverter_Default,
        CursorType::Hand => s::CursorTypeDisplayNameConverter_Hand,
        CursorType::Help => s::CursorTypeDisplayNameConverter_Help,
        CursorType::HSplit => s::CursorTypeDisplayNameConverter_HSplit,
        CursorType::IBeam => s::CursorTypeDisplayNameConverter_IBeam,
        CursorType::No => s::CursorTypeDisplayNameConverter_No,
        CursorType::NoMove2D => s::CursorTypeDisplayNameConverter_NoMove2D,
        CursorType::NoMoveHoriz => s::CursorTypeDisplayNameConverter_NoMoveHoriz,
        CursorType::NoMoveVert => s::CursorTypeDisplayNameConverter_NoMoveVert,
        CursorType::PanEast => s::CursorTypeDisplayNameConverter_PanEast,
        CursorType::PanNE => s::CursorTypeDisplayNameConverter_PanNE,
        CursorType::PanNorth => s::CursorTypeDisplayNameConverter_PanNorth,
        CursorType::PanNW => s::CursorTypeDisplayNameConverter_PanNW,
        CursorType::PanSE => s::CursorTypeDisplayNameConverter_PanSE,
        CursorType::PanSouth => s::CursorTypeDisplayNameConverter_PanSouth,
        CursorType::PanSW => s::CursorTypeDisplayNameConverter_PanSW,
        CursorType::PanWest => s::CursorTypeDisplayNameConverter_PanWest,
        CursorType::SizeAll => s::CursorTypeDisplayNameConverter_SizeAll,
        CursorType::SizeNESW => s::CursorTypeDisplayNameConverter_SizeNESW,
        CursorType::SizeNS => s::CursorTypeDisplayNameConverter_SizeNS,
        CursorType::SizeNWSE => s::CursorTypeDisplayNameConverter_SizeNWSE,
        CursorType::SizeWE => s::CursorTypeDisplayNameConverter_SizeWE,
        CursorType::UpArrow => s::CursorTypeDisplayNameConverter_UpArrow,
        CursorType::VSplit => s::CursorTypeDisplayNameConverter_VSplit,
        CursorType::WaitCursor => s::CursorTypeDisplayNameConverter_WaitCursor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_cursors_decode() {
        for t in CursorType::ALL {
            if let Some(data) = bundled(t) {
                let image = decode_cur(data).unwrap_or_else(|| panic!("{t:?} did not decode"));
                assert!(image.width() > 0 && image.pixels().any(|p| p.0[3] > 0), "{t:?} is empty");
            }
        }
    }

    /// #1517: every type has an image on every platform, as the Cursor tool places nothing without one.
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn every_cursor_type_has_an_image_off_windows() {
        for t in CursorType::ALL {
            let image = cursor_image(t).unwrap_or_else(|| panic!("{t:?} has no image"));
            assert!(image.width() > 0 && image.pixels().any(|p| p.0[3] > 0), "{t:?} is empty");
        }
        assert!(cursor_image(CursorType::Default).is_some() && cursor_image(CursorType::Arrow).is_some());
    }
}
