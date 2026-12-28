//! `StartScreen`: shown in the canvas area while no document is open. Quick actions on the left (New file, Open, new
//! from the clipboard or a screenshot), the recent files on the right as a list or as tiles.

use sharex_core::files::file_name;
use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use crate::window::PhotoEditorWindow;
use gpui::{
    div, img, prelude::FluentBuilder, px, Context, FontWeight, ImageSource, InteractiveElement, IntoElement, MouseButton,
    ObjectFit, ParentElement, RenderImage, StatefulInteractiveElement, Styled, StyledImage,
};
use sharex_icons::photo_editor as icons;
use sharex_l10n::{photo_editor as s, tr};
use sharex_theme::photo_editor::colors as c;
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_ui::{accent_gradient, hsla, icon, Theme};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// How many recent files the start screen lists (`Take(12)`).
pub const SHOWN_RECENT_FILES: usize = 12;

/// The recent files the start screen lists: the first twelve that still exist.
pub fn shown_recent_files(recent: &[String], exists: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    recent.iter().map(PathBuf::from).filter(|p| exists(p)).take(SHOWN_RECENT_FILES).collect()
}

/// The recent files the start screen shows and their dates, read when it is refreshed (`Refresh`), not each frame.
#[derive(Default)]
pub struct RecentList(Vec<(PathBuf, String)>);

impl RecentList {
    /// `Refresh`: the first twelve recent files that exist, with their last write times.
    pub fn read(recent: &[String]) -> Self {
        RecentList(shown_recent_files(recent, Path::is_file).into_iter().map(|p| {
            let date = modified(&p);
            (p, date)
        }).collect())
    }
}

/// Whether `LoadThumbnail` decodes a thumbnail for the file: PNG, JPEG, BMP, GIF and WebP only.
pub fn has_thumbnail(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).is_some_and(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp"))
}

#[derive(Clone)]
enum Thumb {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

/// Decoded thumbnails, by file and decode width (`Bitmap.DecodeToWidth`: 112 for a row, 304 for a tile), with the
/// file's last write time.
#[derive(Default)]
pub struct Thumbnails {
    shown: HashMap<(PathBuf, u32), (Option<SystemTime>, Thumb)>,
    /// Images no longer shown, for the window to take out of the GPU atlas.
    pub(crate) stale: Vec<Arc<RenderImage>>,
}

impl Thumbnails {
    /// Forgets the thumbnails of files written since, so they are decoded again.
    pub(crate) fn forget_changed(&mut self) {
        self.shown.retain(|(path, _), (time, thumb)| {
            let same = write_time(path) == *time;
            if !same && let Thumb::Ready(image) = thumb {
                self.stale.push(image.clone());
            }
            same
        });
    }
}

fn decode(path: &Path, width: u32) -> Option<Arc<RenderImage>> {
    // By what the file holds, as opening it does: a PNG saved as `.jpg` has a thumbnail too.
    let image = sharex_imaging::decode_oriented(image::ImageReader::open(path).ok()?.with_guessed_format().ok()?, true).ok()?;
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let height = ((h as u64 * width as u64 + w as u64 / 2) / w as u64).max(1) as u32;
    let scaled = sharex_imaging::resize_filtered(&image, width, height, image::imageops::FilterType::Triangle);
    Some(sharex_ui::to_render_image(scaled))
}

/// The thumbnail of `path`, starting its decode in the background the first time it is asked for.
fn thumbnail(view: &mut PhotoEditorWindow, path: &Path, width: u32, cx: &mut Context<PhotoEditorWindow>) -> Option<Arc<RenderImage>> {
    if !has_thumbnail(path) {
        return None;
    }
    let key = (path.to_path_buf(), width);
    match view.thumbnails.shown.get(&key).map(|(_, thumb)| thumb) {
        Some(Thumb::Ready(image)) => return Some(image.clone()),
        Some(_) => return None,
        None => {}
    }
    let time = write_time(path);
    view.thumbnails.shown.insert(key.clone(), (time, Thumb::Loading));
    let decode_path = key.0.clone();
    let task = sharex_ui::large_stack::spawn_opt("photo-editor-start-thumb", move || decode(&decode_path, width));
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |v, cx| {
            // Unless the file was written meanwhile, and another decode started.
            if let Some(entry) = v.thumbnails.shown.get_mut(&key).filter(|(t, _)| *t == time) {
                entry.1 = result.map(Thumb::Ready).unwrap_or(Thumb::Failed);
                cx.notify();
            }
        });
    })
    .detach();
    None
}

fn write_time(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// `File.GetLastWriteTime(path).ToString("g")`.
fn modified(path: &Path) -> String {
    write_time(path)
        .map(|t| sharex_core::locale::short_date_time(&chrono::DateTime::<chrono::Local>::from(t).naive_local()))
        .unwrap_or_default()
}

/// `ActionButton`: `Button.primary` (the accent fill) or `Button.secondary` (a 2px outline), pill shaped.
fn action_button(id: &'static str, text: &'static str, primary: bool, command: &'static str, cx: &mut Context<PhotoEditorWindow>) -> impl IntoElement {
    let p = crate::controls::editor_palette(cx);
    let base = sharex_ui::a11y::button(div().id(id), text)
        .min_h(px(32.0))
        .px(px(16.0))
        .py(px(3.0))
        .rounded(px(15.0))
        .flex()
        .items_center()
        .justify_center()
        .text_center()
        .font_weight(FontWeight::SEMIBOLD)
        .on_click(cx.listener(move |v, _, window, cx| v.execute(command, window, cx)));
    if primary {
        let (start, fg) = (p.accent_start, p.accent_foreground);
        base.bg(accent_gradient(&p))
            .scaled_border(1.0)
            .border_color(hsla(p.accent_border))
            .text_color(hsla(fg))
            .hover(move |s| s.bg(hsla(start)))
            .active(|s| s.opacity(0.85))
            .child(sharex_ui::line_text::wrapping(text))
    } else {
        base.scaled_border(2.0)
            .border_color(hsla(c::SECONDARY_BORDER))
            .text_color(hsla(c::TEXT))
            .hover(|s| s.bg(hsla(c::HOVER)).border_color(hsla(c::SECONDARY_BORDER_HOVER)))
            .active(|s| s.bg(hsla(c::PRESSED)))
            .child(sharex_ui::line_text::wrapping(text))
    }
}

/// `LinkButton`: a `Button.icon` with a 16px icon and a label that wraps.
fn link_button(id: &'static str, icon_key: &'static str, text: &'static str, command: &'static str, cx: &mut Context<PhotoEditorWindow>) -> impl IntoElement {
    sharex_ui::a11y::button(div().id(id), text)
        .px(px(6.0))
        .py(px(5.0))
        .rounded(px(3.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .hover(|s| s.bg(hsla(c::HOVER)))
        .active(|s| s.bg(hsla(c::PRESSED)))
        .on_click(cx.listener(move |v, _, window, cx| v.execute(command, window, cx)))
        .child(icon(icon_key, 16.0, c::TEXT))
        .child(div().flex_1().min_w_0().child(sharex_ui::line_text::wrapping(text)))
}

/// The 28 by 26 icon buttons beside "Recent".
fn header_button(id: &'static str, icon_key: &'static str, tip: &'static str, enabled: bool) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::button(div().id(id), tip)
        .w(px(28.0))
        .h(px(26.0))
        .rounded(px(3.0))
        .flex()
        .items_center()
        .justify_center()
        // A disabled button shows no tooltip, but keeps it as its help text.
        .map(|d| if enabled { d.tip_styled(tip, crate::window::tooltip_style()) } else { sharex_ui::a11y::help_text(d, tip) })
        .when(enabled, |d| d.hover(|s| s.bg(hsla(c::HOVER))).active(|s| s.bg(hsla(c::PRESSED))))
        .when(!enabled, |d| d.opacity(0.4))
        .child(icon(icon_key, 16.0, c::TEXT))
}

fn thumb_box(image: Option<Arc<RenderImage>>, w: f32, h: f32) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded(px(2.0))
        .overflow_hidden()
        .bg(hsla(c::START_THUMB))
        .when_some(image, |d, image| d.child(img(ImageSource::Render(image)).size_full().object_fit(ObjectFit::Cover)))
}

/// `Clickable`: opens its file on a left press, highlights on hover, shows the path as its tooltip.
fn clickable(id: (&'static str, usize), path: &Path, cx: &mut Context<PhotoEditorWindow>) -> gpui::Stateful<gpui::Div> {
    let open = path.to_path_buf();
    sharex_ui::a11y::on_press_request(sharex_ui::a11y::button(div().id(id), path.display().to_string()), {
        let (view, open) = (cx.entity().downgrade(), open.clone());
        move |window, cx| {
            let _ = view.update(cx, |v, cx| v.open_file(&open, window, cx));
        }
    })
        .p(px(6.0))
        .rounded(px(3.0))
        .cursor_pointer()
        .hover(|s| s.bg(hsla(c::START_CARD_HOVER)))
        .tip_styled(path.display().to_string(), crate::window::tooltip_style())
        .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
            cx.stop_propagation();
            v.open_file(&open, window, cx);
        }))
}

fn recent_row(i: usize, path: &Path, date: String, view: &mut PhotoEditorWindow, cx: &mut Context<PhotoEditorWindow>) -> impl IntoElement {
    let name = file_name(path);
    let folder = path.parent().map(|d| d.display().to_string()).unwrap_or_default();
    let thumb = thumbnail(view, path, 112, cx);
    clickable(("pe-recent", i), path, cx).child(
        div()
            .flex()
            .items_center()
            .child(thumb_box(thumb, 56.0, 42.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .ml(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().text_color(hsla(c::WHITE)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(name))
                    .child(div().text_size(px(11.0)).text_color(hsla(c::TEXT_DIM)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(folder)),
            )
            .child(div().flex_none().ml(px(12.0)).mr(px(4.0)).text_size(px(11.0)).text_color(hsla(c::TEXT_DIM)).child(date)),
    )
}

fn recent_tile(i: usize, path: &Path, date: String, view: &mut PhotoEditorWindow, cx: &mut Context<PhotoEditorWindow>) -> impl IntoElement {
    let name = file_name(path);
    let thumb = thumbnail(view, path, 304, cx);
    clickable(("pe-recent", i), path, cx).mr(px(8.0)).mb(px(8.0)).child(
        div()
            .w(px(152.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(thumb_box(thumb, 152.0, 104.0))
            .child(div().text_color(hsla(c::WHITE)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(name))
            .child(div().text_size(px(11.0)).text_color(hsla(c::TEXT_DIM)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(date)),
    )
}

pub(crate) fn render(view: &mut PhotoEditorWindow, window: &mut gpui::Window, cx: &mut Context<PhotoEditorWindow>) -> impl IntoElement {
    let recent_scroll = sharex_ui::focus::keyed_scroll("pe-start-recent", window, cx);
    let page_scroll = sharex_ui::focus::keyed_scroll("pe-start-screen", window, cx);
    let tiles = view.settings.recent_tiles;
    let any_recent = !view.settings.recent_files.is_empty();
    let files = std::mem::take(&mut view.recent.0);

    let divider = || div().h(px(1.0)).bg(hsla(c::START_DIVIDER));
    let actions = div()
        .flex_none()
        .w(px(190.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .mb(px(14.0))
                .text_size(px(22.0))
                // Avalonia rounds a text line's height up to whole pixels (29.3 to 30 here).
                .line_height(px((22.0 * Theme::get(cx).line_height).ceil()))
                .font_weight(FontWeight::LIGHT)
                .text_color(hsla(c::WHITE))
                .child(tr(s::PhotoEditorWindow_PhotoEditor)),
        )
        .child(action_button("pe-start-new", tr(s::StartScreen_NewFile), true, "file.new", cx))
        .child(action_button("pe-start-open", tr(s::EditorCommands_Open), false, "file.open", cx))
        .child(divider().my(px(8.0)))
        .child(link_button("pe-start-clipboard", icons::CLIPBOARD, tr(s::EditorCommands_NewFromClipboard), "file.newFromClipboard", cx))
        .when(view.services.capture_region.is_some(), |d| {
            d.child(link_button("pe-start-region", icons::CAPTURE_REGION, tr(s::StartScreen_NewFromScreenshotRegion), "file.newFromRegion", cx))
        })
        .when(view.services.capture_fullscreen.is_some(), |d| {
            d.child(link_button("pe-start-screen", icons::CAPTURE_SCREEN, tr(s::EditorCommands_NewFromScreenshotFullScreen), "file.newFromScreen", cx))
        });

    let view_mode = header_button(
        "pe-start-view-mode",
        if tiles { icons::LIST_VIEW } else { icons::TILE_VIEW },
        tr(if tiles { s::StartScreen_ShowAsListTip } else { s::StartScreen_ShowAsTilesTip }),
        true,
    )
    .on_click(cx.listener(|v, _, window, cx| {
        v.settings.recent_tiles = !v.settings.recent_tiles;
        v.save_settings(window, cx);
        v.refresh_start_screen();
        cx.notify();
    }));
    let clear = header_button("pe-start-clear", icons::TRASH, tr(s::StartScreen_ClearRecentFiles), any_recent).when(any_recent, |d| {
        d.on_click(cx.listener(|v, _, window, cx| v.clear_recent_files(window, cx)))
    });
    let header = div()
        .mb(px(6.0))
        .flex()
        .items_center()
        .child(div().flex_1().text_size(px(16.0)).text_color(hsla(c::WHITE)).child(tr(s::StartScreen_Recent)))
        .child(div().flex().gap(px(2.0)).child(view_mode).child(clear));

    let list: Vec<gpui::AnyElement> = files
        .iter()
        .enumerate()
        .map(|(i, (path, date))| {
            if tiles { recent_tile(i, path, date.clone(), view, cx).into_any_element() } else { recent_row(i, path, date.clone(), view, cx).into_any_element() }
        })
        .collect();
    let is_empty = files.is_empty();
    view.recent.0 = files;
    let recent = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(header)
        .child(divider())
        .when(is_empty, |d| d.child(div().my(px(8.0)).text_color(hsla(c::TEXT_DIM)).child(tr(s::StartScreen_NoRecentFiles))))
        .when(!is_empty, |d| {
            let panel = if tiles { div().flex().flex_wrap() } else { div().flex().flex_col().gap(px(2.0)) };
            d.child(
                div()
                    .id("pe-start-recent")
                    .max_h(px(460.0))
                    .overflow_y_scroll()
                    .track_scroll(&recent_scroll)
                    .child(panel.children(list))
                    .vertical_scroll_bar(&recent_scroll, cx),
            )
        });

    div()
        .id("pe-start-screen")
        .absolute()
        .inset_0()
        .bg(hsla(c::START_BACKGROUND))
        .overflow_y_scroll()
        .track_scroll(&page_scroll)
        .child(div().m(px(56.0)).flex().items_start().child(actions).child(div().flex_none().w(px(48.0))).child(recent))
        .vertical_scroll_bar(&page_scroll, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_written_again_loses_its_thumbnail() {
        let path = sharex_test_support::temp_path("thumb.png");
        std::fs::write(&path, b"one").unwrap();
        let mut thumbs = Thumbnails::default();
        thumbs.shown.insert((path.clone(), 112), (write_time(&path), Thumb::Failed));
        thumbs.forget_changed();
        assert_eq!(thumbs.shown.len(), 1);
        let later = SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        thumbs.forget_changed();
        let _ = std::fs::remove_file(&path);
        assert!(thumbs.shown.is_empty());
    }

    #[test]
    fn an_image_named_as_another_format_has_a_thumbnail() {
        let path = sharex_test_support::temp_path("misnamed.jpg");
        image::RgbaImage::new(8, 4).save_with_format(&path, image::ImageFormat::Png).unwrap();
        let thumb = decode(&path, 4);
        let _ = std::fs::remove_file(&path);
        assert!(thumb.is_some());
    }

    #[test]
    fn lists_the_first_twelve_recent_files_that_exist() {
        let recent: Vec<String> = (0..20).map(|i| format!("f{i}.png")).collect();
        let shown = shown_recent_files(&recent, |p| p != Path::new("f1.png"));
        assert_eq!(shown.len(), 12);
        assert_eq!(shown[0], PathBuf::from("f0.png"));
        assert_eq!(shown[1], PathBuf::from("f2.png"));
        assert_eq!(shown[11], PathBuf::from("f12.png"));
    }

    #[test]
    fn thumbnails_only_for_the_formats_the_start_screen_decodes() {
        assert!(has_thumbnail(Path::new("a.PNG")) && has_thumbnail(Path::new("b.jpeg")) && has_thumbnail(Path::new("c.webp")));
        assert!(!has_thumbnail(Path::new("d.sxpe")) && !has_thumbnail(Path::new("e.tiff")) && !has_thumbnail(Path::new("f")));
    }
}
