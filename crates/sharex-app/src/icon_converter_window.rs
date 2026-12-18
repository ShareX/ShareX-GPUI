//! The Icon converter window (`ShareX.Tools/Tools/IconConverter/IconConverterWindow.axaml` and
//! `IconConverterViewModel`): the image path and Browse on top, the sizes and bit depth on the left, a preview of the
//! image on the right, and the status line and Convert below. A new window each time
//! (`ToolsIntegration.ShowIconConverterWindow`). The conversion is `sharex_tools::icon_converter`, run off the UI
//! thread, then the save dialog asks where the icon goes.
//!
//! GPUI's file dialogs take neither a title nor file type filters, so Browse shows every file and the save dialog
//! offers no "Icon file (*.ico)" choice or `DefaultExtension="ico"`: the name starts as the source's name with `.ico`,
//! and the icon is saved under exactly the name the dialog returns (adding `.ico` afterwards would skip the dialog's
//! overwrite check). GPUI has no wait cursor either, so while converting the window shows "Creating icon..." with
//! Browse and Convert disabled, without `StandardCursorType.Wait`.

use crate::tool_style::{panel, path_text, section_heading};
use sharex_ui::fonts::TextFont as _;
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, relative, size, App, AppContext, Bounds, Context, Corners,
    ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Render, RenderImage,
    SharedString, StatefulInteractiveElement, Styled, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use image::RgbaImage;
use sharex_icons::app as i;
use sharex_l10n::{tools as s, tr};
use sharex_tools::icon_converter::{self as ic, IconBitDepth};
use sharex_ui::{form, form::RadioContent, hsla, icon, Theme};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The longest side of the preview bitmap. The preview is drawn scaled to the panel (`Stretch="Uniform"`), so a larger
/// image is shrunk to this first, which keeps a photo's GPU texture small without a visible difference at window
/// sizes.
const PREVIEW_MAX: u32 = 2048;

/// `ToolsIntegration.ShowIconConverterWindow`: opens a new Icon converter.
pub fn show(cx: &mut App) {
    // Width 860, Height 570, MinWidth 720, MinHeight 500, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(860.0), px(570.0)), cx);
    let title = SharedString::from(tr(s::IconConverterWindow_ShareX_Icon_Converter));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(720.0), px(500.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(IconConverterWindow::new)
    });
    sharex_ui::open_detached(opened, "Icon converter window", cx);
}

/// `GetSelectedSizes`: the checked sizes of `SUPPORTED_SIZES`, in that (ascending) order. `checked` has one entry per
/// supported size (`Is16Selected` to `Is256Selected`).
pub fn selected_sizes(checked: &[bool]) -> Vec<u32> {
    ic::SUPPORTED_SIZES.iter().zip(checked).filter(|(_, on)| **on).map(|(size, _)| *size).collect()
}

/// `Is16Selected` to `Is256Selected` as the window starts: the sizes of `DEFAULT_SIZES` checked.
pub fn default_sizes() -> [bool; 6] {
    let mut sizes = [false; 6];
    for (on, size) in sizes.iter_mut().zip(ic::SUPPORTED_SIZES) {
        *on = ic::DEFAULT_SIZES.contains(size);
    }
    sizes
}

/// `CanConvert`: an image, a size, and nothing running. A decode still running counts as running, so the icon is never
/// made from an image that is about to be replaced (legacy decodes on the UI thread, where this cannot happen).
pub fn convert_enabled(has_image: bool, checked: &[bool], busy: bool, loading: bool) -> bool {
    !busy && !loading && ic::can_convert(has_image, &selected_sizes(checked))
}

/// The folder the save dialog starts in: the source image's folder, or the home folder. (Avalonia's picker starts in
/// the platform's last-used folder; GPUI's needs one.)
pub fn save_folder(source: Option<&Path>) -> PathBuf {
    source
        .and_then(Path::parent)
        .filter(|d| d.is_dir())
        .map(Path::to_path_buf)
        .or_else(|| dirs::home_dir().filter(|d| d.is_dir()))
        .unwrap_or_else(std::env::temp_dir)
}

/// `IconConverterViewModel_Image_dimensions`: "{0} × {1} pixels".
pub fn image_details(width: u32, height: u32) -> String {
    tr(s::IconConverterViewModel_Image_dimensions).replace("{0}", &width.to_string()).replace("{1}", &height.to_string())
}

/// A `{0}` status message (`Icon_saved`, `Failed_create_icon`).
fn status_with(key: sharex_l10n::Key, value: &str) -> String {
    tr(key).replace("{0}", value)
}

/// `Image Stretch="Uniform"`: the image scaled up or down to fit `width` x `height`, keeping its aspect ratio, centred
/// (Avalonia centres a `Stretch`-aligned `Image` whose content is smaller than its slot), with its edges rounded to
/// whole pixels by layout rounding. Sizes are in pixels; an image pixel is one logical pixel at 96 DPI.
pub fn uniform_bounds(x: f32, y: f32, width: f32, height: f32, image_width: f32, image_height: f32) -> (f32, f32, f32, f32) {
    if image_width <= 0.0 || image_height <= 0.0 || width <= 0.0 || height <= 0.0 {
        return (x, y, width.max(0.0), height.max(0.0));
    }
    let scale = (width / image_width).min(height / image_height);
    let (w, h) = (image_width * scale, image_height * scale);
    let left = (x + (width - w) / 2.0).round();
    let top = (y + (height - h) / 2.0).round();
    let right = (x + (width + w) / 2.0).round();
    let bottom = (y + (height + h) / 2.0).round();
    (left, top, (right - left).max(1.0), (bottom - top).max(1.0))
}

/// A decoded image: the pixels the icon is made from, and the preview of them.
struct Loaded {
    path: PathBuf,
    source: Arc<RgbaImage>,
    preview: Arc<RenderImage>,
    preview_size: (u32, u32),
}

/// `SKBitmap.Decode` and `ToAvaloniBitmap`, off the UI thread.
fn decode(path: PathBuf) -> Option<Loaded> {
    let source = ic::load_image(&path)?;
    let (w, h) = source.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let scaled;
    let preview_image = if w.max(h) > PREVIEW_MAX {
        let scale = PREVIEW_MAX as f32 / w.max(h) as f32;
        let (pw, ph) = (((w as f32 * scale).round() as u32).max(1), ((h as f32 * scale).round() as u32).max(1));
        scaled = image::imageops::resize(&source, pw, ph, image::imageops::FilterType::Triangle);
        &scaled
    } else {
        &source
    };
    let (pw, ph) = preview_image.dimensions();
    let preview = sharex_editor::surface::render_image(preview_image, 0, 0, pw, ph);
    Some(Loaded { path, source: Arc::new(source), preview, preview_size: (w, h) })
}

pub struct IconConverterWindow {
    /// `ImagePath`.
    image_path: Option<PathBuf>,
    /// `_sourceBitmap`.
    source: Option<Arc<RgbaImage>>,
    /// `PreviewImage`, with the source's size (the preview may be smaller; it is drawn at the source's aspect ratio).
    preview: Option<(Arc<RenderImage>, u32, u32)>,
    /// `ImageDetails`.
    details: String,
    /// `StatusText`.
    status: String,
    /// `IsBusy`.
    busy: bool,
    /// `Is16Selected` to `Is256Selected`, in `SUPPORTED_SIZES` order.
    sizes: [bool; 6],
    /// `SelectedBitDepth`.
    bit_depth: IconBitDepth,
    /// Which load is the latest: a slower earlier decode does not replace a newer image.
    load_version: u64,
    /// The latest load is still decoding.
    loading: bool,
    focus: FocusHandle,
}

impl IconConverterWindow {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            image_path: None,
            source: None,
            preview: None,
            details: tr(s::IconConverterViewModel_Drop_or_choose).to_string(),
            status: String::new(),
            busy: false,
            sizes: default_sizes(),
            bit_depth: ic::DEFAULT_BIT_DEPTH,
            load_version: 0,
            loading: false,
            focus: cx.focus_handle(),
        }
    }

    /// `CanConvert`.
    fn can_convert(&self) -> bool {
        convert_enabled(self.source.is_some(), &self.sizes, self.busy, self.loading)
    }

    /// `BrowseAsync`: picks one file and loads it.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types()).title(tr(s::IconConverterViewModel_Select_image_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| match receiver.await {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update_in(cx, |this, window, cx| this.load_image(path, window, cx));
                }
            }
            // No file picker (a missing portal on Linux): `Image_picker_unavailable`, as legacy says without one.
            Ok(Err(e)) => {
                log::warn!("the image picker failed: {e:#}");
                let _ = this.update(cx, |this, cx| {
                    this.status = tr(s::IconConverterViewModel_Image_picker_unavailable).to_string();
                    cx.notify();
                });
            }
            _ => {}
        })
        .detach();
    }

    /// `LoadImage`: decodes off the UI thread; on success the image, preview, path and details replace the old ones
    /// and the status clears, otherwise the old image stays and the status says the file is not an image.
    fn load_image(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.load_version += 1;
        self.loading = true;
        cx.notify();
        let version = self.load_version;
        cx.spawn_in(window, async move |this, cx| {
            let loaded = sharex_ui::large_stack::spawn_opt("icon-converter-decode", move || decode(path)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.load_version != version {
                    return;
                }
                this.loading = false;
                match loaded {
                    Some(loaded) => {
                        let (w, h) = loaded.preview_size;
                        if let Some((old, _, _)) = this.preview.replace((loaded.preview, w, h)) {
                            let _ = window.drop_image(old);
                        }
                        this.source = Some(loaded.source);
                        this.image_path = Some(loaded.path);
                        this.details = image_details(w, h);
                        this.status.clear();
                    }
                    None => this.status = tr(s::IconConverterViewModel_Image_load_failed).to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `ConvertAsync`: builds the icon off the UI thread, then asks where to save it. Saving shows "Icon saved to",
    /// cancelling clears the status, and a failure shows "Failed to create icon".
    fn convert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_convert() {
            return;
        }
        let Some(source) = self.source.clone() else { return };
        let sizes = selected_sizes(&self.sizes);
        let bit_depth = self.bit_depth;
        let folder = save_folder(self.image_path.as_deref());
        let name = ic::suggested_file_name(self.image_path.as_deref());
        self.busy = true;
        self.status = tr(s::IconConverterViewModel_Creating_icon).to_string();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let finish = |this: &gpui::WeakEntity<Self>, status: String, cx: &mut gpui::AsyncWindowContext| {
                let _ = this.update(cx, |this, cx| {
                    this.busy = false;
                    this.status = status;
                    cx.notify();
                });
            };
            let icon = match sharex_ui::large_stack::spawn_fallible("icon-converter-convert", move || ic::convert(&source, &sizes, bit_depth)).await {
                Ok(icon) => icon,
                Err(e) => {
                    log::warn!("failed to create the icon: {e:#}");
                    return finish(&this, status_with(s::IconConverterViewModel_Failed_create_icon, &format!("{e:#}")), cx);
                }
            };
            let types = [sharex_ui::save_dialog::FileType::new(tr(s::IconConverterWindow_Icon_file), &["ico"])];
            let Ok(receiver) = this.update(cx, |_, cx| sharex_ui::save_dialog::prompt_for_new_path(&folder, Some(&name), &types, cx)) else { return };
            let path = match receiver.await {
                Ok(Ok(Some(path))) => path,
                Ok(Err(e)) => {
                    log::warn!("the icon save dialog failed: {e:#}");
                    return finish(&this, tr(s::IconConverterViewModel_Save_dialog_unavailable).to_string(), cx);
                }
                _ => return finish(&this, String::new(), cx),
            };
            let saved = {
                let path = path.clone();
                sharex_ui::large_stack::spawn_fallible("icon-converter-save", move || ic::save_icon(&icon, &path)).await
            };
            let status = match saved {
                Ok(()) => status_with(s::IconConverterViewModel_Icon_saved, &path.to_string_lossy()),
                Err(e) => {
                    log::warn!("failed to save the icon: {e:#}");
                    status_with(s::IconConverterViewModel_Failed_create_icon, &format!("{e:#}"))
                }
            };
            finish(&this, status, cx);
        })
        .detach();
    }

    /// The source panel: `Image`, the path (or "No image selected") and Browse.
    fn source_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &theme.palette;
        // `TargetNullValue='No image selected'`, a literal in the XAML, translated here.
        let path = self.image_path.as_ref().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| tr(s::ImageComparerWindow_No_image_selected).into());
        let enabled = !self.busy;
        panel(p)
            .p(px(12.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(section_heading(tr(s::IconConverterWindow_Image), p))
            .child(path_text(path, p).flex_1())
            .child(
                sharex_ui::content_text(sharex_ui::a11y::name(sharex_ui::controls::text_button_frame("icon-browse", sharex_ui::controls::ButtonContent::Text, enabled, p), tr(s::IconConverterWindow_Browse)))
                    .min_h(px(40.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_weight(FontWeight::NORMAL)
                    .child(tr(s::IconConverterWindow_Browse))
                    .when(enabled, |d| d.on_click(cx.listener(|this, _, window, cx| this.browse(window, cx)))),
            )
    }

    /// The options panel: the six size check boxes in two columns and the two bit depth radio buttons.
    fn options_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &theme.palette;
        let labels = [
            s::IconConverterWindow_16_pixels,
            s::IconConverterWindow_32_pixels,
            s::IconConverterWindow_48_pixels,
            s::IconConverterWindow_64_pixels,
            s::IconConverterWindow_128_pixels,
            s::IconConverterWindow_256_pixels,
        ];
        let check = |index: usize, cx: &mut Context<Self>| {
            let entity = cx.entity().downgrade();
            let text = tr(labels[index]);
            // The content is a `TextBlock FontWeight="Normal"`, so the global `TextBlock` style draws it in the
            // TextBlock font and `Text.Secondary`, checked or not, not in Inter and the check box's state colour.
            let label = div()
                .text_font(theme.font_family)
                .line_height(relative(theme.line_height))
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(p.text_secondary))
                .child(sharex_ui::rounded_text::rounded_text(text));
            sharex_ui::a11y::name(
                form::check_box_with(("icon-size", index), label, self.sizes[index], true, p, move |on, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.sizes[index] = on;
                        cx.notify();
                    });
                }),
                text,
            )
            // `MinHeight` 32 with no margin: the rows are 32 + `RowSpacing` 10 apart (the helper's 1px margin is for
            // the settings pages).
            .my(px(0.0))
        };
        // `Grid ColumnDefinitions="*,*" RowSpacing="10" ColumnSpacing="12"`: each check box is left aligned in its
        // half, only as wide as its label (#617).
        let cell = |check: gpui::Stateful<gpui::Div>| div().flex_1().min_w_0().flex().child(check);
        let mut grid = div().flex().flex_col().gap(px(10.0));
        for row in 0..3 {
            let (left, right) = (check(row * 2, cx), check(row * 2 + 1, cx));
            grid = grid.child(div().flex().gap(px(12.0)).child(cell(left)).child(cell(right)));
        }
        let radio = |depth: IconBitDepth, label: &'static str, cx: &mut Context<Self>| {
            let entity = cx.entity().downgrade();
            radio_button(("icon-depth", depth.bits() as usize), label, self.bit_depth == depth, theme, move |_, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.bit_depth = depth;
                    cx.notify();
                });
            })
        };
        let depth_8 = radio(IconBitDepth::Palette8, tr(s::IconConverterWindow_8_bits_256_colors), cx);
        let depth_32 = radio(IconBitDepth::TrueColor32, tr(s::IconConverterWindow_32_bits_16_7M_colors), cx);
        div().w(px(340.0)).flex_none().min_h_0().child(
            panel(p)
                .size_full()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(20.0))
                .child(div().child(section_heading(tr(s::IconConverterWindow_Sizes), p).mb(px(8.0))).child(grid))
                .child(
                    div()
                        .child(section_heading(tr(s::IconConverterWindow_Bit_depth), p).mb(px(8.0)))
                        .child(div().flex().flex_col().gap(px(8.0)).child(depth_8).child(depth_32)),
                ),
        )
    }

    /// The preview panel: the image and its size, or the drop hint while there is none.
    fn preview_panel(&self, theme: &Theme) -> impl IntoElement {
        let p = &theme.palette;
        let body = if let Some((image, w, h)) = self.preview.clone() {
            let (w, h) = (w as f32, h as f32);
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div().flex_1().min_h_0().p(px(8.0)).child(
                        canvas(
                            |_, _, _| (),
                            move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                                let (x, y, bw, bh) = uniform_bounds(
                                    f32::from(bounds.origin.x),
                                    f32::from(bounds.origin.y),
                                    f32::from(bounds.size.width),
                                    f32::from(bounds.size.height),
                                    w,
                                    h,
                                );
                                let target = Bounds::new(point(px(x), px(y)), size(px(bw), px(bh)));
                                let _ = window.paint_image(target, target, Corners::default(), image, 0, false);
                            },
                        )
                        .size_full(),
                    ),
                )
                .child(rounded_line(13.0, theme).flex().justify_center().font_weight(FontWeight::NORMAL).child(self.details.clone()))
        } else {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(icon(i::FILE_IMAGE, 46.0, p.text_secondary))
                .child(rounded_line(16.0, theme).text_size(px(16.0)).text_color(hsla(p.text)).child(tr(s::IconConverterWindow_Drop_an_image_here)))
                .child(rounded_line(13.0, theme).font_weight(FontWeight::NORMAL).child(tr(s::IconConverterWindow_or_use_Browse_to_choose_a_file)))
        };
        div().flex_1().min_w_0().min_h_0().child(panel(p).size_full().overflow_hidden().p(px(16.0)).child(body))
    }
}

/// A `TextBlock` inside a button's `StackPanel`: the TextBlock font, not the Inter of a button's own text, at the
/// button's Normal weight (measured on the reference: SemiBold makes Convert 2px wider).
fn text_block(text: &'static str, theme: &Theme) -> gpui::Div {
    div().text_font(theme.font_family).line_height(relative(theme.line_height)).font_weight(FontWeight::NORMAL).child(text)
}

/// One `TextBlock` line of `font_size` as Avalonia lays it out: the font's natural line at the top of a box that layout
/// rounding takes up to whole pixels (13px Segoe UI: 17.3 to 18; 16px: 21.3 to 22). GPUI would centre the text in a
/// taller line instead, 0.4px lower.
fn rounded_line(font_size: f32, theme: &Theme) -> gpui::Div {
    div().h(px((font_size * theme.line_height).ceil())).line_height(relative(theme.line_height))
}

/// A Fluent `RadioButton` ([`sharex_ui::form::radio_button`]) with a `TextBlock FontWeight="Normal"` as its content.
fn radio_button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    checked: bool,
    theme: &Theme,
    on_select: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    sharex_ui::form::radio_button(id, label, RadioContent::TextBlock, text_block(label, theme), checked, &theme.palette, on_select)
}

impl Render for IconConverterWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let can_convert = self.can_convert();
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        div()
            .id("icon-converter")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.source_panel(&theme, cx))
            .child(div().flex_1().min_h_0().flex().gap(px(12.0)).child(self.options_panel(&theme, cx)).child(self.preview_panel(&theme)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(div().flex_1().min_w_0().font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(self.status.clone())))
                    .child(
                        sharex_ui::a11y::name(sharex_ui::controls::button_frame("icon-convert", &p, false, !can_convert), tr(s::IconConverterWindow_Convert))
                            .min_h(px(40.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, can_convert, &p).rest))
                            .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::FILE_DOWNLOAD, size, false, can_convert, &p), sharex_ui::fields::button_text_block(tr(s::IconConverterWindow_Convert), cx)))
                            .when(can_convert, |d| d.on_click(cx.listener(|this, _, window, cx| this.convert(window, cx)))),
                    ),
            )
            // `DragDrop.AllowDrop`: the first dropped file is loaded, unless a conversion is running.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if let Some(path) = paths.paths().iter().find(|p| p.is_file()) {
                    this.load_image(path.clone(), window, cx);
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_sizes_follow_the_check_boxes_in_ascending_order() {
        assert_eq!(selected_sizes(&[true; 6]), vec![16, 32, 48, 64, 128, 256]);
        assert_eq!(selected_sizes(&[false, true, false, false, true, false]), vec![32, 128]);
        assert!(selected_sizes(&[false; 6]).is_empty());
    }

    #[test]
    fn the_window_starts_with_every_size_checked() {
        assert_eq!(default_sizes(), [true; 6]);
        assert_eq!(selected_sizes(&default_sizes()), vec![16, 32, 48, 64, 128, 256]);
    }

    #[test]
    fn convert_needs_an_image_a_size_and_nothing_running() {
        let one = [false, false, false, false, false, true];
        assert!(convert_enabled(true, &one, false, false));
        assert!(!convert_enabled(false, &[true; 6], false, false));
        assert!(!convert_enabled(true, &[false; 6], false, false));
        // Converting, or a newer image still decoding.
        assert!(!convert_enabled(true, &[true; 6], true, false));
        assert!(!convert_enabled(true, &[true; 6], false, true));
    }

    #[test]
    fn the_save_dialog_starts_in_the_source_folder() {
        let dir = std::env::temp_dir();
        assert_eq!(save_folder(Some(&dir.join("photo.png"))), dir);
        // A missing folder falls back to an existing one.
        assert!(save_folder(Some(Path::new("/no/such/folder/photo.png"))).is_dir());
        assert!(save_folder(None).is_dir());
    }

    #[test]
    fn details_and_status_fill_in_their_values() {
        assert_eq!(image_details(640, 480), "640 × 480 pixels");
        assert_eq!(status_with(s::IconConverterViewModel_Icon_saved, "C:\\a.ico"), "Icon saved to C:\\a.ico");
        assert_eq!(status_with(s::IconConverterViewModel_Failed_create_icon, "disk full"), "Failed to create icon: disk full");
    }

    #[test]
    fn preview_fills_the_area_keeping_its_aspect_ratio() {
        // Smaller than the area: scaled up (`StretchDirection` is `Both`), centred.
        assert_eq!(uniform_bounds(0.0, 0.0, 400.0, 300.0, 16.0, 16.0), (50.0, 0.0, 300.0, 300.0));
        // Larger: scaled down to fit the narrower side.
        assert_eq!(uniform_bounds(10.0, 20.0, 400.0, 300.0, 1600.0, 900.0), (10.0, 58.0, 400.0, 225.0));
        // No image or no room: the whole area.
        assert_eq!(uniform_bounds(0.0, 0.0, 50.0, 40.0, 0.0, 10.0), (0.0, 0.0, 50.0, 40.0));
    }

    #[test]
    fn decode_rejects_files_that_are_not_images() {
        let dir = std::env::temp_dir().join(format!("sharex-icon-window-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("not-an-image.png");
        std::fs::write(&bad, b"not an image").unwrap();
        assert!(decode(bad).is_none());
        assert!(decode(dir.join("missing.png")).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
