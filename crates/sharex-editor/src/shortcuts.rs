//! The shortcuts that edit annotations, and the clipboard they are copied to and pasted from (`EditorView.OnKeyDown`,
//! `EditorView.ClipboardHandler`), shared by the Image Editor and Region Capture.

use crate::toolbar::ToolbarHost;
use gpui::{Context, Keystroke, Window};
use sharex_core::clipboard_read;
use std::path::PathBuf;

/// Does what the keystroke means for the annotations, if it means anything to them. The toolbar's own hotkeys go first,
/// except on the keys that act on the selection ([`edits_selection`]).
pub fn annotation_shortcut<H: ToolbarHost>(host: &mut H, k: &Keystroke, window: &mut Window, cx: &mut Context<H>) -> bool {
    let (ctrl, shift) = (k.modifiers.control || k.modifiers.platform, k.modifiers.shift);
    if !ctrl && let Some((dx, dy)) = arrow_step(&k.key, shift) {
        let editor = host.editor_mut();
        if editor.selected().is_some() && !editor.is_interacting() {
            let changes = editor.nudge_selected(dx as f32, dy as f32);
            host.apply(changes, window, cx);
        } else if host.popup().is_none() {
            // As in ShareX 21's editor (`ShapeManager.form_KeyDown`), to place the pointer to the pixel before a shape
            // or crop is started and while it is dragged. An open popup keeps the pointer where it is.
            host.move_pointer(dx, dy, window);
        }
        return true;
    }
    let editor = host.editor_mut();
    let changes = match (ctrl, shift, sharex_ui::keys::key_name(k)) {
        (true, false, "z") => editor.undo(),
        (true, false, "y") | (true, true, "z") => editor.redo(),
        (true, false, "d") => editor.duplicate_selected(),
        (true, false, "x") => {
            cut(host, window, cx);
            return true;
        }
        (true, true, "c") => {
            copy(host);
            return true;
        }
        (true, false, "v") => {
            paste(window, cx);
            return true;
        }
        (false, false, "delete") => editor.delete_selected(),
        (false, true, "delete") => editor.clear_annotations(),
        (false, false, "home") => editor.reorder_selected(true, true),
        (false, false, "end") => editor.reorder_selected(false, true),
        (false, false, "pageup") => editor.reorder_selected(true, false),
        (false, false, "pagedown") => editor.reorder_selected(false, false),
        _ => return false,
    };
    host.apply(changes, window, cx);
    true
}

/// How far an arrow key moves the selected annotation or the pointer, in pixels: 1, or 10 with Shift.
fn arrow_step(key: &str, shift: bool) -> Option<(i32, i32)> {
    let step = if shift { 10 } else { 1 };
    match key {
        "up" => Some((0, -step)),
        "down" => Some((0, step)),
        "left" => Some((-step, 0)),
        "right" => Some((step, 0)),
        _ => None,
    }
}

/// Whether `key` (from `sharex_ui::keys::key_name`) deletes or moves the selected annotation, which a tool's hotkey on the same key doesn't replace.
pub fn edits_selection(key: &str) -> bool {
    matches!(key, "delete" | "up" | "down" | "left" | "right")
}

/// Copies the selected annotation (`OnCopyRequested`).
pub fn copy<H: ToolbarHost>(host: &mut H) {
    if host.editor_mut().copy_selected() {
        annotation_copied();
    }
}

/// Copies the selected annotation and deletes it (`OnCutRequested`).
pub fn cut<H: ToolbarHost>(host: &mut H, window: &mut Window, cx: &mut Context<H>) {
    if host.editor().selected().is_some() {
        let changes = host.editor_mut().cut_selected();
        annotation_copied();
        host.apply(changes, window, cx);
    }
}

/// Clears the system clipboard, which a paste looks at first: a screenshot still on it would be pasted in place of the
/// annotation that was just copied.
fn annotation_copied() {
    #[cfg(not(test))]
    if let Err(e) = sharex_core::clipboard::clear() {
        log::warn!("clearing the clipboard for a copied annotation failed: {e:#}");
    }
}

/// Ctrl+V: image files or an image on the system clipboard first, then a copied annotation (`OnPasteRequested`).
pub fn paste<H: ToolbarHost>(window: &mut Window, cx: &mut Context<H>) {
    cx.spawn_in(window, async move |this, cx| {
        let picture = clipboard_picture(true).await;
        let _ = this.update_in(cx, |host, window, cx| match picture {
            Some((image, file)) => host.insert_pasted_image(image, file.map(|f| f.to_string_lossy().into_owned()), window, cx),
            None => host.paste_annotation(window, cx),
        });
    })
    .detach();
}

/// The image on the clipboard, or the first image file copied to it that reads, whichever is there, the files looked at
/// first or last. Another program owns the clipboard and may never hand it over, so the UI thread doesn't wait for it.
pub(crate) async fn clipboard_picture(files_first: bool) -> Option<(image::RgbaImage, Option<PathBuf>)> {
    if files_first && let Some((image, file)) = copied_image_file().await {
        return Some((image, Some(file)));
    }
    if let Some(image) = clipboard_read::read_image().await {
        return Some((image, None));
    }
    if files_first {
        return None;
    }
    copied_image_file().await.map(|(image, file)| (image, Some(file)))
}

/// The first image file that reads among the files copied to the clipboard. The list is another program's: a network
/// share, a pipe or a device is not opened (#883).
async fn copied_image_file() -> Option<(image::RgbaImage, PathBuf)> {
    let files = clipboard_read::read_bounded(|| {
        let mut files = arboard::Clipboard::new().ok()?.get().file_list().ok()?;
        files.retain(|f| sharex_core::files::is_image_file(f) && clipboard_read::clipboard_file_is_readable(f));
        (!files.is_empty()).then_some(files)
    })
    .await?;
    sharex_ui::large_stack::spawn_opt("editor-clipboard-file", move || files.into_iter().find_map(|f| sharex_imaging::load_image(&f).ok().map(|image| (image, f)))).await
}
