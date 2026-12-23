//! The preview of the Image resizer, converter and watermark: the selected image as the tool would write it
//! ([`ToolPreview`]), made in the background ([`refresh`]) and drawn under the image's path and size ([`panel`]).

use crate::image_list::ImageListWindow;
use crate::image_resizer_window::{image_bounds, paint_checkerboard};
use crate::tool_style::{path_text, tool_panel};
use gpui::{
    canvas, div, point, px, size, App, Bounds, Context, Corners, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, RenderImage, Styled,
    Task, Window,
};
use sharex_theme::Palette;
use sharex_ui::border::ScaledBorder;
use sharex_ui::{hsla, icon};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// The preview's texture and the decoded preview, for the image viewer.
struct Picture {
    texture: Arc<RenderImage>,
    source: Arc<image::RgbaImage>,
}

/// What a window's preview shows.
#[derive(Default)]
pub(crate) struct ToolPreview {
    picture: Option<Picture>,
    /// The size text made with the preview (`PreviewSizeText`), empty after a failure.
    pub(crate) size_text: String,
    loading: bool,
    /// Makes the next preview; dropped (cancelled) when a newer refresh replaces it.
    task: Option<Task<()>>,
}

impl ToolPreview {
    fn set(&mut self, picture: Option<Picture>, size_text: String, window: &mut Window) {
        if let Some(old) = std::mem::replace(&mut self.picture, picture) {
            let _ = window.drop_image(old.texture);
        }
        self.size_text = size_text;
        self.loading = false;
    }
}

/// A window with a preview of its image list's selected image.
pub(crate) trait ToolPreviewWindow: ImageListWindow {
    /// The ids of the progress bar and of the area that opens the image viewer.
    const PREVIEW_IDS: (&'static str, &'static str);

    fn preview(&self) -> &ToolPreview;
    fn preview_mut(&mut self) -> &mut ToolPreview;
}

/// `QueuePreviewRefresh`: after 100ms without another change, runs `make` with the selected image off the UI thread and
/// shows the encoded image it returns with its size text. No bytes give no preview, and a failure clears the preview.
pub(crate) fn refresh<V: ToolPreviewWindow>(
    view: &mut V,
    make: impl FnOnce(&Path) -> anyhow::Result<(Vec<u8>, String)> + Send + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let Some(file) = view.list().preview_file().filter(|f| f.is_file()).map(Path::to_path_buf) else {
        let preview = view.preview_mut();
        preview.task = None;
        preview.set(None, String::new(), window);
        return;
    };
    let preview = view.preview_mut();
    preview.loading = true;
    preview.task = Some(cx.spawn_in(window, async move |this, cx| {
        cx.background_executor().timer(Duration::from_millis(100)).await;
        let result = sharex_ui::large_stack::spawn_fallible("image-tool-preview", move || {
            let (bytes, size_text) = make(&file)?;
            if bytes.is_empty() {
                return anyhow::Ok((None, size_text));
            }
            let source = image::load_from_memory(&bytes)?.into_rgba8();
            let texture = sharex_editor::surface::render_image(&source, 0, 0, source.width(), source.height());
            Ok((Some(Picture { texture, source: Arc::new(source) }), size_text))
        })
        .await;
        let _ = this.update_in(cx, |this, window, cx| {
            let (picture, size_text) = result.unwrap_or_else(|e| {
                log::warn!("failed to create the image preview: {e:#}");
                (None, String::new())
            });
            this.preview_mut().set(picture, size_text, window);
            cx.notify();
        });
    }));
}

/// The right column: the previewed file's path and `size_text` over the preview, scaled down only.
pub(crate) fn panel<V: ToolPreviewWindow>(view: &V, size_text: String, p: &Palette) -> impl IntoElement + use<V> {
    let file = view.list().preview_file();
    let path = file.map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let (loading_id, viewer_id) = V::PREVIEW_IDS;
    let mut body = div().flex_1().min_h_0().relative();
    if view.preview().loading {
        // `ProgressBar IsIndeterminate="True" Height="4"` over the top of the preview.
        body = body.child(sharex_ui::progress::busy_bar(loading_id, p).absolute().top_0().left_0().right_0());
    }
    if let Some(picture) = &view.preview().picture {
        let (texture, source) = (picture.texture.clone(), picture.source.clone());
        let (w, h) = (source.width() as f32, source.height() as f32);
        // `OnPreviewPointerPressed`: the preview in the image viewer, named after the previewed file (`Cursor="Hand"`).
        let name = file.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
        body = body.child(
            div()
                .id(viewer_id)
                .absolute()
                .inset(px(12.0))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| crate::image_viewer::show_image(source.clone(), name.clone(), cx)),
        );
        body = body.child(
            canvas(
                |_, _, _| (),
                move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                    let (x, y, bw, bh) = image_bounds(f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width), f32::from(bounds.size.height), w, h);
                    let target = Bounds::new(point(px(x), px(y)), size(px(bw), px(bh)));
                    paint_checkerboard(target, bounds.origin, window);
                    let _ = window.paint_image(target, target, Corners::default(), texture, 0, false);
                },
            )
            .absolute()
            .inset(px(12.0)),
        );
    }
    if view.list().images.is_empty() {
        body = body.child(div().absolute().inset_0().flex().items_center().justify_center().child(icon(sharex_icons::app::IMAGE, 54.0, p.text_secondary)));
    }
    div().flex_1().min_w_0().min_h_0().child(
        tool_panel(p)
            .p_0()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .bg(hsla(p.background_toolbar))
                    .scaled_border_b(1.0)
                    .border_color(hsla(p.border))
                    .px(px(12.0))
                    // Padding 12,10 around a TextBlock line that Avalonia's layout rounding takes up to 18px.
                    .h(px(39.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(path_text(path, p).flex_1())
                    .child(div().text_color(hsla(p.text_secondary)).child(size_text)),
            )
            .child(body),
    )
}
