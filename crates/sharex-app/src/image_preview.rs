//! The image preview of the Before upload, After capture, After upload and Clipboard upload windows: the image on the
//! image viewer's checkerboard, shown at its own size and shrunk to fit only when it is larger than the card, with the
//! image's size in a badge at the bottom centre while the pointer is over it. A left press opens the image viewer; a
//! right press over the image asks the window for its menu.
//!
//! It fills the card it is put in (`absolute`, `inset_0`), so the window keeps its own card, size and empty state.

use crate::image_viewer::model::{centred, fit_down_only};
use gpui::{
    canvas, div, point, px, size, App, Bounds, Corners, ElementId, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Point, RenderImage, RenderOnce, Styled, Window,
};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::hsla;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// `Image Margin="10"`: the room around the image.
const MARGIN: f32 = 10.0;
/// The inner radius of a 6px rounded card with a 1px border.
const RADIUS: f32 = 5.0;
/// The hover group the size badge follows.
const GROUP: &str = "image-preview";

/// An image to preview: the source for the image viewer and Copy, and its texture.
#[derive(Clone)]
pub struct PreviewImage {
    source: Arc<image::RgbaImage>,
    render: Arc<RenderImage>,
}

/// The texture a whole image is previewed from: the image itself, or a smaller copy when a GPU texture can't hold it
/// (a long scrolling capture), as GPUI draws nothing for one that is too large.
pub(crate) fn preview_texture(image: &image::RgbaImage) -> Arc<RenderImage> {
    let (w, h) = image.dimensions();
    let (tw, th) = crate::image_viewer::model::texture_size((w, h), (w as f32, h as f32));
    sharex_ui::to_render_image(if (tw, th) == (w, h) { image.clone() } else { sharex_imaging::resize_thumbnail(image, tw, th) })
}

impl PreviewImage {
    pub fn new(source: Arc<image::RgbaImage>) -> Self {
        Self { render: preview_texture(&source), source }
    }

    /// Copies the image to the clipboard, logging a failure.
    pub fn copy_to_clipboard(&self) {
        if let Err(e) = sharex_core::clipboard::copy_image(&self.source) {
            log::error!("{e:#}");
        }
    }

    pub fn source(&self) -> &Arc<image::RgbaImage> {
        &self.source
    }

    pub fn into_source(self) -> Arc<image::RgbaImage> {
        self.source
    }
}

type MenuHandler = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

/// A preview's `Image.ContextMenu`: one item, `label` (Copy preview image), copying `preview` of `view`; `closed`
/// runs when the menu goes.
pub fn preview_menu<V: 'static>(
    id: &'static str,
    label: &'static str,
    view: gpui::WeakEntity<V>,
    preview: fn(&V) -> Option<&PreviewImage>,
    closed: fn(&mut V),
    cx: &mut gpui::App,
) -> gpui::Entity<sharex_ui::flyout::FlyoutMenu> {
    let copy = view.clone();
    gpui::AppContext::new(cx, |_| {
        sharex_ui::flyout::FlyoutMenu::context(
            id,
            move |_| {
                let copy = copy.clone();
                vec![sharex_ui::flyout::FlyoutEntry::item(label, "", move |cx| {
                    let _ = copy.update(cx, |v, _| {
                        if let Some(p) = preview(v) {
                            p.copy_to_clipboard();
                        }
                    });
                })]
            },
            move |_, cx| {
                let _ = view.update(cx, |v, cx| {
                    closed(v);
                    cx.notify();
                });
            },
        )
    })
}

/// The preview layer; see the module documentation.
#[derive(IntoElement)]
pub struct ImagePreview {
    id: ElementId,
    image: PreviewImage,
    base: Rgba8,
    alt: Rgba8,
    size_badge: bool,
    on_menu: Option<MenuHandler>,
}

/// The preview of `image`, to put in a card.
pub fn image_preview(id: impl Into<ElementId>, image: &PreviewImage, p: &Palette) -> ImagePreview {
    ImagePreview { id: id.into(), image: image.clone(), base: p.checker_base, alt: p.checker_alt, size_badge: true, on_menu: None }
}

impl ImagePreview {
    /// Whether the image's size shows at the bottom centre on hover (`ImageSizeBadge`), on by default.
    pub fn size_badge(mut self, show: bool) -> Self {
        self.size_badge = show;
        self
    }

    /// What a right press over the image does, given where it was pressed (`Image.ContextMenu`).
    pub fn on_menu(mut self, f: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_menu = Some(Rc::new(f));
        self
    }
}

/// Where an image of `image` pixels is drawn in `area`: at its own size, or shrunk to fit with its aspect ratio when
/// it is larger, centred on whole device pixels.
pub fn image_rect(area: Bounds<Pixels>, image: (u32, u32), scale_factor: f32) -> Bounds<Pixels> {
    let (aw, ah) = (f32::from(area.size.width).max(0.0), f32::from(area.size.height).max(0.0));
    let (fw, fh) = fit_down_only(image, (aw, ah));
    let (x, w) = centred(aw, fw, scale_factor);
    let (y, h) = centred(ah, fh, scale_factor);
    Bounds::new(area.origin + point(px(x), px(y)), size(px(w), px(h)))
}

impl RenderOnce for ImagePreview {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let drawn: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::default();
        let (render, dimensions) = (self.image.render.clone(), self.image.source.dimensions());
        let (base, alt) = (self.base, self.alt);
        let painted = drawn.clone();
        let surface = canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                sharex_ui::fields::paint_checkered_rounded(bounds, px(RADIUS), base, alt, window);
                let inner = Bounds::new(bounds.origin + point(px(MARGIN), px(MARGIN)), size(bounds.size.width - px(2.0 * MARGIN), bounds.size.height - px(2.0 * MARGIN)));
                let target = image_rect(inner, dimensions, window.scale_factor());
                painted.set(Some(target));
                let _ = window.paint_image(target, target, Corners::default(), render, 0, false);
            },
        )
        .absolute()
        .inset_0();
        let source = self.image.source.clone();
        let on_menu = self.on_menu;
        let mut layer = div()
            .id(self.id)
            .absolute()
            .inset_0()
            .cursor_pointer()
            .child(surface)
            // `OnPreviewPointerPressed`: a left press shows the image in the image viewer.
            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                crate::image_viewer::show_image(source.clone(), None, cx);
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Right, move |e: &MouseDownEvent, window, cx| {
                if let Some(on_menu) = &on_menu
                    && drawn.get().is_some_and(|b| b.contains(&e.position))
                {
                    on_menu(e.position, window, cx);
                    cx.stop_propagation();
                }
            });
        if self.size_badge {
            let (w, h) = dimensions;
            // Bottom centre, shown only while the pointer is over the preview.
            layer = layer.group(GROUP).child(
                div().absolute().left_0().right_0().bottom(px(8.0)).flex().justify_center().child(
                    div()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .bg(hsla(Rgba8::argb(0xCC202020)))
                        .text_size(px(12.0))
                        .text_color(hsla(Rgba8::rgb(0xFFFFFF)))
                        .opacity(0.0)
                        .group_hover(GROUP, |s| s.opacity(1.0))
                        .child(format!("{w} × {h}")),
                ),
            );
        }
        layer
    }
}

#[cfg(test)]
mod tests {
    use super::image_rect;
    use gpui::{point, px, size, Bounds};

    fn rect(b: Bounds<gpui::Pixels>) -> (f32, f32, f32, f32) {
        (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height))
    }

    #[test]
    fn a_smaller_image_keeps_its_size_and_a_larger_one_shrinks_to_fit() {
        let area = Bounds::new(point(px(10.0), px(10.0)), size(px(400.0), px(300.0)));
        // Smaller: its own size, centred.
        assert_eq!(rect(image_rect(area, (100, 50), 1.0)), (160.0, 135.0, 100.0, 50.0));
        // Wider: shrunk to the width, keeping its aspect ratio.
        assert_eq!(rect(image_rect(area, (800, 200), 1.0)), (10.0, 110.0, 400.0, 100.0));
        // Taller: shrunk to the height.
        assert_eq!(rect(image_rect(area, (300, 600), 1.0)), (135.0, 10.0, 150.0, 300.0));
        // Nothing to draw.
        assert_eq!(rect(image_rect(area, (0, 10), 1.0)).2, 0.0);
    }

    #[test]
    fn the_image_starts_on_a_whole_device_pixel() {
        let area = Bounds::new(point(px(0.0), px(0.0)), size(px(401.0), px(300.0)));
        let (x, _, w, _) = rect(image_rect(area, (100, 100), 1.25));
        assert!((x * 1.25 - (x * 1.25).round()).abs() < 1e-3, "{x}");
        assert_eq!(w, 100.0);
    }
}
