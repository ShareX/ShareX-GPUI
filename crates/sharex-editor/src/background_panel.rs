//! The Background panel (`BackgroundSettingsPanel`): margin, padding, smart padding, rounded corner, shadow, output
//! ratio and the fill (gradient, color, transparent or image). While the panel is open the image is shown, copied and
//! saved in its background frame (`AreBackgroundEffectsActive`); closing it turns the frame off.

use crate::toolbar::ToolbarHost as _;
use crate::view::EditorView;
use gpui::{
    div, point, prelude::FluentBuilder, px, size, AnyElement, AppContext, Bounds, Context, Corners, Edges, Entity, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, RenderImage, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use sharex_annotate::Rgba8;
use sharex_l10n::{image_editor as s, tr};
use sharex_render::background::{self, Fill, Layout, Settings, GRADIENT_PRESETS};
use sharex_theme::Palette;
use sharex_ui::dismiss::{popup, Align, Hanging};
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent};
use sharex_ui::hsla;
use sharex_ui::scroll_bar::ScrollBarExt as _;
use std::sync::Arc;

/// The panel width: 250 plus a 16px margin on both sides (`editor-sidebar.open`).
pub(crate) const PANEL_WIDTH: f32 = 282.0;

/// The output ratios offered (`SetOutputRatio`), `None` for Auto.
const RATIOS: [Option<(u32, u32)>; 9] = [None, Some((1, 1)), Some((4, 3)), Some((3, 2)), Some((16, 9)), Some((5, 3)), Some((9, 16)), Some((3, 4)), Some((2, 3))];

/// Which color is being picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorTarget {
    Gradient1,
    Gradient2,
    Color,
}

/// The background modes in the panel's list (`BuildBackgroundModeOptions`): the wallpaper mode only where the desktop
/// wallpaper can be read.
fn modes() -> Vec<(&'static str, sharex_l10n::Key)> {
    let mut modes = vec![
        ("Gradient", s::MainViewModel_BackgroundModeGradient),
        ("Color", s::MainViewModel_BackgroundModeColor),
        ("Transparent", s::MainViewModel_BackgroundModeTransparent),
        ("Image", s::MainViewModel_BackgroundModeImage),
    ];
    if sharex_capture::desktop_wallpaper_supported() {
        modes.push(("Wallpaper", s::MainViewModel_BackgroundModeWallpaper));
    }
    modes
}

/// The frame around the image, kept until the settings, the image or the checkerboard change.
pub(crate) struct FrameLayers {
    key: (sharex_render::ImageKey, u64, (Rgba8, Rgba8)),
    pub(crate) frame: FramePaint,
}

/// What fills the frame on the GPU.
#[derive(Clone)]
pub(crate) enum FrameFill {
    None,
    Color(Rgba8),
    /// From the top-left corner to the bottom-right corner.
    Gradient(Rgba8, Rgba8),
    /// The picture's tiles (x, y, width, height in picture pixels), placed as `placement` says. A tiled picture
    /// repeats every `unit` output pixels (its tiles may hold several copies of a small picture).
    Picture { tiles: Vec<(u32, u32, u32, u32, Arc<RenderImage>)>, placement: background::PicturePlacement, unit: (u32, u32) },
}

/// The smallest side a tiled picture's GPU copy is repeated up to, so a small pattern is not thousands of draws.
const MIN_TILE_UNIT: u32 = 256;

/// `picture` repeated across and down until each side is at least [`MIN_TILE_UNIT`], for drawing it tiled on the GPU;
/// `None` when it is that large already.
fn tile_unit(picture: &image::RgbaImage) -> Option<image::RgbaImage> {
    let (w, h) = (picture.width().max(1), picture.height().max(1));
    let (nx, ny) = (MIN_TILE_UNIT.div_ceil(w), MIN_TILE_UNIT.div_ceil(h));
    if nx <= 1 && ny <= 1 {
        return None;
    }
    Some(image::RgbaImage::from_fn(picture.width() * nx, picture.height() * ny, |x, y| *picture.get_pixel(x % w, y % h)))
}

/// The output pixels a picture's copy lands on per repeat: the offsets of every copy of a `unit`-sized tiled picture
/// that reaches into a `width` x `height` output, or the one placement when it is not tiled.
fn repeats(width: u32, height: u32, unit: (u32, u32), tiled: bool) -> Vec<(f32, f32)> {
    if !tiled {
        return vec![(0.0, 0.0)];
    }
    let (uw, uh) = (unit.0.max(1), unit.1.max(1));
    (0..height.div_ceil(uh)).flat_map(|j| (0..width.div_ceil(uw)).map(move |i| ((i * uw) as f32, (j * uh) as f32))).collect()
}

/// The desktop's wallpaper layout as the picture is laid out over the frame (`CreateImageBrush`): Span stretches as
/// Stretch does.
fn picture_layout(layout: sharex_capture::WallpaperLayout) -> background::PictureLayout {
    use background::PictureLayout as P;
    use sharex_capture::WallpaperLayout as W;
    match layout {
        W::Fill => P::Fill,
        W::Fit => P::Fit,
        W::Stretch | W::Span => P::Stretch,
        W::Center => P::Center,
        W::Tile => P::Tile,
    }
}

/// How the canvas paints the frame. Everything is a GPU primitive (quads, the GPU's analytic box shadow, the
/// picture's tiles) except the few small corner patches where the rounded box covers the image, so changing a slider
/// costs a few hundred CPU pixels at most instead of drawing, blurring and uploading the whole output.
#[derive(Clone)]
pub(crate) struct FramePaint {
    pub(crate) layout: Layout,
    /// The checkerboard behind a see-through fill, `None` when the fill is opaque.
    backdrop: Option<(Rgba8, Rgba8)>,
    fill: FrameFill,
    shadow: Option<background::Shadow>,
    box_radius: f32,
    /// The image's top-left pixel, which fills the padding (`SmartPaddingColor`).
    box_color: Rgba8,
    /// Drawn over the image: (x, y, width, height) in output pixels.
    patches: Vec<(i32, i32, u32, u32, Arc<RenderImage>)>,
}

impl FramePaint {
    /// Where the output's (0, 0) lands in the window when the image's (0, 0) lands at `image_origin`.
    fn origin(&self, image_origin: Point<Pixels>, zoom: f32) -> Point<Pixels> {
        point(image_origin.x - px(self.layout.image_origin.0 * zoom), image_origin.y - px(self.layout.image_origin.1 * zoom))
    }

    /// The whole output and the viewport, in window pixels.
    pub(crate) fn bounds(&self, image_origin: Point<Pixels>, zoom: f32) -> (Bounds<Pixels>, Bounds<Pixels>) {
        let o = self.origin(image_origin, zoom);
        let l = &self.layout;
        (Bounds::new(o, size(px(l.width as f32 * zoom), px(l.height as f32 * zoom))), rect_bounds(o, zoom, l.viewport))
    }

    /// Everything below the image: the checkerboard, the fill, the shadow and the rounded box.
    pub(crate) fn paint_under(&self, image_origin: Point<Pixels>, zoom: f32, window: &mut Window) {
        let o = self.origin(image_origin, zoom);
        let (bounds, _) = self.bounds(image_origin, zoom);
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            if let Some((base, alt)) = self.backdrop {
                // GPUI's checkerboard colors the squares whose column plus row is odd, the CPU frame the even ones.
                window.paint_quad(gpui::fill(bounds, hsla(alt)));
                window.paint_quad(gpui::fill(bounds, gpui::checkerboard(hsla(base), 15.0 * zoom * window.scale_factor())));
            }
            match &self.fill {
                FrameFill::None => {}
                FrameFill::Color(c) => window.paint_quad(gpui::fill(bounds, hsla(*c))),
                FrameFill::Gradient(a, b) => {
                    // GPUI's 135° gradient reaches its ends past the corners on a non-square box; moving the stops
                    // in makes it run exactly from the top-left corner to the bottom-right one.
                    let (from, to) = gradient_stops(self.layout.width as f32, self.layout.height as f32);
                    window.paint_quad(gpui::fill(bounds, gpui::linear_gradient(135.0, gpui::linear_color_stop(hsla(*a), from), gpui::linear_color_stop(hsla(*b), to))));
                }
                FrameFill::Picture { tiles, placement: p, unit } => {
                    let (w, h) = (self.layout.width as f32, self.layout.height as f32);
                    for (dx, dy) in repeats(self.layout.width, self.layout.height, *unit, p.tiled) {
                        let (x, y) = (p.x + dx, p.y + dy);
                        for (tx, ty, tw, th, image) in tiles {
                            let r = sharex_annotate::Rect::new(x + *tx as f32 * p.scale_x, y + *ty as f32 * p.scale_y, x + (tx + tw) as f32 * p.scale_x, y + (ty + th) as f32 * p.scale_y);
                            // Pieces wholly outside the output are not drawn (the content mask would hide them).
                            if r.right <= 0.0 || r.bottom <= 0.0 || r.left >= w || r.top >= h {
                                continue;
                            }
                            let b = rect_bounds(o, zoom, r);
                            let _ = window.paint_image(b, b, Corners::default(), image.clone(), 0, false);
                        }
                    }
                }
            }
            let frame_box = rect_bounds(o, zoom, self.layout.frame_box);
            if let Some(sh) = &self.shadow {
                let shadow = gpui::BoxShadow::new(px(0.0), px(0.0), hsla(sh.color)).blur_radius(px(sh.sigma * zoom));
                window.paint_drop_shadows(rect_bounds(o, zoom, sh.rect), Corners::all(px(sh.corner_radius * zoom)), &[shadow]);
            }
            if self.box_color.a > 0 {
                window.paint_quad(gpui::quad(frame_box, Corners::all(px(self.box_radius * zoom)), hsla(self.box_color), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
            }
        });
    }

    /// The corner patches, over the image and its annotations.
    pub(crate) fn paint_over(&self, image_origin: Point<Pixels>, zoom: f32, window: &mut Window) {
        let o = self.origin(image_origin, zoom);
        for (x, y, w, h, image) in &self.patches {
            let b = Bounds::new(point(o.x + px(*x as f32 * zoom), o.y + px(*y as f32 * zoom)), size(px(*w as f32 * zoom), px(*h as f32 * zoom)));
            let _ = window.paint_image(b, b, Corners::default(), image.clone(), 0, false);
        }
    }
}

/// The stops that make GPUI's 135° gradient over a `w` x `h` box run from the top-left corner to the bottom-right one.
fn gradient_stops(w: f32, h: f32) -> (f32, f32) {
    let k = w.hypot(h) / w.max(h).max(1.0);
    (0.5 - k / 2.0, 0.5 + k / 2.0)
}

/// `r` in output pixels, in window pixels.
fn rect_bounds(origin: Point<Pixels>, zoom: f32, r: sharex_annotate::Rect) -> Bounds<Pixels> {
    Bounds::from_corners(point(origin.x + px(r.left * zoom), origin.y + px(r.top * zoom)), point(origin.x + px(r.right * zoom), origin.y + px(r.bottom * zoom)))
}

/// A background picture's GPU tiles.
struct PictureTiles {
    /// The picture they were made from.
    source: Arc<image::RgbaImage>,
    /// Made for tiling: the picture repeated ([`tile_unit`]) when it is small.
    repeated: bool,
    /// The size of what the tiles hold, in picture pixels.
    unit: (u32, u32),
    tiles: Vec<(u32, u32, u32, u32, Arc<RenderImage>)>,
}

#[derive(Default)]
pub(crate) struct BackgroundState {
    pub(crate) open: bool,
    /// The output ratio for this session (`SelectedOutputRatio`), `None` for Auto.
    ratio: Option<(u32, u32)>,
    mode_open: bool,
    picker: Option<(ColorTarget, Entity<ColorPicker>, Subscription)>,
    /// Bumped when a setting changes, so the frame is drawn again.
    version: u64,
    /// The smart padding border of the image, by image identity.
    insets: Option<(sharex_render::ImageKey, (u32, u32, u32, u32))>,
    /// The loaded background picture, by path.
    picture: Option<(String, Option<Arc<image::RgbaImage>>)>,
    /// Goes up with every picture picked: one that is read after a later one was picked is not used.
    picked: u64,
    /// The background picture's GPU tiles, with the picture they were made from, whether they hold it repeated for
    /// tiling, and the size of the picture they hold.
    picture_tiles: Option<PictureTiles>,
    /// The desktop wallpaper, looked up when the panel opens or the Wallpaper mode is picked
    /// (`ApplyWallpaperBackground`), as the lookup runs the desktop's tools on Linux and macOS.
    wallpaper: Option<Option<sharex_capture::DesktopWallpaper>>,
    pub(crate) layers: Option<FrameLayers>,
}

impl EditorView {
    /// The Background item: opens or closes the panel (`ToggleSettingsPanelCommand`).
    pub(crate) fn toggle_background_panel(&mut self, cx: &mut Context<Self>) {
        self.close_background_picker(cx);
        let b = &mut self.background;
        b.open = !b.open;
        b.mode_open = false;
        // Looked up again when the frame next needs it, so a wallpaper changed meanwhile shows.
        b.wallpaper = None;
        b.version += 1;
        self.layer_dirty = true;
        cx.notify();
    }

    fn background_changed(&mut self, cx: &mut Context<Self>) {
        self.background.version += 1;
        self.layer_dirty = true;
        cx.notify();
    }

    /// The smart padding border of the current image, worked out once per image.
    fn smart_insets(&mut self) -> (u32, u32, u32, u32) {
        let key = sharex_render::ImageKey::of(&self.editor.document.image);
        if let Some((k, insets)) = &self.background.insets
            && *k == key
        {
            return *insets;
        }
        let insets = background::smart_insets(&self.editor.document.image);
        self.background.insets = Some((key, insets));
        insets
    }

    /// Whether smart padding can be used: the image has a uniform border (`CanUseBackgroundSmartPadding`).
    fn can_smart_pad(&mut self) -> bool {
        self.smart_insets() != (0, 0, 0, 0)
    }

    /// The frame settings from the options, or `None` while the panel is closed.
    pub(crate) fn background_settings(&mut self) -> Option<Settings> {
        if !self.background.open {
            return None;
        }
        // Only the image path is copied out of the options: the image fills look up pictures through `self`.
        let o = &self.editor.options;
        let (margin, padding, smart_padding) = (o.background_margin, o.background_padding, o.background_smart_padding);
        let (corner_radius, shadow_radius, shadow_color) = (o.background_rounded_corner, o.background_shadow_radius, o.shadow_color);
        let fill = match o.background_type.as_str() {
            "Gradient" => Fill::Gradient(o.background_gradient_color1, o.background_gradient_color2),
            "Color" => Fill::Color(o.background_color),
            // A chosen image covers the frame (`DesktopWallpaperLayout.Fill`).
            "Image" => match self.background_picture(&o.background_image_path.clone()) {
                Some(img) => Fill::Image(img, background::PictureLayout::Fill),
                None => Fill::Transparent,
            },
            // The desktop wallpaper, laid out as the desktop lays it out (always Fill on Windows); transparent when it
            // cannot be found (`ApplyWallpaperBackground`).
            "Wallpaper" => {
                let wallpaper = self.desktop_wallpaper();
                match wallpaper.and_then(|w| self.background_picture(&w.path.to_string_lossy()).map(|img| (img, picture_layout(w.layout)))) {
                    Some((img, layout)) => Fill::Image(img, layout),
                    None => Fill::Transparent,
                }
            }
            _ => Fill::Transparent,
        };
        let smart = smart_padding && self.can_smart_pad();
        Some(Settings {
            margin: margin.max(0.0) as f32,
            padding: padding.max(0.0) as f32,
            smart_padding: smart,
            corner_radius: corner_radius.max(0.0) as f32,
            shadow_radius: shadow_radius.max(0.0) as f32,
            shadow_color,
            ratio: self.background.ratio.map(|(w, h)| w as f32 / h as f32),
            fill,
        })
    }

    /// The desktop wallpaper, looked up once until the panel opens again or the Wallpaper mode is picked again.
    fn desktop_wallpaper(&mut self) -> Option<sharex_capture::DesktopWallpaper> {
        self.background
            .wallpaper
            .get_or_insert_with(|| {
                let found = sharex_capture::desktop_wallpaper();
                match &found {
                    Some(w) => log::info!("wallpaper background from {} with layout {:?}", w.path.display(), w.layout),
                    None => log::warn!("cannot find the desktop wallpaper"),
                }
                found
            })
            .clone()
    }

    fn background_picture(&mut self, path: &str) -> Option<Arc<image::RgbaImage>> {
        if path.trim().is_empty() {
            return None;
        }
        if let Some((p, img)) = &self.background.picture
            && p == path
        {
            return img.clone();
        }
        let img = sharex_imaging::load_image(std::path::Path::new(path)).ok().map(Arc::new);
        if img.is_none() {
            log::warn!("cannot open the background image {path}");
        }
        self.background.picture = Some((path.to_string(), img.clone()));
        img
    }

    /// The frame layout while the panel is open.
    pub(crate) fn background_layout(&mut self) -> Option<Layout> {
        let s = self.background_settings()?;
        let insets = if s.smart_padding { self.smart_insets() } else { (0, 0, 0, 0) };
        Some(background::layout(self.editor.document.width(), self.editor.document.height(), insets, &s))
    }

    /// Draws the frame layers again when the settings, the image or the checkerboard changed.
    pub(crate) fn update_background_layers(&mut self, p: &Palette) {
        let Some(s) = self.background_settings() else {
            self.release_background_images(true);
            return;
        };
        let key = (sharex_render::ImageKey::of(&self.editor.document.image), self.background.version, (p.checker_base, p.checker_alt));
        if self.background.layers.as_ref().is_some_and(|l| l.key == key) {
            return;
        }
        let insets = if s.smart_padding { self.smart_insets() } else { (0, 0, 0, 0) };
        let layout = background::layout(self.editor.document.width(), self.editor.document.height(), insets, &s);
        let corner = self.editor.document.image.get_pixel_checked(0, 0).map(|px| Rgba8 { r: px.0[0], g: px.0[1], b: px.0[2], a: px.0[3] }).unwrap_or(Rgba8::TRANSPARENT);
        let checker = (p.checker_base, p.checker_alt);
        let (fill, opaque) = match &s.fill {
            Fill::Transparent => (FrameFill::None, false),
            Fill::Color(c) => (FrameFill::Color(*c), c.a == 255),
            Fill::Gradient(a, b) => (FrameFill::Gradient(*a, *b), a.a == 255 && b.a == 255),
            Fill::Image(img, mode) => {
                let tiled = *mode == background::PictureLayout::Tile;
                if self.background.picture_tiles.as_ref().is_none_or(|t| !Arc::ptr_eq(&t.source, img) || t.repeated != tiled) {
                    // A small tiled picture is repeated into a larger one first, so it takes few draws to cover the frame.
                    let repeated = tiled.then(|| tile_unit(img)).flatten();
                    let held = repeated.as_ref().unwrap_or(img);
                    let unit = held.dimensions();
                    let tiles = crate::surface::tiles(held).into_iter().map(|t| (t.x, t.y, t.width, t.height, t.image)).collect();
                    if let Some(old) = self.background.picture_tiles.replace(PictureTiles { source: img.clone(), repeated: tiled, unit, tiles }) {
                        self.stale.extend(old.tiles.into_iter().map(|t| t.4));
                    }
                }
                let (tiles, unit) = self.background.picture_tiles.as_ref().map(|t| (t.tiles.clone(), t.unit)).unwrap_or_default();
                // Placed by the picture's own size: the tiles only repeat it.
                let placement = background::picture_placement(&layout, img.width(), img.height(), *mode);
                (FrameFill::Picture { tiles, placement, unit }, false)
            }
        };
        let patches = background::corner_patches(&layout, &s, Some(checker))
            .into_iter()
            .map(|c| (c.x, c.y, c.pixmap.width(), c.pixmap.height(), crate::surface::pixmap_image(&c.pixmap)))
            .collect();
        self.release_background_images(!matches!(s.fill, Fill::Image(..)));
        self.background.layers = Some(FrameLayers {
            key,
            frame: FramePaint {
                layout,
                backdrop: (!opaque).then_some(checker),
                fill,
                shadow: background::shadow(&layout, &s),
                box_radius: background::box_radius(&layout, &s),
                box_color: corner,
                patches,
            },
        });
    }

    /// Hands the frame's GPU images to the window to free: the corner patches, and the picture's tiles too when
    /// `picture` is set.
    fn release_background_images(&mut self, picture: bool) {
        if let Some(l) = self.background.layers.take() {
            self.stale.extend(l.frame.patches.into_iter().map(|p| p.4));
        }
        if picture
            && let Some(old) = self.background.picture_tiles.take()
        {
            self.stale.extend(old.tiles.into_iter().map(|t| t.4));
        }
    }

    /// The flattened image in its frame while the panel is open (`GetSnapshot`).
    pub(crate) fn framed(&mut self, flat: image::RgbaImage) -> image::RgbaImage {
        match self.background_settings() {
            Some(s) => background::compose(&flat, &self.editor.document.image, &s),
            None => flat,
        }
    }

    fn open_background_picker(&mut self, target: ColorTarget, window: &mut Window, cx: &mut Context<Self>) {
        if self.background.picker.as_ref().is_some_and(|(t, ..)| *t == target) {
            self.close_background_picker(cx);
            return;
        }
        self.close_background_picker(cx);
        let o = &self.editor.options;
        let color = match target {
            ColorTarget::Gradient1 => o.background_gradient_color1,
            ColorTarget::Gradient2 => o.background_gradient_color2,
            ColorTarget::Color => o.background_color,
        };
        let picker = cx.new(|cx| ColorPicker::new(color, window, cx));
        let sub = cx.subscribe_in(&picker, window, move |this: &mut EditorView, _, e: &ColorPickerEvent, _, cx| {
            if let ColorPickerEvent::Changed(c) = *e {
                let o = &mut this.editor.options;
                match target {
                    ColorTarget::Gradient1 => o.background_gradient_color1 = c,
                    ColorTarget::Gradient2 => o.background_gradient_color2 = c,
                    ColorTarget::Color => o.background_color = c,
                }
                this.background_changed(cx);
            }
        });
        self.background.picker = Some((target, picker, sub));
        cx.notify();
    }

    /// Closes the panel's color picker. Returns whether it was open.
    pub(crate) fn close_background_picker(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((_, picker, _)) = self.background.picker.take() else { return false };
        sharex_ui::color_picker::remember_picked(&picker, cx);
        cx.notify();
        true
    }

    /// Whether the color picker's hex field has the keyboard focus, so typed keys are not hotkeys.
    pub(crate) fn background_typing(&self, window: &Window, cx: &gpui::App) -> bool {
        self.background.picker.as_ref().is_some_and(|(_, p, _)| p.read(cx).is_typing(window, cx))
    }

    fn browse_background_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = crate::annotation_canvas::pick_image(tr(s::EditorView_SelectBackgroundImage), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = receiver.await else { return };
            let Ok(picked) = this.update(cx, |v, _| {
                v.background.picked += 1;
                v.background.picked
            }) else {
                return;
            };
            // Decoded off the UI thread; a file that can't be read leaves the background as it is.
            let decoded = {
                let path = path.clone();
                sharex_ui::large_stack::spawn_fallible("editor-background-image", move || sharex_imaging::load_image(&path)).await
            };
            let _ = this.update(cx, |v, cx| match decoded {
                _ if v.background.picked != picked => {}
                Ok(image) => {
                    let path = path.to_string_lossy().into_owned();
                    v.background.picture = Some((path.clone(), Some(Arc::new(image))));
                    v.editor.options.background_image_path = path;
                    v.background_changed(cx);
                }
                Err(e) => {
                    log::warn!("cannot open the background image {}: {e:#}", path.display());
                    v.image_unreadable(&path, cx);
                }
            });
        })
        .detach();
    }

    /// The Background panel on the left of the canvas, opening and closing with its transition.
    pub(crate) fn background_panel(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.anim.background.visible() {
            return None;
        }
        let panel = self.background_panel_content(p, window, cx)?;
        Some(crate::transition::sidebar(&self.anim.background, false, PANEL_WIDTH, panel))
    }

    fn background_panel_content(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let o = self.editor.options.clone();
        let can_smart = self.can_smart_pad();
        let capsule = |text: String| {
            // `Border.capsule`: the accent gradient.
            div().px(px(6.0)).py(px(3.0)).rounded(px(4.0)).bg(sharex_ui::accent_gradient(p)).text_color(hsla(p.accent_foreground)).child(text)
        };
        let slider = |id: &'static str, label: sharex_l10n::Key, value: f64, max: f32, set: fn(&mut sharex_annotate::EditorOptions, f64), cx: &mut Context<Self>| {
            let entity = cx.entity();
            div()
                .flex()
                .flex_col()
                .child(div().flex().items_center().child(div().flex_1().child(tr(label))).child(capsule(format!("{:.0} px", value))))
                .child(sharex_ui::slider::Slider::new(id, value as f32, 0.0, max).step(1.0).width(250.0).height(52.0).track_height(2.0).track(sharex_ui::slider::fluent_track(p)).on_change(move |v, _, cx| {
                    entity.update(cx, |this, cx| {
                        set(&mut this.editor.options, v.round() as f64);
                        this.background_changed(cx);
                    })
                }))
        };
        let section_label = |text: sharex_l10n::Key| div().child(tr(text));

        // Smart padding (`LabeledToggleSwitch`): the label on the left, the switch on the right; off and disabled
        // when the image has no uniform border.
        let smart_on = o.background_smart_padding && can_smart;
        let smart = div()
            .id("bg-smart")
            .mb(px(16.0))
            .h(px(32.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            // `side-panel-toggle-row:disabled`: the content at 35%.
            .when(!can_smart, |d| d.opacity(0.35))
            .child(div().flex_1().child(tr(s::EditorView_SmartPadding)))
            .child(sharex_ui::form::switch_pill(smart_on, can_smart, p))
            .when(can_smart, |d| {
                // The row is the `ToggleButton`: its pointer-over and pressed show on the switch.
                d.group(sharex_ui::form::SWITCH_GROUP).cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    this.editor.options.background_smart_padding = !smart_on;
                    this.background_changed(cx);
                }))
            });

        // Ratio buttons (`Button.ratio-button`): 3 columns, 32px tall, 2px margin, the selected one in the accent.
        let ratio = self.background.ratio;
        let hover = hsla(p.control_background_hover);
        let mut grid = div().w(px(250.0)).flex().flex_wrap();
        for (i, r) in RATIOS.iter().enumerate() {
            let active = *r == ratio;
            let label: SharedString = match r {
                None => tr(s::EditorView_Auto).into(),
                Some((w, h)) => format!("{w}:{h}").into(),
            };
            let r = *r;
            grid = grid.child(
                div()
                    .id(("bg-ratio", i))
                    .w(px(250.0 / 3.0 - 4.0))
                    .m(px(2.0))
                    .h(px(32.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(hsla(p.border))
                    .when(active, |d| d.bg(sharex_ui::accent_gradient(p)).text_color(hsla(p.accent_foreground)))
                    .when(!active, move |d| d.bg(hsla(p.control_background)).hover(move |s| s.bg(hover)))
                    // Button text is not semibold (`Button TextBlock`).
                    .font_weight(gpui::FontWeight::NORMAL)
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.background.ratio = r;
                        this.background_changed(cx);
                    })),
            );
        }

        // Background mode list.
        let modes = modes();
        let mode = modes.iter().position(|(k, _)| *k == o.background_type).unwrap_or(2);
        let labels: Vec<SharedString> = modes.iter().map(|(_, l)| SharedString::from(tr(*l))).collect();
        let select = {
            let entity = cx.entity();
            std::rc::Rc::new(move |i: usize, _: &mut Window, cx: &mut gpui::App| {
                entity.update(cx, |this, cx| {
                    this.background.mode_open = false;
                    if let Some((key, _)) = self::modes().get(i) {
                        this.editor.options.background_type = key.to_string();
                        // Picking the Wallpaper mode looks the wallpaper up again (`ApplySelectedBackgroundMode`).
                        this.background.wallpaper = None;
                    }
                    this.background_changed(cx);
                })
            })
        };
        let set_open = sharex_ui::fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.background.mode_open = open;
            cx.notify();
        });
        let nav = sharex_ui::combo::state("bg-mode", window, cx);
        let keys = sharex_ui::combo::ComboKeys::new(self.background.mode_open, labels.clone(), Some(mode), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let trigger = sharex_ui::form::combo_box("bg-mode", tr(modes[mode].1), 250.0, true, self.background.mode_open, p)
            .w_full()
            .h(px(40.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.background.mode_open = !this.background.mode_open;
                cx.notify();
            }));
        let mut mode_combo = div().relative().mb(px(12.0)).child(sharex_ui::combo::keyboard(trigger, &nav, keys, p, window, cx));
        if self.background.mode_open {
            let list = sharex_ui::form::combo_list("bg-mode-list", labels, mode, 250.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            mode_combo = sharex_ui::combo::with_drop_down(mode_combo, list, 3);
        }

        let picker_for = |t: ColorTarget| self.background.picker.as_ref().filter(|(pt, ..)| *pt == t).map(|(_, e, _)| e.clone());
        // A press outside only closes the picker; the layer under it takes the press.
        let (close, viewport) = (cx.entity().downgrade(), window.viewport_size());
        let close_layer = move || {
            let close = close.clone();
            sharex_ui::dismiss::window_layer("bg-color-dismiss", sharex_ui::dismiss::Kind::Popup, 2, viewport, move |_, cx| {
                let _ = close.update(cx, |this, cx| this.close_background_picker(cx));
            })
        };
        let picker_popup = |picker: Entity<ColorPicker>| {
            let content = sharex_ui::color_picker::popup_box("bg-color-popup", px(1.0), picker, p);
            Hanging::below(40.0, Align::Left).place(content, |placed| popup(placed).with_priority(2))
        };
        let half_hover = |d: gpui::Stateful<gpui::Div>| {
            d.border_1().border_color(gpui::transparent_black()).hover(|s| s.bg(hsla(Rgba8::argb(0x66FFFFFF))).border_color(hsla(Rgba8::argb(0xCCFFFFFF)))).cursor_pointer()
        };

        let mode_content: AnyElement = match o.background_type.as_str() {
            "Gradient" => {
                let (c1, c2) = (o.background_gradient_color1, o.background_gradient_color2);
                let mut preview = div()
                    .relative()
                    .mb(px(4.0))
                    .child(
                        div()
                            .h(px(40.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(hsla(p.border))
                            .bg(gpui::linear_gradient(135.0, gpui::linear_color_stop(hsla(c1), 0.0), gpui::linear_color_stop(hsla(c2), 1.0)))
                            .flex()
                            .child(
                                half_hover(div().id("bg-grad-1").flex_1().rounded_l(px(5.0)))
                                    .tooltip(|w, cx| sharex_ui::tooltip::Tooltip::view(tr(s::EditorView_Editgradientcolor1).into(), w, cx))
                                    .on_click(cx.listener(|this, _, w, cx| this.open_background_picker(ColorTarget::Gradient1, w, cx))),
                            )
                            .child(
                                half_hover(div().id("bg-grad-2").flex_1().rounded_r(px(5.0)))
                                    .tooltip(|w, cx| sharex_ui::tooltip::Tooltip::view(tr(s::EditorView_Editgradientcolor2).into(), w, cx))
                                    .on_click(cx.listener(|this, _, w, cx| this.open_background_picker(ColorTarget::Gradient2, w, cx))),
                            ),
                    );
                if let Some(picker) = picker_for(ColorTarget::Gradient1).or_else(|| picker_for(ColorTarget::Gradient2)) {
                    preview = preview.child(close_layer()).child(picker_popup(picker));
                }
                // `UniformGrid Columns="4"`: 62.5px cells, each a 46 x 36 swatch in the middle.
                let mut presets = div().w(px(250.0)).flex().flex_wrap();
                for (i, (name, a, b)) in GRADIENT_PRESETS.iter().enumerate() {
                    let (a, b) = (Rgba8::rgb(*a), Rgba8::rgb(*b));
                    let name: SharedString = (*name).into();
                    presets = presets.child(div().w(px(62.5)).h(px(40.0)).flex().items_center().justify_center().child(
                        div()
                            .id(("bg-preset", i))
                            .w(px(46.0))
                            .h(px(36.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(hsla(p.border))
                            .bg(gpui::linear_gradient(135.0, gpui::linear_color_stop(hsla(a), 0.0), gpui::linear_color_stop(hsla(b), 1.0)))
                            .cursor_pointer()
                            .tooltip(move |w, cx| sharex_ui::tooltip::Tooltip::view(name.clone(), w, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.editor.options.background_gradient_color1 = a;
                                this.editor.options.background_gradient_color2 = b;
                                this.editor.options.background_type = "Gradient".into();
                                this.background_changed(cx);
                            })),
                    ));
                }
                div().flex().flex_col().gap(px(8.0)).child(preview).child(presets).into_any_element()
            }
            "Color" => {
                let c = o.background_color;
                let mut preview = div().relative().mb(px(4.0)).child(
                    half_hover(
                        div()
                            .id("bg-color")
                            .h(px(40.0))
                            .rounded(px(5.0))
                            .overflow_hidden()
                            .child(sharex_ui::controls::color_swatch(c, 250.0, 5.0, false, p).h(px(40.0)).w_full()),
                    )
                    .tooltip(|w, cx| sharex_ui::tooltip::Tooltip::view(tr(s::EditorView_Editbackgroundcolor).into(), w, cx))
                    .on_click(cx.listener(|this, _, w, cx| this.open_background_picker(ColorTarget::Color, w, cx))),
                );
                if let Some(picker) = picker_for(ColorTarget::Color) {
                    preview = preview.child(close_layer()).child(picker_popup(picker));
                }
                preview.into_any_element()
            }
            "Image" => {
                let path = o.background_image_path.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        sharex_ui::form::compact_button("bg-browse", tr(s::EditorView_BrowsebackgroundimageEllipsis), true, p, {
                            let entity = cx.entity();
                            move |w, cx| entity.update(cx, |this, cx| this.browse_background_image(w, cx))
                        })
                        .w_full(),
                    )
                    .when(!path.trim().is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .text_size(px(11.0))
                                .child(div().text_color(hsla(p.text_secondary)).child(tr(s::EditorView_Backgroundimage)))
                                .child(div().child(path)),
                        )
                    })
                    .into_any_element()
            }
            _ => div().into_any_element(),
        };

        // `SidebarScrollViewer`: vertical bar `Auto`, a wheel notch 50px.
        let scroll = sharex_ui::focus::keyed_scroll("background-panel", window, cx);
        Some(
            div()
                .id("background-panel")
                .occlude()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(PANEL_WIDTH))
                .bg(hsla(p.background_panel))
                // `.left.open`: the border shows only while it is open.
                .when(self.anim.background.is_open(), |d| d.border_r_1())
                .border_color(hsla(p.border))
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .child(
                    div()
                        .w(px(250.0))
                        .m(px(16.0))
                        // The panel's TextBlocks take the global style: 13px semibold.
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .mb(px(8.0))
                                .pb(px(13.0))
                                .child(sharex_ui::icon(sharex_icons::app::WALLPAPER, 14.0, p.text))
                                .child(div().text_size(px(20.0)).text_color(hsla(p.accent_text)).child(tr(s::EditorView_Background))),
                        )
                        .child(slider("bg-margin", s::EditorView_Margin, o.background_margin, 200.0, |o, v| o.background_margin = v, cx))
                        .child(slider("bg-padding", s::EditorView_Padding, o.background_padding, 200.0, |o, v| o.background_padding = v, cx))
                        .child(smart)
                        .child(slider("bg-corner", s::EditorView_RoundedCorner, o.background_rounded_corner, 50.0, |o, v| o.background_rounded_corner = v, cx))
                        .child(slider("bg-shadow", s::EditorView_ShadowRadius, o.background_shadow_radius, 100.0, |o, v| o.background_shadow_radius = v, cx))
                        .child(section_label(s::EditorView_Ratio).mb(px(16.0)))
                        .child(grid)
                        .child(section_label(s::EditorView_Background).my(px(16.0)))
                        .child(mode_combo)
                        .child(mode_content),
                )
                .vertical_scroll_bar(&scroll, cx)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{gradient_stops, picture_layout, repeats, tile_unit};
    use sharex_capture::WallpaperLayout as W;
    use sharex_render::background::PictureLayout as P;

    #[test]
    fn the_frame_shadow_is_blurred_as_the_other_c_sharp_shadows() {
        // The export's shadow (`sharex_render`, no UI crate) and the GPU's must keep Avalonia's one formula (#1751).
        for blur in [0.0, 1.0, 8.0, 30.0, 45.5, 200.0] {
            assert!((sharex_render::background::box_shadow_sigma(blur) - sharex_ui::shadow::blur_to_sigma(blur)).abs() < 1e-4, "{blur}");
        }
    }

    #[test]
    fn wallpaper_layouts_map_to_the_brush_layouts() {
        for (w, p) in [(W::Fill, P::Fill), (W::Fit, P::Fit), (W::Stretch, P::Stretch), (W::Span, P::Stretch), (W::Center, P::Center), (W::Tile, P::Tile)] {
            assert_eq!(picture_layout(w), p, "{w:?}");
        }
    }

    #[test]
    fn a_small_tiled_picture_is_repeated_into_a_larger_unit() {
        let small = image::RgbaImage::from_fn(100, 300, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        let unit = tile_unit(&small).unwrap();
        assert_eq!(unit.dimensions(), (300, 300));
        assert_eq!(unit.get_pixel(205, 7), small.get_pixel(5, 7));
        assert!(tile_unit(&image::RgbaImage::new(256, 400)).is_none());
        // Every copy that reaches into the output, from the top-left corner.
        assert_eq!(repeats(700, 300, (300, 300), true), vec![(0.0, 0.0), (300.0, 0.0), (600.0, 0.0)]);
        assert_eq!(repeats(600, 301, (300, 300), true).len(), 4);
        assert_eq!(repeats(700, 300, (300, 300), false), vec![(0.0, 0.0)]);
    }

    /// GPUI's linear gradient position at `(x, y)` in a `w` x `h` box (its shader), with the stops applied.
    fn gpui_t(w: f32, h: f32, x: f32, y: f32, stops: (f32, f32)) -> f32 {
        let a = (135.0f32 - 90.0).to_radians();
        let (mut dx, mut dy) = (a.cos(), a.sin());
        if w > h { dy *= h / w } else { dx *= w / h }
        let (px, py) = (x - w / 2.0, y - h / 2.0);
        let t = (px * dx + py * dy) / dx.hypot(dy);
        let t = if dx.abs() > dy.abs() { (t + w / 2.0) / w } else { (t + h / 2.0) / h };
        (t - stops.0) / (stops.1 - stops.0)
    }

    #[test]
    fn gradient_stops_match_the_corner_to_corner_gradient() {
        for (w, h) in [(400.0, 300.0), (300.0, 400.0), (500.0, 500.0), (1920.0, 200.0)] {
            let stops = gradient_stops(w, h);
            for (x, y) in [(0.0, 0.0), (w, h), (w / 2.0, h / 2.0), (w * 0.3, h * 0.8), (w, 0.0)] {
                // tiny-skia's gradient from (0, 0) to (w, h).
                let want = (x * w + y * h) / (w * w + h * h);
                let got = gpui_t(w, h, x, y, stops);
                assert!((want - got).abs() < 1e-4, "{w}x{h} at ({x}, {y}): {want} vs {got}");
            }
        }
    }
}
