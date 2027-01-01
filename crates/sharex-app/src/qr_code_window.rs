//! The QR code window (`ShareX.Tools/Tools/QRCode/QRCodeWindow.axaml`, `QRCodeViewModel`, `TaskHelpers.ShowQRCodeWindow`):
//! text encoded as a QR code that follows the window's size, scanned from the screen, a region or an image file, and
//! copied, saved or uploaded. Generating and scanning are `sharex_tools::qr_code`, off the UI thread.

use sharex_ui::fonts::TextFont as _;
use crate::state::AppState;
use gpui::component::input::{InputEvent, Textarea, TextareaState};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, Context, Corners, Entity, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render, RenderImage, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window,
};
use image::RgbaImage;
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::qr_code as qr;
use sharex_ui::escape::{self, Escape};
use sharex_ui::{fields, hsla, icon, Theme};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use sharex_ui::form::SpinKeys as _;
use sharex_ui::text_undo::SetText as _;

/// What the window starts with (`QRCodeWindowOptions`).
#[derive(Clone, Debug, Default)]
pub enum Start {
    #[default]
    Empty,
    Text(String),
    ImageFile(PathBuf),
    /// A captured image that has no file.
    Image(Arc<RgbaImage>),
    ScanScreen,
    ScanRegion,
}

/// `TaskHelpers.OpenQRCode`: the clipboard's text when it fits a QR code. Another program owns the clipboard and may
/// never hand it over, so the UI thread doesn't wait for it.
pub fn open(cx: &mut App) {
    cx.spawn(async move |cx| {
        let text = crate::upload_dialogs::clipboard_text().await.filter(|t| qr::check_content(t));
        cx.update(|cx| show(text.map_or(Start::Empty, Start::Text), cx));
    })
    .detach();
}

pub fn show(start: Start, cx: &mut App) {
    // Width 940, Height 610, MinWidth 760, MinHeight 520, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(940.0), px(610.0)), cx);
    let title = SharedString::from(tr(t::QRCodeWindow_ShareX_QR_Code));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(760.0), px(520.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| QrCodeWindow::new(start, window, cx))
    });
    sharex_ui::open_detached(opened, "QR code window", cx);
}

/// `QRCodeScanMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scan {
    Screen,
    Region,
}

pub struct QrCodeWindow {
    text: Entity<TextareaState>,
    size_box: Entity<gpui::component::input::InputState>,
    /// `QRCodeSize`: 0 follows the preview's size.
    size: u32,
    /// `_availableSize`, from the preview's bounds.
    available: Rc<Cell<u32>>,
    preview: Option<(Arc<RenderImage>, Arc<RgbaImage>)>,
    generation: u64,
    scanning: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl QrCodeWindow {
    fn new(start: Start, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial = if let Start::Text(t) = &start { t.clone() } else { String::new() };
        let text = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).default_value(initial)));
        // `TextBoxLinkHighlighter` over the content box: its URLs underlined in `ShareX.Brush.Link`.
        sharex_ui::text_links::underline(&text, cx);
        let size_box = cx.new(|cx| gpui::component::input::InputState::new(window, cx).default_value("0"));
        sharex_ui::text_undo::number_box(&size_box, cx);
        let subs = vec![
            // `OnTextChanged`.
            cx.subscribe(&text, |this: &mut Self, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.regenerate(cx);
                }
            }),
            // `OnQRCodeSizeChanged`.
            cx.subscribe_in(&size_box, window, |this: &mut Self, state, e: &InputEvent, window, cx| match e {
                InputEvent::Change => {
                    if let Ok(v) = state.read(cx).value().trim().parse::<u32>() {
                        this.size = v.min(2048);
                        this.regenerate(cx);
                    }
                }
                // The size in use, as `NumericUpDown` shows it when it commits.
                InputEvent::PressEnter { .. } | InputEvent::Blur => state.set_text_if_changed(this.size.to_string(), window, cx),
                _ => {}
            }),
        ];
        let mut this = Self { text, size_box, size: 0, available: Rc::new(Cell::new(400)), preview: None, generation: 0, scanning: false, focus: sharex_ui::focus::initial_focus(window, cx), _subs: subs };
        // `InitializeAsync`.
        this.regenerate(cx);
        match start {
            Start::ImageFile(path) => this.scan_file(path, window, cx),
            Start::Image(image) => this.scan_image(move || Ok(image), window, cx),
            Start::ScanScreen => this.scan_capture(Scan::Screen, window, cx),
            Start::ScanRegion => this.scan_capture(Scan::Region, window, cx),
            Start::Empty | Start::Text(_) => {}
        }
        this
    }

    fn content(&self, cx: &App) -> String {
        self.text.read(cx).value().to_string()
    }

    /// `EffectiveSize`.
    fn effective_size(&self) -> u32 {
        (if self.size > 0 { self.size } else { self.available.get() }).max(64)
    }

    /// `RegenerateAsync`: the latest request wins.
    fn regenerate(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let text = self.content(cx);
        if !qr::check_content(&text) {
            self.preview = None;
            cx.notify();
            return;
        }
        let size = self.effective_size();
        let work = sharex_ui::large_stack::spawn_opt("qr-generate", move || qr::generate(&text, size));
        cx.spawn(async move |this, cx| {
            let image = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.preview = image.map(|i| {
                    let i = Arc::new(i);
                    (sharex_ui::to_render_image((*i).clone()), i)
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// `ApplyScanResultsAsync`: the texts found, a blank line between them.
    fn apply_scan(&mut self, results: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let text = results.join("\r\n\r\n");
        self.text.set_text(text, window, cx);
        self.scanning = false;
        self.regenerate(cx);
        // After every scan, found or not (`PlayNotificationSoundAsync(ActionCompleted)`).
        crate::sound::play_default(sharex_core::NotificationSound::ActionCompleted, cx);
    }

    /// `ScanCaptureAsync`: the window hides for the capture (`Task.Delay(250)`), then comes back.
    fn scan_capture(&mut self, mode: Scan, window: &mut Window, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        crate::platform::set_window_visible(window, false, cx);
        let handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            cx.update(|cx| {
                // The decode, which tries hard and inverted over the whole desktop, runs off the UI thread; the window
                // comes back with what it found. The capture runs where every capture does.
                let scan = move |image: Option<RgbaImage>, cx: &mut App| {
                    let work = sharex_ui::large_stack::spawn("qr-scan", move || image.map(|i| qr::scan(&i)).unwrap_or_default());
                    cx.spawn(async move |cx| {
                        let results = work.await.unwrap_or_else(|e| {
                            log::error!("{e}");
                            Vec::new()
                        });
                        cx.update(|cx| {
                            let _ = handle.update(cx, |_, window, cx| {
                                crate::platform::set_window_visible(window, true, cx);
                                window.activate_window();
                                let _ = this.update(cx, |this, cx| this.apply_scan(results, window, cx));
                            });
                        });
                    })
                    .detach();
                };
                match mode {
                    Scan::Screen => {
                        crate::screen_grab::grab(cx, sharex_capture::capture_all, move |screenshot, cx| {
                            let image = screenshot.map(|s| s.image).map_err(|e| {
                                let task = AppState::get(cx).default_task_settings();
                                crate::jobs::capture_failed(&e, &task, cx);
                            });
                            scan(image.ok(), cx);
                        });
                    }
                    Scan::Region => {
                        let task = AppState::get(cx).default_task_settings();
                        crate::jobs::capture_region_image(&task, Box::new(scan), cx);
                    }
                }
            });
        })
        .detach();
    }

    fn scan_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.scan_image(move || sharex_imaging::load_image(&path).map(Arc::new), window, cx);
    }

    /// Scans the image `load` gives, which it does off the UI thread too.
    fn scan_image(&mut self, load: impl FnOnce() -> anyhow::Result<Arc<RgbaImage>> + Send + 'static, window: &mut Window, cx: &mut Context<Self>) {
        self.scanning = true;
        let work = sharex_ui::large_stack::spawn_fallible("qr-scan", move || anyhow::Ok(qr::scan(&*load()?)));
        cx.spawn_in(window, async move |this, cx| {
            let results = work.await;
            let _ = this.update_in(cx, |this, window, cx| match results {
                Ok(results) => this.apply_scan(results, window, cx),
                Err(e) => {
                    log::error!("scanning an image file for QR codes failed: {e:#}");
                    this.scanning = false;
                    let text = tr(sharex_l10n::image_editor::EditorView_FailedToLoadImageFileFormat).replace("{0}", &format!("{e:#}"));
                    crate::message_box::show(crate::message_box::MessageBox::error(text), Some(window), |_, _, _| {}, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// `ScanImageFileAsync`.
    fn pick_and_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_path(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types()).title(tr(t::QRCodeWindow_Select_image_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = receiver.await {
                let _ = this.update_in(cx, |this, window, cx| this.scan_file(path, window, cx));
            }
        })
        .detach();
    }

    fn current_image(&self, cx: &App) -> Option<RgbaImage> {
        let text = self.content(cx);
        qr::generate(&text, self.effective_size())
    }

    /// `CopyQRCodeImage`.
    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.current_image(cx)
            && let Err(e) = sharex_core::clipboard::copy_image(&image)
        {
            log::error!("copying the QR code failed: {e:#}");
        }
    }

    /// `UploadQRCodeImage`: the image task with the default task settings.
    fn upload(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.current_image(cx) {
            let task = AppState::get(cx).default_task_settings();
            crate::upload_jobs::process_image_upload(image, task, cx);
        }
    }

    /// `SaveAsync`: PNG, JPEG, BMP or SVG by the chosen name's extension, suggested from the text.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.content(cx);
        if !qr::check_content(&text) {
            return;
        }
        let size = self.effective_size();
        let dir = AppState::get(cx).screenshots_folder();
        let types = [
            sharex_ui::save_dialog::FileType::new(tr(t::QRCodeWindow_PNG_image), &["png"]),
            sharex_ui::save_dialog::FileType::new(tr(t::QRCodeWindow_JPEG_image), &["jpg", "jpeg"]),
            sharex_ui::save_dialog::FileType::new(tr(t::QRCodeWindow_Bitmap_image), &["bmp"]),
            sharex_ui::save_dialog::FileType::new(tr(t::QRCodeWindow_SVG_image), &["svg"]),
        ];
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&dir, Some(&suggested_file_name(&text)), &types, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else { return };
            let work = sharex_ui::large_stack::spawn_fallible("qr-save", move || save_qr(&text, size, &path));
            if let Err(e) = work.await {
                log::error!("saving the QR code failed: {e:#}");
                let text = tr(sharex_l10n::image_editor::EditorView_FailedToSaveImageFileFormat).replace("{0}", &format!("{e:#}"));
                let _ = this.update_in(cx, |_, window, cx| crate::message_box::show(crate::message_box::MessageBox::error(text), Some(window), |_, _, _| {}, cx));
            }
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn action_button(&self, id: &'static str, key: &'static str, label: &'static str, enabled: bool, p: &Palette, f: fn(&mut Self, &mut Window, &mut Context<Self>), cx: &mut Context<Self>) -> impl IntoElement {
        // A `Button` holding an `IconPresenter` and a `TextBlock`: the icon is the button's 13px font size, not 16, which
        // made each button 3px wider than the reference's (#1087).
        fields::toolbar_button(id, key, label, false, enabled, p).when(enabled, |d| d.on_click(cx.listener(move |this, _, window, cx| f(this, window, cx))))
    }
}

impl QrCodeWindow {
    /// `NumericUpDown Minimum="0" Maximum="2048" Increment="64"` in its 120px column: the box and two 34px spinners.
    fn size_spinner(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let step = |up: bool| {
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window, cx| {
                let next = if up { (this.size + 64).min(2048) } else { this.size.saturating_sub(64) };
                this.size_box.set_text(next.to_string(), window, cx);
                this.size = next;
                this.regenerate(cx);
            })
        };
        let can = |up: bool| if up { self.size < 2048 } else { self.size > 0 };
        let spin = |up: bool| {
            // At its limit the `RepeatButton` is disabled: Fluent's base colour at 0x33 over the box and a
            // `RepeatButtonForegroundDisabled` chevron, no pointer-over look and no press.
            let id = if up { "qr-size-up" } else { "qr-size-down" };
            sharex_ui::form::spin_button(id, up, can(up), p, step(up))
        };
        fields::text_box_for(&gpui::Focusable::focus_handle(&self.size_box, cx), true, p)
            .w(px(120.0))
            .h(px(40.0))
            .pr(px(0.0))
            .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&self.size_box), tr(t::QRCodeWindow_QR_code_size)).text_center(), &self.size_box)))
            .spin_keys(&self.size_box, can(true).then(|| step(true)), can(false).then(|| step(false)))
            .child(sharex_ui::text_menu::keeps_press(div().h_full().flex()).child(spin(true)).child(spin(false)))
    }
}

/// `GetSuggestedFileName`: the first 80 characters, file name characters only, as a PNG.
pub(crate) fn suggested_file_name(text: &str) -> String {
    let invalid = |c: char| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
    let name: String = text.chars().take(80).map(|c| if invalid(c) { '_' } else { c }).collect::<String>().trim().to_string();
    if name.is_empty() { "qr-code.png".into() } else { format!("{name}.png") }
}

/// `SaveQRCodeAsync`: an SVG of the modules for `.svg`, else the image in the extension's format.
pub(crate) fn save_qr(text: &str, size: u32, path: &std::path::Path) -> anyhow::Result<()> {
    let image = qr::generate(text, size).ok_or_else(|| anyhow::anyhow!("the text can't be encoded"))?;
    let is_svg = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if is_svg {
        std::fs::write(path, svg(&image))?;
    } else {
        sharex_tools::image_converter::save_image(&image, path)?;
    }
    Ok(())
}

/// The QR code as SVG: a white square and one black rectangle per run of dark pixels in a row.
fn svg(image: &RgbaImage) -> String {
    let (w, h) = image.dimensions();
    let mut out = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" version=\"1.1\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\"><rect width=\"{w}\" height=\"{h}\" fill=\"#FFFFFF\"/>");
    for y in 0..h {
        let mut x = 0;
        while x < w {
            if image.get_pixel(x, y).0[0] == 0 {
                let start = x;
                while x < w && image.get_pixel(x, y).0[0] == 0 {
                    x += 1;
                }
                out.push_str(&format!("<rect x=\"{start}\" y=\"{y}\" width=\"{}\" height=\"1\" fill=\"#000000\"/>", x - start));
            } else {
                x += 1;
            }
        }
    }
    out.push_str("</svg>");
    out
}

/// `Border.tool-panel` with `Padding="16"`.
fn tool_panel(p: &Palette) -> gpui::Div {
    crate::tool_style::panel(p).p(px(16.0))
}

/// `OnKeyDown`: a plain Escape that no control used (86dbdb889) closes the window. The window shows nothing over its
/// content, and a menu or a dialog with the keyboard (`blocked`) keeps the key; the text boxes let it through unless
/// they use it themselves.
fn route_key(key: &str, modified: bool, blocked: bool) -> Escape {
    if modified { Escape::Ignore } else { escape::route(key, blocked, false, false) }
}

impl QrCodeWindow {
    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if window.default_prevented() {
            return;
        }
        if route_key(&e.keystroke.key, e.keystroke.modifiers.modified(), escape::blocked(window, cx)) == Escape::CloseWindow {
            escape::close_window(window, cx, |_, _| true);
            cx.stop_propagation();
        }
    }
}

impl Render for QrCodeWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let has_code = self.preview.is_some();
        let idle = !self.scanning;
        let scans = div()
            .flex()
            .gap(px(8.0))
            .child(self.action_button("qr-scan-screen", i::QR_SCAN, tr(t::QRCodeWindow_Scan_screen), idle, &p, |this, w, cx| this.scan_capture(Scan::Screen, w, cx), cx))
            .child(self.action_button("qr-scan-region", i::SCAN_LINE, tr(t::QRCodeWindow_Scan_region), idle, &p, |this, w, cx| this.scan_capture(Scan::Region, w, cx), cx))
            .child(self.action_button("qr-scan-image", i::FILE_SEARCH, tr(t::QRCodeWindow_Scan_image), idle, &p, |this, w, cx| this.pick_and_scan(w, cx), cx));
        let text_box = fields::text_box_for(&gpui::Focusable::focus_handle(&self.text, cx), true, &p)
            .flex_1()
            .min_h_0()
            .items_start()
            // `Padding="8,6"`, less the extra-small text area's editor padding of 4 at the left and right: the text's
            // room, where its lines start and wrap (#1636), in Inter 14 at its own line spacing, as the
            // `TextPresenter` draws it.
            .px(px(8.0 - f32::from(gpui::component::Size::XSmall.input_px())))
            .py(px(6.0))
            .relative()
            .child(sharex_ui::text_area::clipped_wrapping(gpui::component::Size::XSmall, &self.text, sharex_ui::text_links::ctrl_click(
                "qr-content-links",
                &self.text,
                sharex_ui::text_menu::textarea(
                    sharex_ui::content_text(gpui::component::Sizable::with_size(Textarea::new(&self.text).appearance(false).aria_label(tr(t::QRCodeWindow_Content)), gpui::component::Size::XSmall).text_size(px(14.0)))
                        .h_full(),
                    &self.text,
                ),
                // `LinkClicked`: `URLHelpers.OpenURL`.
                |url, _, _| sharex_core::shell::open_url(url),
                window,
                cx,
            ), cx))
            .children(fields::textarea_watermark(&self.text, tr(t::QRCodeWindow_Enter_text_or_a_URL_to_encode), 8.0, 4.0, cx));
        let size_row = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().font_weight(FontWeight::NORMAL).child(tr(t::QRCodeWindow_QR_code_size)))
            .child(self.size_spinner(&p, cx))
            .child(div().font_weight(FontWeight::NORMAL).child(tr(t::QRCodeWindow_px)));
        let content = tool_panel(&p)
            .w(px(430.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().text_size(px(15.0)).text_color(hsla(p.text)).child(tr(t::QRCodeWindow_Content)))
            .child(text_box)
            .child(size_row);
        let available = self.available.clone();
        let entity = cx.entity().downgrade();
        // `UpdateAvailableSize`: the preview host's bounds less 48, at least 64 (this sees it without its 1px border).
        let measure = canvas(
            move |bounds: Bounds<Pixels>, _, cx| {
                let size = (f32::from(bounds.size.width).min(f32::from(bounds.size.height)) + 2.0 - 48.0).floor().max(64.0) as u32;
                if available.get() != size {
                    available.set(size);
                    cx.defer(move |cx| {
                        let _ = entity.update(cx, |this, cx| {
                            if this.size == 0 {
                                this.regenerate(cx);
                            }
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let body = match &self.preview {
            Some((image, source)) => {
                let image = image.clone();
                let (iw, ih) = source.dimensions();
                div().size_full().flex().items_center().justify_center().child(
                    div().bg(hsla(Rgba8::WHITE)).rounded(px(2.0)).p(px(8.0)).size_full().child(
                        canvas(
                            |_, _, _| {},
                            move |bounds: Bounds<Pixels>, _, window, _| {
                                let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                                let scale = (bw / iw as f32).min(bh / ih as f32);
                                let (w, h) = (iw as f32 * scale, ih as f32 * scale);
                                let r = Bounds::new(point(bounds.origin.x + px((bw - w) / 2.0), bounds.origin.y + px((bh - h) / 2.0)), size(px(w), px(h)));
                                let _ = window.paint_image(r, r, Corners::default(), image, 0, false);
                            },
                        )
                        .size_full(),
                    ),
                )
            }
            None => div().size_full().flex().flex_col().items_center().justify_center().gap(px(8.0)).child(icon(i::QR_CODE, 48.0, p.text_secondary)).child(
                div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(t::QRCodeWindow_Enter_content_to_generate_a_QR_code)),
            ),
        };
        let preview = tool_panel(&p)
            .id("qr-preview")
            .flex_1()
            .min_w_0()
            .relative()
            .overflow_hidden()
            .child(measure)
            .child(body)
            // `OnPreviewPointerPressed`: the QR code in the image viewer.
            .when_some(self.preview.as_ref().map(|(_, s)| s.clone()), |d, source| {
                d.on_mouse_down(MouseButton::Left, move |_, _, cx| crate::image_viewer::show_image(source.clone(), Some(tr(t::QRCodeWindow_Image_viewer_title).to_string()), cx))
            });
        let actions = div()
            .flex()
            .justify_end()
            .gap(px(8.0))
            .child(self.action_button("qr-copy", i::COPY, tr(t::QRCodeWindow_Copy_image), has_code, &p, |this, _, cx| this.copy(cx), cx))
            .child(self.action_button("qr-save", i::SAVE, tr(t::QRCodeWindow_Save), has_code, &p, |this, w, cx| this.save(w, cx), cx))
            .child(self.action_button("qr-upload", i::UPLOAD, tr(t::QRCodeWindow_Upload), has_code, &p, |this, _, cx| this.upload(cx), cx));
        div()
            .id("qr-code-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::on_key_down))
            // Ctrl down or up redraws, so the content box's links show the hand wherever the focus is.
            .on_modifiers_changed(|_, window, _| window.refresh())
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(scans)
            .child(div().flex_1().min_h_0().flex().gap(px(12.0)).child(content).child(preview))
            .child(actions)
            .children(crate::message_box::owner_blocker(window.window_handle(), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_escape_closes_the_window_unless_a_menu_or_dialog_has_it() {
        assert_eq!(route_key("escape", false, false), Escape::CloseWindow);
        // `e.KeyModifiers == KeyModifiers.None`.
        assert_eq!(route_key("escape", true, false), Escape::Ignore);
        assert_eq!(route_key("escape", false, true), Escape::Ignore);
        for key in ["enter", "space", "a", "f4"] {
            assert_eq!(route_key(key, false, false), Escape::Ignore, "{key}");
        }
    }

    #[test]
    fn file_names_come_from_the_text() {
        assert_eq!(suggested_file_name("https://getsharex.com/a?b"), "https___getsharex.com_a_b.png");
        assert_eq!(suggested_file_name("   "), "qr-code.png");
        assert_eq!(suggested_file_name(&"x".repeat(100)).len(), 84);
    }

    #[test]
    fn svg_has_a_rect_per_dark_run() {
        let image = qr::generate("hi", 64).unwrap();
        let s = svg(&image);
        assert!(s.starts_with("<svg") && s.ends_with("</svg>"));
        assert!(s.matches("fill=\"#000000\"").count() > 10);
    }
}
