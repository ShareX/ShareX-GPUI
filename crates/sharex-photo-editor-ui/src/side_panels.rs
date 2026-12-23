//! The Channels, Paths, Navigator and Info panels (`UI/Panels/ChannelsPanel.cs`, `PathsPanel.cs`,
//! `NavigatorPanel.cs`, `InfoPanel.cs`).

use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use crate::controls;
use crate::panel_commands;
use crate::thumbnails::{fit_in_box, to_image};
use crate::window::PhotoEditorWindow;
use gpui::prelude::FluentBuilder;
use gpui::{
    canvas, div, img, px, AnyElement, Bounds, Context, ImageSource, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ObjectFit, ParentElement, Pixels, RenderImage, StatefulInteractiveElement, Styled, StyledImage, Window,
};
use sharex_icons::photo_editor as icons;
use sharex_l10n::{photo_editor as s, tr, Key};
use sharex_photo_editor::commands::CommandOutcome;
use sharex_photo_editor::document::{ActivePath, PhotoDocument};
use sharex_photo_editor::imaging::{color_math, image_ops};
use sharex_photo_editor::items::ChannelView;
use sharex_photo_editor::resample::ResampleMethod;
use sharex_photo_editor::tools::dotnet_fixed;
use sharex_photo_editor::transforms;
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Rgba8;
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_ui::{hsla, icon};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use tiny_skia::Pixmap;

/// A selected row.
const ROW_SELECTED: Rgba8 = Rgba8::rgb(0x4B4B4B);
/// The rows' and the eye column's separators.
const ROW_LINE: Rgba8 = Rgba8::rgb(0x242424);
/// A thumbnail's frame.
const THUMB_FRAME: Rgba8 = Rgba8::rgb(0x1A1A1A);
/// The Info panel's dividers.
const DIVIDER: Rgba8 = Rgba8::rgb(0x474747);
/// The navigator's view rectangle (`Brushes.Red`).
const RED: Rgba8 = Rgba8::rgb(0xFF0000);

/// The colour channels the Channels panel lists, with the commands that show them.
const COLOR_CHANNELS: [(ChannelView, &str); 4] = [
    (ChannelView::Composite, "view.channel.rgb"),
    (ChannelView::Red, "view.channel.red"),
    (ChannelView::Green, "view.channel.green"),
    (ChannelView::Blue, "view.channel.blue"),
];

/// The gesture that shows a colour channel, as the View menu shows it. C# always writes the default ones, also once the
/// user has changed them.
fn channel_gesture(command: &str, shortcuts: &std::collections::BTreeMap<String, String>) -> String {
    use crate::commands;
    commands::get(command).and_then(|c| commands::gesture_of(c, shortcuts)).and_then(commands::first).map(|g| commands::display(&g)).unwrap_or_default()
}

/// `ChannelThumbnail`: the composite opaque (its premultiplied colours on black), or one colour channel in grey.
pub fn channel_thumbnail(source: &Pixmap, view: ChannelView) -> Pixmap {
    let mut out = source.clone();
    for px in out.data_mut().chunks_exact_mut(4) {
        let v = match view {
            ChannelView::Composite => {
                px[3] = 0xFF;
                continue;
            }
            ChannelView::Red => px[0],
            ChannelView::Green => px[1],
            ChannelView::Blue => px[2],
        };
        px.copy_from_slice(&[v, v, v, 0xFF]);
    }
    out
}

/// The composite scaled down to fit `max_w` by `max_h` (`ImageOps.Resize`, bilinear), as the Channels panel (30 by 30)
/// and the Navigator (240 by 170) make it.
pub fn small_composite(composite: &Pixmap, max_w: f32, max_h: f32) -> Pixmap {
    let (w, h) = (composite.width() as f32, composite.height() as f32);
    let (tw, th) = if max_w == max_h {
        // The Channels panel's `30f * W / Max(W, H)`, which keeps the long side whole where `W * (30 / W)` can fall a
        // hair short of it.
        let long = w.max(h);
        (((max_w * w / long) as i32).max(1), ((max_w * h / long) as i32).max(1))
    } else {
        // The Navigator's `W * Min(240 / W, 170 / H)`.
        let scale = (max_w / w).min(max_h / h);
        (((w * scale) as i32).max(1), ((h * scale) as i32).max(1))
    };
    transforms::resize_image_pixels(composite, tw, th, ResampleMethod::Bilinear)
}

/// The Channels panel's channel label for a colour channel.
fn channel_name(view: ChannelView) -> String {
    match view {
        ChannelView::Composite => "RGB".to_string(),
        ChannelView::Red => tr(s::EditorCommands_Red).to_string(),
        ChannelView::Green => tr(s::EditorCommands_Green).to_string(),
        ChannelView::Blue => tr(s::EditorCommands_Blue).to_string(),
    }
}

/// The thumbnails of the Channels and Navigator panels for one document, made again after a recorded change (the
/// reference's panels refresh on `Commit`), with the images they replace for the GPU atlas to drop.
#[derive(Default)]
pub struct PanelThumbs {
    key: Option<(u64, u64, i32, i32)>,
    channels: Vec<Arc<RenderImage>>,
    navigator: Option<(Arc<RenderImage>, (u32, u32))>,
    stale: Vec<Arc<RenderImage>>,
}

impl PanelThumbs {
    fn refresh(&mut self, doc: &PhotoDocument, composite: Option<&Pixmap>) {
        let key = (doc.history().revision(), doc.state_generation(), doc.width(), doc.height());
        if self.key == Some(key) && (composite.is_none() || !self.channels.is_empty()) {
            return;
        }
        let Some(composite) = composite else { return };
        self.key = Some(key);
        self.stale.append(&mut self.channels);
        self.stale.extend(self.navigator.take().map(|n| n.0));
        let small = small_composite(composite, 30.0, 30.0);
        self.channels = COLOR_CHANNELS.iter().map(|(view, _)| to_image(&fit_in_box(&channel_thumbnail(&small, *view), 30))).collect();
        let nav = small_composite(composite, 240.0, 170.0);
        self.navigator = Some((to_image(&nav), (nav.width(), nav.height())));
    }

    /// Every image, for the window to drop when the document closes, and the replaced ones.
    pub fn take_all(&mut self) -> Vec<Arc<RenderImage>> {
        let mut all = std::mem::take(&mut self.stale);
        all.append(&mut self.channels);
        all.extend(self.navigator.take().map(|n| n.0));
        self.key = None;
        all
    }
}

/// What the side panels keep between frames.
#[derive(Default)]
pub(crate) struct SidePanels {
    zoom_slider: controls::SliderState,
    zoom_focus: Option<gpui::FocusHandle>,
    /// The navigator's picture area as drawn, and whether a press there is panning.
    nav_host: Rc<Cell<Bounds<Pixels>>>,
    nav_panning: bool,
    info_scroll: gpui::ScrollHandle,
    channels_scroll: gpui::ScrollHandle,
    paths_scroll: gpui::ScrollHandle,
}

/// An `IconButton` of a panel footer: 28 by 26, a 16px icon, its tip.
pub(crate) fn footer_button(id: impl Into<gpui::ElementId>, key: &'static str, tip: Key) -> gpui::Stateful<gpui::Div> {
    let tip = tr(tip);
    controls::icon_button(id, tip, key, 16.0, (28.0, 26.0), false).tip_styled(tip, crate::window::tooltip_style())
}

impl PhotoEditorWindow {
    /// What a panel command did: a message, or the canvas redrawn after the recorded state.
    fn panel_outcome(&mut self, outcome: Result<CommandOutcome, String>, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            Err(text) => self.show_message(text, window, cx),
            Ok(CommandOutcome::Message(key)) => self.show_message(tr(key).to_string(), window, cx),
            Ok(CommandOutcome::Committed(_)) => {
                if let Some(i) = self.active {
                    self.docs[i].doc.invalidate(None);
                }
            }
            Ok(CommandOutcome::Nothing) => {}
        }
        cx.notify();
    }

    /// Runs a panel command on the active document.
    pub(crate) fn run_panel(&mut self, f: impl FnOnce(&mut PhotoDocument) -> Result<CommandOutcome, String>, window: &mut Window, cx: &mut Context<Self>) {
        // Not while a tool's slow work runs on the document (the busy overlay is modal).
        if self.tools.busy {
            return;
        }
        let Some(i) = self.active else { return };
        let outcome = f(&mut self.docs[i].doc);
        self.panel_outcome(outcome, window, cx);
    }

    /// The panel thumbnails of the active document, made again if a change was recorded since, and the images they
    /// replaced dropped from the GPU atlas.
    fn panel_thumbs(&mut self, window: &mut Window) -> Option<(Vec<Arc<RenderImage>>, Option<(Arc<RenderImage>, (u32, u32))>)> {
        let i = self.active?;
        let entry = &mut self.docs[i];
        let composite = entry.display.composite();
        entry.panel_thumbs.refresh(&entry.doc, composite);
        for image in std::mem::take(&mut entry.panel_thumbs.stale) {
            let _ = window.drop_image(image);
        }
        Some((entry.panel_thumbs.channels.clone(), entry.panel_thumbs.navigator.clone()))
    }

    /// `ChannelsPanel`: the colour channels (eye, thumbnail, name, gesture), Quick Mask while it is on, the alpha
    /// channels (shown or not, selected), and under them Load as Selection, Save Selection, New and Delete Channel.
    pub(crate) fn channels_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let thumbs = self.panel_thumbs(window).map(|t| t.0).unwrap_or_default();
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(doc) = self.active_doc() {
            for (n, (view, command)) in COLOR_CHANNELS.iter().enumerate() {
                let view = *view;
                let gesture = channel_gesture(command, &self.settings.shortcuts);
                let shown = doc.channel_view == view || doc.channel_view == ChannelView::Composite;
                // In composite view every colour channel is active.
                let selected = doc.active_channel.is_none() && shown;
                let thumb = thumbs.get(n).cloned();
                rows.push(
                    div()
                        .id(("pe-channel", n))
                        .relative()
                        .flex_none()
                        .h(px(38.0))
                        .scaled_border_b(1.0)
                        .border_color(hsla(ROW_LINE))
                        .when(selected, |d| d.bg(hsla(ROW_SELECTED)))
                        .pb(px(1.0))
                        .flex()
                        .items_center()
                        .child(div().absolute().left(px(27.0)).top_0().w(px(1.0)).h(px(37.0)).bg(hsla(ROW_LINE)))
                        .child(div().flex_none().w(px(28.0)).h_full().flex().items_center().justify_center().when(shown, |d| d.child(icon(icons::EYE, 16.0, c::TEXT))))
                        .child(
                            div()
                                .flex_none()
                                .ml(px(6.0))
                                .size(px(32.0))
                                .scaled_border(1.0)
                                .border_color(hsla(THUMB_FRAME))
                                .when_some(thumb, |d, image| d.child(img(ImageSource::Render(image)).size(px(30.0)).object_fit(ObjectFit::Contain))),
                        )
                        .child(div().flex_1().min_w_0().ml(px(8.0)).whitespace_nowrap().overflow_hidden().child(channel_name(view)))
                        .child(div().flex_none().mr(px(10.0)).text_color(hsla(c::TEXT_DIM)).child(gesture))
                        .on_any_mouse_down(cx.listener(move |v, _, _, cx| {
                            // `SetChannelView`.
                            if let Some(i) = v.active {
                                let doc = &mut v.docs[i].doc;
                                doc.active_channel = None;
                                doc.channel_view = view;
                                doc.invalidate(None);
                            }
                            v.panels_refreshed(crate::text_editing::Refresh::All);
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            if doc.quick_mask {
                rows.push(div().px(px(6.0)).py(px(4.0)).bg(hsla(ROW_SELECTED)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr(s::ChannelsPanel_QuickMask).to_string()).into_any_element());
            }
            for (n, channel) in doc.channels.iter().enumerate() {
                let active = doc.active_channel == Some(n);
                let visible = channel.visible;
                let check = controls::check_box(("pe-channel-visible", n), "", visible, {
                    let view = cx.entity().downgrade();
                    move |on, _, cx| {
                        let _ = view.update(cx, |v, cx| {
                            if let Some(i) = v.active
                                && let Some(ch) = v.docs[i].doc.channels.get_mut(n)
                            {
                                ch.visible = on;
                                v.docs[i].doc.invalidate(None);
                            }
                            cx.notify();
                        });
                    }
                })
                .tip_styled(tr(s::ChannelsPanel_ShowOverlayTip), crate::window::tooltip_style())
                // The check box takes its own press (`e.Source is CheckBox`).
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation());
                rows.push(
                    div()
                        .id(("pe-alpha", n))
                        .px(px(6.0))
                        .py(px(4.0))
                        .when(active, |d| d.bg(hsla(ROW_SELECTED)))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(check)
                        .child(div().whitespace_nowrap().child(channel.name.clone()))
                        .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, window, cx| v.press_alpha_channel(n, e, window, cx)))
                        .into_any_element(),
                );
            }
        }
        let footer = div()
            .flex_none()
            .m(px(4.0))
            .flex()
            .justify_end()
            .gap(px(2.0))
            .child(footer_button("pe-channels-load", icons::SELECTION, s::ChannelsPanel_LoadAsSelectionTip).on_click(cx.listener(|v, _, window, cx| {
                v.execute_document_command("select.load", window, cx)
            })))
            .child(footer_button("pe-channels-save", icons::MASK, s::ChannelsPanel_SaveSelectionTip).on_click(cx.listener(|v, _, window, cx| {
                v.execute_document_command("select.save", window, cx)
            })))
            .child(footer_button("pe-channels-new", icons::NEW_LAYER, s::ChannelsPanel_NewChannelTip).on_click(cx.listener(|v, _, window, cx| {
                v.run_panel(|d| Ok(panel_commands::new_channel(d)), window, cx)
            })))
            .child(footer_button("pe-channels-delete", icons::TRASH, s::ChannelsPanel_DeleteChannelTip).on_click(cx.listener(|v, _, window, cx| {
                v.run_panel(|d| Ok(panel_commands::delete_channel(d)), window, cx)
            })));
        let scroll = self.side.channels_scroll.clone();
        let list = div()
            .id("pe-channels-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(div().flex().flex_col().children(rows))
            .vertical_scroll_bar(&scroll, cx);
        div().flex_1().min_h_0().flex().flex_col().child(list).child(footer).into_any_element()
    }

    /// A press on an alpha channel's row: a double click renames it (Channel Options), Ctrl loads it as the
    /// selection, otherwise it becomes the active channel (shown), or stops being it.
    fn press_alpha_channel(&mut self, n: usize, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let doc_id = self.docs[i].id;
        let doc = &mut self.docs[i].doc;
        let Some(channel) = doc.channels.get(n) else { return };
        if e.click_count >= 2 {
            let Some(handle) = PhotoEditorWindow::handle(window) else { return };
            crate::dialogs::prompt(window.window_handle(), tr(s::ChannelsPanel_ChannelOptions).to_string(), tr(s::EditorCommands_NameColon).to_string(), channel.name.clone(), move |name, cx| {
                let Some(name) = name.filter(|t| !t.trim().is_empty()) else { return };
                let _ = handle.update(cx, |v, _, cx| {
                    let Some(entry) = v.docs.iter_mut().find(|e| e.id == doc_id) else { return };
                    let Some(ch) = entry.doc.channels.get_mut(n) else { return };
                    ch.name = name;
                    entry.doc.commit(tr(s::ChannelsPanel_ChannelOptions));
                    cx.notify();
                });
            }, cx);
            return;
        }
        if crate::menu_bar::ctrl_held(&e.modifiers) {
            let mask = channel.mask.deep_clone();
            doc.set_selection(Some(mask));
            doc.commit(tr(s::EditorCommands_LoadSelection));
            doc.invalidate(None);
            cx.notify();
            return;
        }
        doc.active_channel = if doc.active_channel == Some(n) { None } else { Some(n) };
        if doc.active_channel.is_some() {
            doc.channels[n].visible = true;
        }
        doc.invalidate(None);
        self.panels_refreshed(crate::text_editing::Refresh::All);
        cx.notify();
    }

    /// `PathsPanel`: the work path (italic), the saved paths, the active shape layer's path, and under them Fill
    /// Path, Stroke Path, Load as Selection, Make Work Path, Add Vector Mask, New Path and Delete Path.
    pub(crate) fn paths_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(doc) = self.active_doc() {
            let row = |id: (&'static str, usize), selected: bool| {
                div().id(id).px(px(6.0)).py(px(4.0)).whitespace_nowrap().when(selected, |d| d.bg(hsla(ROW_SELECTED)))
            };
            if doc.work_path.is_some() {
                let selected = doc.active_path == Some(ActivePath::Work);
                rows.push(
                    row(("pe-path-work", 0), selected)
                        .italic()
                        .child(tr(s::PathNames_WorkPath).to_string())
                        .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, window, cx| v.press_work_path(selected, e, window, cx)))
                        .into_any_element(),
                );
            }
            for (n, path) in doc.paths.iter().enumerate() {
                let selected = doc.active_path == Some(ActivePath::Saved(n));
                rows.push(
                    row(("pe-path", n), selected)
                        .child(path.name.clone())
                        .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, window, cx| v.press_saved_path(n, selected, e, window, cx)))
                        .into_any_element(),
                );
            }
            if let Some(shape) = doc.active().filter(|l| l.as_shape().is_some()) {
                rows.push(
                    div()
                        .px(px(6.0))
                        .py(px(4.0))
                        .italic()
                        .opacity(0.8)
                        .whitespace_nowrap()
                        .child(tr(s::PathsPanel_ShapePathName).replacen("{0}", &shape.name, 1))
                        .into_any_element(),
                );
            }
        }
        let fg = self.foreground_color();
        let footer = div()
            .flex_none()
            .m(px(4.0))
            .flex()
            .justify_end()
            .gap(px(2.0))
            .child(footer_button("pe-paths-fill", icons::FILL_PATH, s::PathsPanel_FillPathTip).on_click(cx.listener(move |v, _, window, cx| {
                v.run_panel(|d| panel_commands::fill_path(d, fg), window, cx)
            })))
            // `StrokePath` with the Brush tool's tip and settings.
            .child(footer_button("pe-paths-stroke", icons::STROKE_PATH, s::PathsPanel_StrokePathTip).on_click(cx.listener(move |v, _, window, cx| {
                let brush = v.brush_tool_settings();
                v.run_panel(|d| panel_commands::stroke_path(d, &brush, fg), window, cx)
            })))
            .child(footer_button("pe-paths-selection", icons::SELECTION, s::PathsPanel_LoadAsSelectionTip).on_click(cx.listener(|v, _, window, cx| {
                v.run_panel(panel_commands::path_to_selection, window, cx)
            })))
            .child(footer_button("pe-paths-work", icons::PEN, s::PathsPanel_MakeWorkPathTip).on_click(cx.listener(|v, _, window, cx| {
                v.run_panel(|d| Ok(panel_commands::selection_to_path(d)), window, cx)
            })))
            // The reference's Add Vector Mask button makes a shape layer from the path (`PathToShape`).
            .child(footer_button("pe-paths-mask", icons::MASK, s::PathsPanel_AddVectorMaskTip).on_click(cx.listener(move |v, _, window, cx| {
                v.run_panel(|d| Ok(panel_commands::path_to_shape(d, fg)), window, cx)
            })))
            .child(footer_button("pe-paths-new", icons::NEW_LAYER, s::PathsPanel_NewPathTip).on_click(cx.listener(|v, _, window, cx| {
                v.run_panel(|d| Ok(panel_commands::new_path(d)), window, cx)
            })))
            .child(footer_button("pe-paths-delete", icons::TRASH, s::PathsPanel_DeletePathTip).on_click(cx.listener(|v, _, window, cx| {
                v.run_panel(|d| Ok(panel_commands::delete_path(d)), window, cx)
            })));
        let scroll = self.side.paths_scroll.clone();
        let list = div()
            .id("pe-paths-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(div().flex().flex_col().children(rows))
            .vertical_scroll_bar(&scroll, cx);
        div().flex_1().min_h_0().flex().flex_col().child(list).child(footer).into_any_element()
    }

    /// A press on the work path: a double click saves it under a name ("Path {n}" offered), otherwise it becomes the
    /// active path, or stops being it.
    fn press_work_path(&mut self, selected: bool, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let doc_id = self.docs[i].id;
        if e.click_count >= 2 {
            let Some(handle) = PhotoEditorWindow::handle(window) else { return };
            let offered = tr(s::EditorCommands_PathNumber).replacen("{0}", &(self.docs[i].doc.paths.len() + 1).to_string(), 1);
            crate::dialogs::prompt(window.window_handle(), tr(s::PathsPanel_SavePath).to_string(), tr(s::EditorCommands_NameColon).to_string(), offered, move |name, cx| {
                let Some(name) = name.filter(|t| !t.trim().is_empty()) else { return };
                let _ = handle.update(cx, |v, _, cx| {
                    if let Some(entry) = v.docs.iter_mut().find(|e| e.id == doc_id) {
                        panel_commands::save_work_path(&mut entry.doc, name);
                    }
                    cx.notify();
                });
            }, cx);
            return;
        }
        self.docs[i].doc.active_path = if selected { None } else { Some(ActivePath::Work) };
        self.panels_refreshed(crate::text_editing::Refresh::All);
        cx.notify();
    }

    /// A press on a saved path: a double click renames it, Ctrl loads it as the selection, otherwise it becomes the
    /// active path, or stops being it.
    fn press_saved_path(&mut self, n: usize, selected: bool, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let doc_id = self.docs[i].id;
        let Some(name) = self.docs[i].doc.paths.get(n).map(|p| p.name.clone()) else { return };
        if e.click_count >= 2 {
            let Some(handle) = PhotoEditorWindow::handle(window) else { return };
            crate::dialogs::prompt(window.window_handle(), tr(s::PathsPanel_RenamePath).to_string(), tr(s::EditorCommands_NameColon).to_string(), name, move |name, cx| {
                let Some(name) = name.filter(|t| !t.trim().is_empty()) else { return };
                let _ = handle.update(cx, |v, _, cx| {
                    let Some(entry) = v.docs.iter_mut().find(|e| e.id == doc_id) else { return };
                    let Some(path) = entry.doc.paths.get_mut(n) else { return };
                    path.name = name;
                    entry.doc.commit(tr(s::PathsPanel_RenamePath));
                    cx.notify();
                });
            }, cx);
            return;
        }
        if crate::menu_bar::ctrl_held(&e.modifiers) {
            self.docs[i].doc.active_path = Some(ActivePath::Saved(n));
            self.run_panel(panel_commands::path_to_selection, window, cx);
            return;
        }
        self.docs[i].doc.active_path = if selected { None } else { Some(ActivePath::Saved(n)) };
        self.panels_refreshed(crate::text_editing::Refresh::All);
        cx.notify();
    }

    /// `NavigatorPanel`: the composite fitted in a 170 high area with the view's rectangle in red (a press or a drag
    /// there centres the view on that point), and the zoom with its slider (powers of two from 2^-6.6 to 2^5).
    pub(crate) fn navigator_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let nav = self.panel_thumbs(window).and_then(|t| t.1);
        let view = self.active.map(|i| self.docs[i].view.clone());
        let host = self.side.nav_host.clone();
        let thumb_size = nav.as_ref().map(|n| n.1);
        // The view's rectangle, from the picture's place in this frame's layout (`UpdateRect`): `Image`
        // (`Stretch.Uniform`) fits the picture in the 170 high area, and the document fits in the picture.
        let overlay = canvas(
            move |b, _, _| {
                host.set(b);
                b
            },
            move |_, b, window, _| {
                let (Some((tw, th)), Some(v)) = (thumb_size, view.as_ref()) else { return };
                let (hw, hh) = (f32::from(b.size.width), f32::from(b.size.height));
                let fit = (hw / tw as f32).min(hh / th as f32);
                let (iw, ih) = (tw as f32 * fit, th as f32 * fit);
                let (ix, iy) = (f32::from(b.origin.x) + (hw - iw) / 2.0, f32::from(b.origin.y) + (hh - ih) / 2.0);
                let scale = (iw as f64 / v.doc_width).min(ih as f64 / v.doc_height);
                let ox = ix as f64 + (iw as f64 - v.doc_width * scale) / 2.0;
                let oy = iy as f64 + (ih as f64 - v.doc_height * scale) / 2.0;
                let a = v.screen_to_doc((0.0, 0.0));
                let c2 = v.screen_to_doc(v.viewport);
                let origin = gpui::point(px((ox + a.0.min(c2.0) * scale) as f32), px((oy + a.1.min(c2.1) * scale) as f32));
                let size = gpui::size(px(((c2.0 - a.0).abs() * scale) as f32), px(((c2.1 - a.1).abs() * scale) as f32));
                window.paint_quad(gpui::quad(Bounds::new(origin, size), px(0.0), gpui::transparent_black(), px(2.0), hsla(RED), gpui::BorderStyle::Solid));
            },
        )
        .absolute()
        .inset_0();
        // The area keeps its 170 in the panel's `StackPanel`; a short group clips it.
        let area = div()
            .id("pe-navigator")
            .relative()
            .flex_none()
            .h(px(170.0))
            .overflow_hidden()
            .when_some(nav.map(|n| n.0), |d, image| d.child(img(ImageSource::Render(image)).size_full().object_fit(ObjectFit::Contain)))
            .child(overlay)
            // Any button pans to the point (`PointerPressed`); a drag needs the left one.
            .on_any_mouse_down(cx.listener(|v, e: &MouseDownEvent, _, cx| {
                // Another button's press doesn't end a left drag: moves pan while the left button is down.
                if e.button == MouseButton::Left {
                    v.side.nav_panning = true;
                }
                v.navigator_pan_to(e.position, cx);
            }))
            // The press captures the pointer (`Pointer.Capture`): the window's moves pan until the button comes up.
            .when(self.side.nav_panning, |d| {
                let view = cx.entity().downgrade();
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let (moved, released) = (view.clone(), view);
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                                if phase == gpui::DispatchPhase::Bubble {
                                    let _ = moved.update(cx, |v, cx| {
                                        if e.pressed_button == Some(MouseButton::Left) {
                                            v.navigator_pan_to(e.position, cx);
                                        } else {
                                            v.side.nav_panning = false;
                                            cx.notify();
                                        }
                                    });
                                }
                            });
                            window.on_mouse_event(move |e: &gpui::MouseUpEvent, phase, _, cx| {
                                if phase == gpui::DispatchPhase::Bubble && e.button == MouseButton::Left {
                                    let _ = released.update(cx, |v, cx| {
                                        v.side.nav_panning = false;
                                        cx.notify();
                                    });
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            });
        let zoom = self.active.map(|i| self.docs[i].view.zoom);
        let text = zoom.map(|z| format!("{}%", crate::documents::format_zoom(z * 100.0, 2))).unwrap_or_default();
        let focus = self.side.zoom_focus.get_or_insert_with(|| cx.focus_handle().tab_stop(true)).clone();
        let view_handle = cx.entity().downgrade();
        let slider = controls::slider(
            "pe-navigator-zoom",
            &focus,
            &self.side.zoom_slider,
            zoom.map_or(0.0, |z| z.log2() as f32),
            -6.6,
            5.0,
            move |value, _, cx| {
                let _ = view_handle.update(cx, |v, cx| {
                    if let Some(i) = v.active {
                        let view = &mut v.docs[i].view;
                        let centre = (view.viewport.0 / 2.0, view.viewport.1 / 2.0);
                        view.zoom_at(2f64.powf(value as f64), centre);
                    }
                    cx.notify();
                });
            },
            cx,
        );
        // `StackPanel { Margin = 6, Spacing = 6 }`: the picture, then a row of the zoom (56 wide) and the 160 slider.
        div()
            .flex_1()
            .min_h_0()
            .m(px(6.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(area)
            .child(div().flex_none().flex().items_center().gap(px(6.0)).child(div().flex_none().w(px(56.0)).child(text)).child(div().flex_none().w(px(160.0)).child(slider)))
            .into_any_element()
    }

    /// `PanTo`: the view centred on the document point under `p` in the navigator's picture.
    fn navigator_pan_to(&mut self, p: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let Some((_, (tw, th))) = self.docs[i].panel_thumbs.navigator.clone() else { return };
        let hb = self.side.nav_host.get();
        let (hw, hh) = (f32::from(hb.size.width), f32::from(hb.size.height));
        if hw <= 0.0 {
            return;
        }
        let fit = (hw / tw as f32).min(hh / th as f32);
        let (iw, ih) = (tw as f32 * fit, th as f32 * fit);
        let (ix, iy) = (f32::from(hb.origin.x) + (hw - iw) / 2.0, f32::from(hb.origin.y) + (hh - ih) / 2.0);
        let view = &mut self.docs[i].view;
        let scale = (iw as f64 / view.doc_width).min(ih as f64 / view.doc_height);
        let ox = (iw as f64 - view.doc_width * scale) / 2.0;
        let oy = (ih as f64 - view.doc_height * scale) / 2.0;
        let target = ((f32::from(p.x) - ix) as f64 - ox, (f32::from(p.y) - iy) as f64 - oy);
        let target = (target.0 / scale, target.1 / scale);
        let screen = view.doc_to_screen_point(target);
        view.pan.0 += view.viewport.0 / 2.0 - screen.0;
        view.pan.1 += view.viewport.1 / 2.0 - screen.1;
        cx.notify();
    }

    /// `InfoPanel`: the colour under the pointer (RGBA, HSB and hex), its place, the selection's size, the colour
    /// samplers, then the document's size, resolution, layer and history counts.
    pub(crate) fn info_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut values: std::collections::HashMap<&str, String> = std::collections::HashMap::new();
        let mut samplers: Vec<AnyElement> = Vec::new();
        let mut doc_text = String::new();
        if let Some(i) = self.active
            && let Some(composite) = self.docs[i].display.composite()
        {
            let doc = &self.docs[i].doc;
            let p = self.last_doc_point();
            let (x, y) = (p.0.floor() as i32, p.1.floor() as i32);
            if x >= 0 && y >= 0 && x < doc.width() && y < doc.height() {
                let col = color_math::to_color(image_ops::get_pixel(composite, x, y));
                let (h, sat, v) = color_math::rgb_to_hsv(col.r as f32 / 255.0, col.g as f32 / 255.0, col.b as f32 / 255.0);
                values.insert("R", col.r.to_string());
                values.insert("G", col.g.to_string());
                values.insert("B", col.b.to_string());
                values.insert("A", col.a.to_string());
                // .NET's custom formats round halves away from zero.
                values.insert("H", format!("{}°", dotnet_fixed(h, 0)));
                values.insert("S", format!("{}%", dotnet_fixed(sat * 100.0, 0)));
                values.insert("Br", format!("{}%", dotnet_fixed(v * 100.0, 0)));
                values.insert("#", color_math::to_hex(col, false));
            }
            values.insert("X", dotnet_fixed(p.0 as f32, 1));
            values.insert("Y", dotnet_fixed(p.1 as f32, 1));
            if doc.has_selection() {
                let b = doc.selection_bounds();
                values.insert("W", b.width().to_string());
                values.insert("H2", b.height().to_string());
            }
            for (n, sampler) in doc.samplers.iter().enumerate() {
                let col = image_ops::sample_average(composite, sampler.position.x as i32, sampler.position.y as i32, 1);
                samplers.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().w(px(20.0)).text_color(hsla(c::TEXT_DIM)).child(format!("#{}", n + 1)))
                        .child(div().size(px(12.0)).scaled_border(1.0).border_color(hsla(DIVIDER)).bg(hsla(Rgba8::rgb(((col.r as u32) << 16) | ((col.g as u32) << 8) | col.b as u32))))
                        .child(format!("R: {}   G: {}   B: {}", col.r, col.g, col.b))
                        .into_any_element(),
                );
            }
            doc_text = tr(s::EditorCommands_InfoDocumentSummary)
                .replace("{0}", &doc.width().to_string())
                .replace("{1}", &doc.height().to_string())
                .replace("{2}", &dotnet_fixed(doc.resolution, 0))
                .replace("{3}", &doc.all_layers().len().to_string())
                .replace("{4}", &doc.history().entries().len().to_string());
        }
        let cell = |keys: &[&'static str], icon_key: Option<&'static str>, left: bool| {
            let rows = keys.iter().map(|k| {
                // "Br" shows as "B:", "H2" as "H:", "#" as it is.
                let label = match k.trim_end_matches('2') {
                    "#" => "#".to_string(),
                    "Br" => "B:".to_string(),
                    other => format!("{other}:"),
                };
                div()
                    .h(px(17.0))
                    .flex()
                    .items_center()
                    .child(div().flex_none().w(px(18.0)).text_color(hsla(c::TEXT_DIM)).child(label))
                    .child(div().flex_1().min_w_0().whitespace_nowrap().child(values.get(k).cloned().unwrap_or_default()))
            });
            div()
                .flex_1()
                .flex_basis(px(0.0))
                .min_w_0()
                .ml(px(if left { 0.0 } else { 8.0 }))
                .mr(px(4.0))
                .my(px(5.0))
                .flex()
                .child(div().flex_none().w(px(20.0)).pt(px(1.0)).when_some(icon_key, |d, k| d.child(icon(k, 16.0, c::TEXT).opacity(0.8))))
                .child(div().flex_1().min_w_0().flex().flex_col().children(rows))
        };
        let line = || div().flex_none().h(px(1.0)).bg(hsla(DIVIDER));
        // A `*,1,*` by `Auto,1,Auto` grid: the vertical line spans the three rows, 4 in from the top and the bottom,
        // and its margins make the middle row 8 high (Avalonia gives a spanning cell's size to the rows it spans),
        // so the horizontal line is an 8px band, as measured on the reference.
        let gap = || div().flex_none().w(px(1.0));
        let quadrants = div()
            .relative()
            .flex()
            .flex_col()
            .child(div().flex().child(cell(&["R", "G", "B", "A"], Some(icons::EYEDROPPER), true)).child(gap()).child(cell(&["H", "S", "Br", "#"], None, false)))
            .child(div().flex_none().h(px(8.0)).bg(hsla(DIVIDER)))
            .child(div().flex().child(cell(&["X", "Y"], Some(icons::MOVE), true)).child(gap()).child(cell(&["W", "H2"], Some(icons::RECTANGULAR_MARQUEE), false)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .my(px(4.0))
                    .flex()
                    .child(div().flex_1().flex_basis(px(0.0)))
                    .child(div().flex_none().w(px(1.0)).bg(hsla(DIVIDER)))
                    .child(div().flex_1().flex_basis(px(0.0))),
            );
        let has_samplers = !samplers.is_empty();
        let scroll = self.side.info_scroll.clone();
        let content = div()
            .id("pe-info")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(
                div()
                    .mx(px(8.0))
                    .my(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(quadrants)
                    .when(has_samplers, |d| d.child(div().flex().flex_col().gap(px(2.0)).children(samplers)))
                    .child(line())
                    .child(div().text_size(px(11.0)).text_color(hsla(c::TEXT_DIM)).child(doc_text)),
            );
        // The `ScrollViewer`'s bar.
        sharex_ui::scroll_bar::ScrollBarExt::vertical_scroll_bar(div().relative().flex_1().min_h_0().flex().child(content), &scroll, cx).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_shows_the_gesture_the_user_gave_it() {
        let mut custom = std::collections::BTreeMap::new();
        let shown = |custom: &_| COLOR_CHANNELS.map(|(_, command)| channel_gesture(command, custom));
        assert_eq!(shown(&custom), ["Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5"]);
        custom.insert("view.channel.red".to_string(), "Alt+F3".to_string());
        custom.insert("view.channel.blue".to_string(), String::new());
        assert_eq!(shown(&custom), ["Ctrl+2", "Alt+F3", "Ctrl+4", ""]);
    }

    #[test]
    fn a_channel_thumbnail_is_the_channel_in_grey_or_the_composite_opaque() {
        let mut p = Pixmap::new(1, 1).unwrap();
        // Premultiplied red at half alpha.
        p.data_mut().copy_from_slice(&[128, 10, 20, 128]);
        assert_eq!(channel_thumbnail(&p, ChannelView::Red).data(), &[128, 128, 128, 255]);
        assert_eq!(channel_thumbnail(&p, ChannelView::Green).data(), &[10, 10, 10, 255]);
        assert_eq!(channel_thumbnail(&p, ChannelView::Composite).data(), &[128, 10, 20, 255]);
    }

    #[test]
    fn the_composite_is_fitted_for_the_panels() {
        let p = Pixmap::new(640, 400).unwrap();
        let small = small_composite(&p, 30.0, 30.0);
        assert_eq!((small.width(), small.height()), (30, 18));
        // The long side stays whole for sizes where `W * (30 / W)` falls short in f32.
        for (w, h) in [(29, 10), (43, 7), (53, 20), (58, 3), (69, 40), (81, 81)] {
            let q = Pixmap::new(w, h).unwrap();
            assert_eq!(small_composite(&q, 30.0, 30.0).width(), 30, "{w}x{h}");
        }
        let nav = small_composite(&p, 240.0, 170.0);
        assert_eq!((nav.width(), nav.height()), (240, 150));
    }
}
