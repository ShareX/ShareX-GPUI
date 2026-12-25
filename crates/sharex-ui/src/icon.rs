//! `IconPresenter`: draws a ShareX icon at the pixel size it is shown at, in a given color.

use crate::Theme;
use gpui::{
    canvas, div, px, App, Corners, InteractiveElement, IntoElement, ParentElement, RenderImage, RenderOnce, StatefulInteractiveElement,
    Styled, Window,
};
use sharex_icons::IconPack;
use sharex_theme::Rgba8;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Key, color, size and sub-pixel offset in 1/8 device pixels, pack, dark background.
type Key = (&'static str, u32, u32, u32, u32, IconPack, bool);

/// How many icon drawings are kept: every icon the app shows at its sizes, colours and offsets fits several times.
const MAX_ICONS: usize = 4096;

fn cache() -> &'static Mutex<HashMap<Key, Option<Arc<RenderImage>>>> {
    static CACHE: OnceLock<Mutex<HashMap<Key, Option<Arc<RenderImage>>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// A rasterized icon ready to paint, cached by key, color, pixel size and pack.
pub fn render_image(key: &'static str, color: Rgba8, size_px: f32, dx: f32, dy: f32, pack: IconPack, dark: bool) -> Option<Arc<RenderImage>> {
    let q = |v: f32| (v * 8.0).round() as u32;
    let cache_key = (key, color.to_u32_rgba(), q(size_px), q(dx), q(dy), pack, dark);
    let (dx, dy) = (q(dx) as f32 / 8.0, q(dy) as f32 / 8.0);
    let mut map = cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // Each accent colour dragged through in Application settings is a new colour for every accent icon: the cache
    // starts again past this many drawings rather than keep them all for the session.
    if map.len() >= MAX_ICONS && !map.contains_key(&cache_key) {
        map.clear();
    }
    map.entry(cache_key)
        .or_insert_with(|| {
            let bmp = sharex_icons::rasterize_at(key, pack, dark, [color.r, color.g, color.b, color.a], size_px, dx, dy)?;
            Some(crate::to_render_image(image::RgbaImage::from_raw(bmp.width, bmp.height, bmp.rgba)?))
        })
        .clone()
}

/// An icon element. `size` is the `FontSize` of the Avalonia `IconPresenter`, in pixels.
#[derive(IntoElement)]
pub struct Icon {
    key: &'static str,
    size: f32,
    color: Rgba8,
    opacity: f32,
    pack: Option<IconPack>,
    /// Whether the icon stands on an accent fill ([`Icon::on_accent`]).
    on_accent: bool,
    /// The colour while the button around it is hovered or pressed ([`Icon::hover_color`]).
    hover: Option<Rgba8>,
}

pub fn icon(key: &'static str, size: f32, color: Rgba8) -> Icon {
    Icon { key, size, color, opacity: 1.0, pack: None, on_accent: false, hover: None }
}

impl Icon {
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// Draws the icon in `color` while the ShareX button around it is hovered or pressed: the nearest element in
    /// [`crate::controls::BUTTON_GROUP`], which every button frame of [`crate::controls`] is. An `IconPresenter` with no
    /// `Foreground` of its own inherits it from the button's content presenter, which Fluent recolours by state (#514).
    pub fn hover_color(mut self, color: Rgba8) -> Self {
        self.hover = Some(color);
        self
    }

    /// Draws the icon from `pack` instead of the theme's pack (`IconPackScope.Pack`), for previews of a pack.
    pub fn pack(mut self, pack: IconPack) -> Self {
        self.pack = Some(pack);
        self
    }

    /// Marks an icon that stands on an accent fill, such as a primary button's or a selected row's. The Vivid pack's
    /// colours can be the accent's own there, so it draws the one-colour Modern icon in the fill's foreground instead.
    pub fn on_accent(mut self, on_accent: bool) -> Self {
        self.on_accent = on_accent;
        self
    }
}

/// The pack an icon is drawn from when the theme's is `pack`, on an accent fill or not ([`Icon::on_accent`]).
fn shown_pack(pack: IconPack, on_accent: bool) -> IconPack {
    if on_accent && pack == IconPack::Vivid { IconPack::Modern } else { pack }
}

impl RenderOnce for Icon {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx);
        let dark = theme.palette.is_dark();
        let Icon { key, size, color, opacity, pack, on_accent, hover } = self;
        let pack = pack.unwrap_or_else(|| shown_pack(theme.icon_pack, on_accent));
        let faded = |c: Rgba8| c.with_alpha((c.a as f32 * opacity).round() as u8);
        let base = div().size(px(size)).flex_none();
        match hover.filter(|&h| h != color) {
            None => base.child(raster(key, faded(color), pack, dark)),
            // Both colours are laid out on top of each other and the button group's state picks the one shown: GPUI
            // takes styles, not paint closures, from a group's hover and active state. Opacity rather than visibility,
            // because a hidden element registers no listeners, so it would miss the press that `group_active` tracks.
            Some(hover) => {
                let group = crate::controls::BUTTON_GROUP;
                let layer = |id: &'static str| div().id(id).absolute().inset_0();
                base.relative()
                    .child(
                        layer("rest")
                            .group_hover(group, |s| s.opacity(0.0))
                            .group_active(group, |s| s.opacity(0.0))
                            .child(raster(key, faded(color), pack, dark)),
                    )
                    .child(
                        layer("hover")
                            .opacity(0.0)
                            .group_hover(group, |s| s.opacity(1.0))
                            .group_active(group, |s| s.opacity(1.0))
                            .child(raster(key, faded(hover), pack, dark)),
                    )
            }
        }
    }
}

/// The icon rasterized in `color` at the exact device position: the whole-pixel origin plus the sub-pixel offset baked
/// into the bitmap, so nothing is resampled.
fn raster(key: &'static str, color: Rgba8, pack: IconPack, dark: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let scale = window.scale_factor();
            let size_px = f32::from(bounds.size.width) * scale;
            let (x, y) = (f32::from(bounds.origin.x) * scale, f32::from(bounds.origin.y) * scale);
            let (fx, fy) = (x.floor(), y.floor());
            if let Some(image) = render_image(key, color, size_px, x - fx, y - fy, pack, dark) {
                let s = image.size(0);
                let snapped = gpui::Bounds::new(
                    gpui::point(px(fx / scale), px(fy / scale)),
                    gpui::size(px(s.width.0 as f32 / scale), px(s.height.0 as f32 / scale)),
                );
                let _ = window.paint_image(snapped, snapped, Corners::default(), image, 0, false);
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the Vivid pack gives way on an accent fill; a Legacy icon keeps its own colours there, as in C#.
    #[test]
    fn a_vivid_icon_is_one_colour_on_an_accent_fill() {
        assert_eq!(shown_pack(IconPack::Vivid, true), IconPack::Modern);
        assert_eq!(shown_pack(IconPack::Vivid, false), IconPack::Vivid);
        for on_accent in [false, true] {
            assert_eq!(shown_pack(IconPack::Legacy, on_accent), IconPack::Legacy);
            assert_eq!(shown_pack(IconPack::Modern, on_accent), IconPack::Modern);
        }
    }
}
