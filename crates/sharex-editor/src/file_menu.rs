//! The File menu's New and Open recent (`AnnotationToolbar` File flyout): the New image dialog
//! (`NewImageDialogView`) and the recent files list (`RecentImageFiles`).

use crate::view::{EditorView, Modal};
use gpui::component::input::{Input, InputState};
use gpui::{div, prelude::FluentBuilder, px, AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Subscription, Window};
use sharex_annotate::{EditorOptions, Rgba8};
use sharex_l10n::{image_editor as s, tr};
use sharex_theme::Palette;
use sharex_ui::dismiss::{popup, Align, Hanging};
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent};
use sharex_ui::hsla;
use std::path::{Path, PathBuf};

/// The New image dialog's state (`NewImageDialogViewModel`).
pub(crate) struct NewImage {
    width: Entity<InputState>,
    height: Entity<InputState>,
    transparent: bool,
    color: Rgba8,
    picker: Option<(Entity<ColorPicker>, Subscription)>,
}

/// Puts `path` first in the recent files, without duplicates, keeping at most `MaxRecentImageFiles`
/// (`ImageEditorOptions.AddRecentImageFile`).
pub fn add_recent_file(options: &mut EditorOptions, path: &str) {
    if path.is_empty() {
        return;
    }
    options.recent_image_files.retain(|p| p != path);
    options.recent_image_files.insert(0, path.to_string());
    let max = options.max_recent_files();
    options.recent_image_files.truncate(max);
}

/// A size typed in the dialog: whole pixels from 1 to 10000 (`NumericUpDown Minimum="1" Maximum="10000"`).
fn parse_size(text: &str) -> Option<u32> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v.round().clamp(1.0, 10000.0) as u32)
}

impl EditorView {
    /// File > New (Ctrl+N): asks for the size and background of a new image (`OnNewImageRequested`).
    pub(crate) fn open_new_image_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        self.popup = None;
        let width = cx.new(|cx| InputState::new(window, cx).default_value("800"));
        let height = cx.new(|cx| InputState::new(window, cx).default_value("600"));
        sharex_ui::text_undo::number_box(&width, cx);
        sharex_ui::text_undo::number_box(&height, cx);
        self.modal = Some(Modal::NewImage(NewImage { width, height, transparent: true, color: Rgba8::WHITE, picker: None }));
        cx.notify();
    }

    fn new_image_state(&mut self) -> Option<&mut NewImage> {
        match &mut self.modal {
            Some(Modal::NewImage(n)) => Some(n),
            _ => None,
        }
    }

    /// OK: a new image of that size, transparent or filled with the color, replacing the current one.
    pub(crate) fn create_new_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_new_image_picker(cx);
        let Some(Modal::NewImage(n)) = self.modal.take() else { return };
        let w = parse_size(&n.width.read(cx).value()).unwrap_or(800);
        let h = parse_size(&n.height.read(cx).value()).unwrap_or(600);
        let fill = if n.transparent { Rgba8::TRANSPARENT } else { n.color };
        let image = image::RgbaImage::from_pixel(w, h, image::Rgba(fill.to_array()));
        self.load(image, None, window, cx);
        // "New image created." and the size (`ShowNewImageNotification`).
        self.notify_size(sharex_icons::app::FILE_ADD, tr(s::MainViewModel_NewImageCreated), cx);
        window.focus(&self.focus, cx);
    }

    /// File > Open recent: opens the file, or drops it from the list when it is gone (`OnLoadRecentFileRequested`).
    pub(crate) fn open_recent(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !path.exists() {
            let text = path.to_string_lossy().into_owned();
            self.editor.options.recent_image_files.retain(|p| *p != text);
            self.notify(None, &tr(s::EditorView_FileNoLongerExistsFormat).replace("{0}", &text), cx);
            return;
        }
        self.open_file(path, window, cx);
    }

    /// Opens the image file `path`, decoded off the UI thread. The start screen closes once it is read; a file that
    /// can't be read is told about there, or in a notification.
    pub(crate) fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let decoded = {
            let path = path.clone();
            sharex_ui::large_stack::spawn_fallible("editor-open-image", move || sharex_imaging::load_image(&path))
        };
        cx.spawn_in(window, async move |this, cx| {
            let decoded = decoded.await;
            let _ = this.update_in(cx, |v, window, cx| match decoded {
                Ok(image) => {
                    if v.start_screen_open() {
                        v.modal = None;
                    }
                    v.load(image, Some(path.clone()), window, cx);
                    v.notify_opened(&path, cx);
                }
                Err(e) => {
                    log::warn!("cannot open {}: {e:#}", path.display());
                    let text = tr(s::EditorView_FailedToLoadImageFileFormat).replace("{0}", &path.display().to_string());
                    if v.start_screen_open() {
                        v.start_status(text, cx);
                    } else {
                        v.notify(None, &text, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Records an opened file in the recent files.
    pub(crate) fn remember_recent(&mut self, path: &Path) {
        add_recent_file(&mut self.editor.options, &path.to_string_lossy());
    }

    /// Closes the color picker. Returns whether it was open.
    pub(crate) fn close_new_image_picker(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((picker, _)) = self.new_image_state().and_then(|n| n.picker.take()) else { return false };
        sharex_ui::color_picker::remember_picked(&picker, cx);
        cx.notify();
        true
    }

    fn toggle_new_image_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_new_image_picker(cx) {
            return;
        }
        let Some(n) = self.new_image_state() else { return };
        let color = n.color;
        let picker = cx.new(|cx| ColorPicker::new(color, window, cx));
        let sub = cx.subscribe_in(&picker, window, |this: &mut EditorView, _, e: &ColorPickerEvent, _, cx| {
            if let ColorPickerEvent::Changed(c) = *e {
                if let Some(n) = this.new_image_state() {
                    n.color = c;
                    n.transparent = false;
                }
                cx.notify();
            }
        });
        if let Some(n) = self.new_image_state() {
            n.picker = Some((picker, sub));
        }
        cx.notify();
    }

    /// `NewImageDialogView`: 340px; width and height (1 to 10000 pixels), the background (transparent or a solid
    /// color), OK and Cancel.
    pub(crate) fn new_image_dialog(&self, p: &Palette, viewport: gpui::Size<gpui::Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(Modal::NewImage(n)) = &self.modal else { return None };
        let hover = hsla(p.control_background_hover);
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(40.0))
                .px(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .border_1()
                .border_color(hsla(p.border))
                .bg(hsla(p.control_background))
                .hover(move |s| s.bg(hover))
                .cursor_pointer()
                .child(label)
        };
        let size_row = |label: sharex_l10n::Key, state: &Entity<InputState>| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().w(px(60.0)).child(tr(label)))
                .child(sharex_ui::form::text_box_frame(true, p).flex_1().h(px(32.0)).child(sharex_ui::text_menu::input(Input::new(state).appearance(false).px_0(), state)))
                .child(div().text_color(hsla(p.text_secondary)).child(tr(s::NewImageDialogView_Pixels)))
        };
        let radio = |id: &'static str, on: bool, label: sharex_l10n::Key| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .child(
                    div()
                        .size(px(20.0))
                        .rounded_full()
                        .border_1()
                        .border_color(hsla(if on { p.accent_start } else { p.text_secondary }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(on, |d| d.bg(hsla(p.accent_start)).child(div().size(px(8.0)).rounded_full().bg(hsla(p.accent_foreground)))),
                )
                .child(tr(label))
        };
        let transparent = n.transparent;
        let mut color_button = div().relative().child(
            sharex_ui::controls::DropdownButton::new("new-image-color", div().mr(px(6.0)).child(sharex_ui::controls::color_swatch(n.color, 24.0, 4.0, false, p)))
                .height(40.0)
                .min_width(72.0)
                .open(n.picker.is_some())
                .on_click(cx.listener(|this, _, window, cx| this.toggle_new_image_picker(window, cx))),
        );
        if transparent {
            color_button = color_button.opacity(0.5);
        }
        if let Some((picker, _)) = &n.picker {
            // A press outside only closes the picker; the layer under it takes the press.
            let close = cx.entity().downgrade();
            color_button = color_button.child(sharex_ui::dismiss::window_layer("new-image-color-dismiss", sharex_ui::dismiss::Kind::Popup, 2, viewport, move |_, cx| {
                let _ = close.update(cx, |this, cx| this.close_new_image_picker(cx));
            }));
            let content = div().id("new-image-color-popup").occlude().bg(hsla(p.control_background)).border_1().border_color(hsla(p.border)).rounded(px(4.0)).p(px(8.0)).child(picker.clone());
            color_button = color_button.child(Hanging::below(40.0, Align::Left).place(content, |placed| popup(placed).with_priority(2)));
        }
        let dialog = div()
            .id("new-image")
            .w(px(340.0))
            .bg(hsla(p.background_panel))
            .border_1()
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            // No shadow: `NewImageDialogView` declares `BoxShadow="0 4 10 0 #40000000"`, but none shows around it in the modal host (measured on Windows, #1751).
            .flex()
            .flex_col()
            .child(div().bg(hsla(p.background_toolbar)).border_b_1().border_color(hsla(p.border)).px(px(14.0)).py(px(8.0)).text_size(px(15.0)).child(tr(s::NewImageDialogView_Title)))
            .child(
                div()
                    .m(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(div().flex().flex_col().gap(px(8.0)).child(size_row(s::NewImageDialogView_Width, &n.width)).child(size_row(s::NewImageDialogView_Height, &n.height)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(tr(s::NewImageDialogView_Background))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(16.0))
                                    .child(radio("new-image-transparent", transparent, s::NewImageDialogView_Transparent).on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(n) = this.new_image_state() {
                                            n.transparent = true;
                                        }
                                        cx.notify();
                                    })))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(radio("new-image-solid", !transparent, s::NewImageDialogView_SolidColor).on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(n) = this.new_image_state() {
                                                    n.transparent = false;
                                                }
                                                cx.notify();
                                            })))
                                            .child(color_button),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .bg(hsla(p.background_toolbar))
                    .border_t_1()
                    .border_color(hsla(p.border))
                    .p(px(10.0))
                    .flex()
                    .justify_end()
                    .gap(px(5.0))
                    .child(button("new-image-ok", tr(s::NewImageDialogView_OK)).on_click(cx.listener(|this, _, window, cx| this.create_new_image(window, cx))))
                    .child(button("new-image-cancel", tr(s::NewImageDialogView_Cancel)).on_click(cx.listener(|this, _, _, cx| {
                        this.modal = None;
                        cx.notify();
                    }))),
            );
        let view = cx.entity();
        Some(
            sharex_ui::dialog::modal(dialog, p, move |_, cx| {
                view.update(cx, |v, cx| {
                    v.modal = None;
                    cx.notify();
                })
            })
            .into_any_element(),
        )
    }
}

/// The task actions the editor hands to its host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostAction {
    Pin,
    Print,
    Upload,
}

impl EditorView {
    /// Hands the edited image to a host service (`PinToScreen`, `Print`, `Upload`): nothing without one, as the
    /// disabled buttons. Then the action's notification (`ShowTaskActionNotification`) and, with Auto close editor on
    /// task, the editor closes (`CloseAfterTaskActionIfEnabled`).
    pub(crate) fn hand_to_host(&mut self, action: HostAction, window: &mut Window, cx: &mut Context<Self>) {
        let services = &self.config.services;
        let (service, icon, message) = match action {
            HostAction::Pin => (services.pin.clone(), sharex_icons::app::PIN, tr(s::MainViewModel_ImagePinnedToScreen)),
            HostAction::Print => (services.print.clone(), sharex_icons::app::PRINTER, tr(s::MainViewModel_ImagePrinted)),
            HostAction::Upload => (services.upload.clone(), sharex_icons::app::CLOUD_UPLOAD, tr(s::MainViewModel_ImageIsUploading)),
        };
        let Some(service) = service else { return };
        service(self.exported(), cx);
        self.task_action_notification(icon, message, cx);
        self.close_after_task_action(window, cx);
    }

    /// `ShowTaskActionNotification`: none when the editor closes after the action.
    pub(crate) fn task_action_notification(&mut self, icon: &'static str, message: &str, cx: &mut Context<Self>) {
        if !self.editor.options.auto_close_editor_on_task {
            self.notify(Some(icon), message, cx);
        }
    }

    /// `CloseAfterTaskActionIfEnabled`: with Auto close editor on task the editor closes after a task action (copy,
    /// save, save as, pin, print, upload), without asking about changes; a task editor's task is cancelled
    /// (`TaskResult = Cancel`).
    pub(crate) fn close_after_task_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.options.auto_close_editor_on_task {
            self.close_now(window, cx);
        }
    }

    /// New from screenshot (`OnNewFromScreenshotRequested`): the editor leaves the screen for 250 ms, the host captures
    /// (a region or the full screen), and the editor comes back with the screenshot as its image. A cancelled capture
    /// keeps the current image.
    pub(crate) fn new_from_screenshot(&mut self, region: bool, window: &mut Window, cx: &mut Context<Self>) {
        let services = &self.config.services;
        let Some(capture) = (if region { services.capture_region.clone() } else { services.capture_fullscreen.clone() }) else { return };
        if self.capturing {
            return;
        }
        self.capturing = true;
        self.popup = None;
        let handle = window.window_handle();
        let view = cx.entity().downgrade();
        window.minimize_window();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            cx.update(|cx| {
                capture(
                    Box::new(move |image, cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            window.activate_window();
                            let _ = view.update(cx, |v, cx| {
                                v.capturing = false;
                                if let Some(image) = image {
                                    v.modal = None;
                                    v.load(image, None, window, cx);
                                }
                                cx.notify();
                            });
                        });
                    }),
                    cx,
                )
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The New image dialog closed with Escape while its width box had the focus: the editor's shortcuts still work.
    #[gpui::test]
    fn the_editor_takes_the_keys_back_from_a_closed_dialog(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui::component::init(cx);
            sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
        });
        let (view, cx) = cx.add_window_view(|_, cx| EditorView::new(image::RgbaImage::new(40, 30), EditorOptions::default(), Default::default(), cx));
        cx.update(|window, cx| crate::take_focus(&view, window, cx));
        cx.run_until_parked();
        view.update_in(cx, |v, window, cx| {
            v.open_new_image_dialog(window, cx);
            let width = v.new_image_state().map(|n| n.width.clone()).expect("the dialog is open");
            width.update(cx, |s, cx| s.focus(window, cx));
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.modal.is_none() && !v.toolbars_hidden));
        cx.simulate_keystrokes("ctrl-h");
        assert!(view.read_with(cx, |v, _| v.toolbars_hidden));
    }

    #[test]
    fn recent_files_go_first_without_duplicates() {
        let mut o = EditorOptions { max_recent_image_files: 3, ..Default::default() };
        for p in ["a", "b", "c", "b", "d"] {
            add_recent_file(&mut o, p);
        }
        assert_eq!(o.recent_image_files, vec!["d", "b", "c"]);
        add_recent_file(&mut o, "");
        assert_eq!(o.recent_image_files.len(), 3);
        // A hand-edited negative maximum keeps no files.
        o.max_recent_image_files = -1;
        add_recent_file(&mut o, "e");
        assert!(o.recent_image_files.is_empty());
    }

    #[test]
    fn sizes_are_whole_pixels_in_range() {
        assert_eq!(parse_size(" 1920 "), Some(1920));
        assert_eq!(parse_size("0"), Some(1));
        assert_eq!(parse_size("99999"), Some(10000));
        assert_eq!(parse_size("12.6"), Some(13));
        assert_eq!(parse_size("abc"), None);
    }
}
