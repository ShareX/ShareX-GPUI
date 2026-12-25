//! ShareX icons.
//!
//! The icon packs of ShareX are embedded as SVG files:
//!
//! - **Modern**: line art drawn in `currentColor`, so it follows the theme's text color. Shading uses
//!   `currentColor` at partial opacity, and a fixed color is only used for what a tool puts on the image.
//! - **Vivid** (not in C# ShareX): flat multicolor pictures in fixed colors that work on dark and light backgrounds, on
//!   a 24x24 grid. Only this pack has the pictures of the Tools grid (`tools/`, on a 32x32 grid) and of the main window's
//!   sidebar (`sidebar/`). The glyphs that belong to a control or to text, such as chevrons and the check mark
//!   ([`VIVID_GLYPHS`]), have no Vivid file and stay Modern, in the text's color.
//! - **Legacy**: full-colour icons on a 16x16 grid, with an optional `-white` variant for dark backgrounds.
//!   A key with no Legacy file falls back to its Modern icon, and some keys are Modern in both packs.
//!
//! An icon key is a path such as `app/camera`; its file is `app.camera.svg` in each pack folder.
//! [`rasterize`] renders an icon at an exact pixel size with resvg, so the UI can draw it pixel-aligned.
//!
//! The 4:3 language flags of `ShareX/Resources/Flags` are embedded too ([`flag`]), with [`rasterize_svg`] to draw them.

mod keys;

pub use keys::*;

include!(concat!(env!("OUT_DIR"), "/icon_files.rs"));

/// The icon pack the user picks in Application settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum IconPack {
    #[default]
    Modern,
    Vivid,
    Legacy,
}

impl IconPack {
    /// The packs in the order they are offered.
    pub const ALL: [Self; 3] = [Self::Modern, Self::Vivid, Self::Legacy];

    /// The pack's name in the settings file.
    pub fn name(self) -> &'static str {
        match self {
            Self::Modern => "Modern",
            Self::Vivid => "Vivid",
            Self::Legacy => "Legacy",
        }
    }

    /// The pack the settings file names, in any case; Modern for a name it doesn't know.
    pub fn from_name(name: &str) -> Self {
        Self::ALL.into_iter().find(|pack| pack.name().eq_ignore_ascii_case(name)).unwrap_or_default()
    }
}

fn file(pack: &str, name: &str) -> Option<&'static [u8]> {
    let key = format!("{pack}/{name}.svg");
    ICON_FILES
        .binary_search_by(|(k, _)| (*k).cmp(key.as_str()))
        .ok()
        .map(|i| ICON_FILES[i].1)
}

/// The keys the Vivid pack leaves to Modern: parts of controls and of text, which take the color of what is around them.
pub const VIVID_GLYPHS: [&str; 14] = [
    app::BOLD,
    app::CHECK,
    app::CHEVRON_DOWN,
    app::CHEVRON_LEFT,
    app::CHEVRON_RIGHT,
    app::CHEVRON_UP,
    app::CHEVRONS_UP_DOWN,
    app::CIRCLE,
    app::CLOSE,
    app::GRIP,
    app::ITALIC,
    app::LOADING,
    app::MINUS,
    app::PLUS,
];

/// Keys that stay Modern in every pack: the title bar caption buttons, and the photo, video and audio editor icons.
pub fn is_modern_only(key: &str) -> bool {
    key.starts_with("app/caption-") || key.starts_with("photo-editor/") || key.starts_with("video-editor/") || key.starts_with("audio-editor/")
}

/// The SVG source of `key` in `pack`. `dark_background` selects a Legacy icon's `-white` variant when it has one.
pub fn svg_source(key: &str, pack: IconPack, dark_background: bool) -> Option<&'static [u8]> {
    let name = key.replace('/', ".");
    if pack == IconPack::Vivid
        && !is_modern_only(key)
        && let Some(vivid) = file("vivid", &name)
    {
        return Some(vivid);
    }
    let modern = file("modern", &name)?;

    if pack == IconPack::Legacy
        && !is_modern_only(key)
        && let Some(light) = file("legacy", &name)
    {
        let white = dark_background.then(|| file("legacy", &format!("{name}-white"))).flatten();
        return Some(white.unwrap_or(light));
    }

    Some(modern)
}

/// Whether `key` is a ShareX icon key.
pub fn exists(key: &str) -> bool {
    file("modern", &key.replace('/', ".")).is_some()
}

/// A rasterized icon: straight (not premultiplied) RGBA pixels.
pub struct IconBitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Renders `key` into a `size_px` square, with `currentColor` set to `color` (straight RGBA).
pub fn rasterize(key: &str, pack: IconPack, dark_background: bool, color: [u8; 4], size_px: u32) -> Option<IconBitmap> {
    rasterize_at(key, pack, dark_background, color, size_px as f32, 0.0, 0.0)
}

/// Renders `key` at `size` pixels, offset by the sub-pixel `dx`, `dy` (0..1), into a bitmap large enough to hold
/// it, so an icon at a fractional position is drawn exactly where a vector renderer would draw it.
pub fn rasterize_at(key: &str, pack: IconPack, dark_background: bool, color: [u8; 4], size: f32, dx: f32, dy: f32) -> Option<IconBitmap> {
    let source = svg_source(key, pack, dark_background)?;
    let canvas_w = (size + dx).ceil().max(1.0) as u32;
    let canvas_h = (size + dy).ceil().max(1.0) as u32;

    let text = std::str::from_utf8(source).ok()?;
    let hex = format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2]);
    let text = text.replace("currentColor", &hex);

    let tree = resvg::usvg::Tree::from_str(&text, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(canvas_w, canvas_h)?;
    let view = tree.size();
    let scale = size / view.width().max(view.height());
    let transform = resvg::tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, dx, dy);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let mut bitmap = straight(pixmap);
    // The color's own alpha.
    let alpha = color[3] as u32;
    for px in bitmap.rgba.chunks_exact_mut(4) {
        px[3] = ((px[3] as u32 * alpha + 127) / 255) as u8;
    }
    Some(bitmap)
}

/// The premultiplied pixels of a drawing divided back by their alpha.
fn straight(pixmap: resvg::tiny_skia::Pixmap) -> IconBitmap {
    let (width, height) = (pixmap.width(), pixmap.height());
    let mut rgba = pixmap.take();
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    IconBitmap { width, height, rgba }
}

/// The 4:3 flag of a country (`LanguageFlags.Get`: `Resources/Flags/<country>.svg`, the lower-case country code).
pub fn flag(country: &str) -> Option<&'static [u8]> {
    file("flags", &country.to_ascii_lowercase())
}

/// Renders an SVG stretched to exactly `width` x `height` pixels (`Stretch="Fill"`), in straight RGBA.
pub fn rasterize_svg(svg: &[u8], width: u32, height: u32) -> Option<IconBitmap> {
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width.max(1), height.max(1))?;
    let view = tree.size();
    let transform = resvg::tiny_skia::Transform::from_scale(width as f32 / view.width(), height as f32 / view.height());
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(straight(pixmap))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_are_embedded_and_drawn() {
        for country in ["us", "ye", "cz", "dk", "br", "tw"] {
            let svg = flag(country).unwrap_or_else(|| panic!("missing flag {country}"));
            let bmp = rasterize_svg(svg, 32, 24).unwrap();
            assert_eq!((bmp.width, bmp.height), (32, 24));
            // A flag covers its whole rectangle.
            assert!(bmp.rgba.chunks_exact(4).all(|p| p[3] == 255), "{country} has holes");
        }
        assert!(flag("US").is_some());
        assert!(flag("xx").is_none());
        // A flag is not an icon key.
        assert!(!exists("flags/us"));
    }

    #[test]
    fn every_editor_key_exists() {
        for key in [
            image_editor::SELECT,
            image_editor::RECTANGLE,
            image_editor::REGION,
            app::CHEVRON_DOWN,
            app::FILE,
            app::CLIPBOARD,
            app::SAVE,
            app::SAVE_AS,
            app::PIN,
            app::PRINTER,
            app::CLOUD_UPLOAD,
            app::ZOOM_IN,
        ] {
            assert!(exists(key), "missing icon {key}");
        }
    }

    #[test]
    fn legacy_falls_back_to_modern() {
        assert!(svg_source(app::CAPTION_CLOSE, IconPack::Legacy, true).is_some());
        assert_eq!(
            svg_source(app::CAPTION_CLOSE, IconPack::Legacy, false),
            svg_source(app::CAPTION_CLOSE, IconPack::Modern, false)
        );
    }

    #[test]
    fn pack_names_round_trip() {
        for pack in IconPack::ALL {
            assert_eq!(IconPack::from_name(pack.name()), pack);
            assert_eq!(IconPack::from_name(&pack.name().to_uppercase()), pack);
        }
        assert_eq!(IconPack::from_name("Other"), IconPack::Modern);
    }

    #[test]
    fn vivid_falls_back_to_modern() {
        assert_eq!(svg_source(app::CAPTION_CLOSE, IconPack::Vivid, true), svg_source(app::CAPTION_CLOSE, IconPack::Modern, true));
        // Its pictures are its own.
        for key in [tools::COLOR_PICKER, sidebar::CAPTURE] {
            assert!(svg_source(key, IconPack::Vivid, false).is_some(), "{key}");
            assert!(svg_source(key, IconPack::Modern, false).is_none(), "{key}");
            assert!(svg_source(key, IconPack::Legacy, false).is_none(), "{key}");
        }
    }

    /// Every icon that isn't Modern in each pack has a Vivid picture in colors of its own, except the glyphs.
    #[test]
    fn every_icon_but_the_glyphs_is_vivid() {
        let keys: Vec<String> = ICON_FILES.iter().filter_map(|(k, _)| Some(k.strip_prefix("modern/")?.strip_suffix(".svg")?.replacen('.', "/", 1))).collect();
        for key in keys.iter().filter(|key| !is_modern_only(key)) {
            let picture = svg_source(key, IconPack::Vivid, true).unwrap();
            let own = picture != svg_source(key, IconPack::Modern, true).unwrap();
            assert_eq!(own, !VIVID_GLYPHS.contains(&key.as_str()), "{key}");
            if own {
                assert!(!std::str::from_utf8(picture).unwrap().contains("currentColor"), "{key}");
                let bmp = rasterize(key, IconPack::Vivid, true, [255; 4], 16).unwrap();
                assert!(bmp.rgba.chunks_exact(4).filter(|p| p[3] > 128).count() > 12, "{key} is drawn");
            }
        }
    }

    /// A Vivid picture has its own colors, whatever color and background it is drawn with.
    #[test]
    fn vivid_pictures_are_multicolor() {
        let draw = |dark, color| rasterize(tools::COLOR_PICKER, IconPack::Vivid, dark, color, 32).unwrap().rgba;
        let picture = draw(true, [255, 0, 0, 255]);
        assert_eq!(picture, draw(false, [0, 0, 255, 255]));
        let has = |f: fn(&[u8]) -> bool| picture.chunks_exact(4).any(|p| p[3] == 255 && f(p));
        assert!(has(|p| p[0] > 200 && p[2] < 100) && has(|p| p[2] > 200 && p[0] < 100), "red and blue");
    }

    #[test]
    fn rasterizes_in_color() {
        let bmp = rasterize(image_editor::RECTANGLE, IconPack::Modern, true, [255, 0, 0, 255], 20).unwrap();
        assert_eq!(bmp.rgba.len(), 20 * 20 * 4);
        assert!(bmp.rgba.chunks_exact(4).any(|p| p[3] == 255 && p[0] == 255 && p[1] == 0));
    }
}
