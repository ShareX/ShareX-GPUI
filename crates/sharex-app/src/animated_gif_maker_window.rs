//! The Animated GIF maker window (`ShareX.Tools/Tools/AnimatedGifMaker/AnimatedGifMakerWindow.axaml` and
//! `AnimatedGifMakerViewModel`): the images on the left (added with Add or by dropping files, reordered with the
//! arrows), the frame delay and loop options in the middle, the GIF playing on the right, and Create GIF below. The GIF
//! itself is `sharex_tools::animated_gif_maker`.
//!
//! The image list is the Image thumbnailer's (`image_thumbnailer_window::ThumbnailList`), with this view model's own
//! rules: the first image is selected once there is one, Remove selects the first image again, and the arrows move
//! the selected image. The preview is rebuilt off the UI thread a moment after the images change, and plays with the
//! frame delay, as many times as the loop options say.

use sharex_core::files::file_stem;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{path_text, section_heading, tool_panel};
use crate::image_resizer_window::{cut_label, drop_hint, image_count_text, ListKey};
use crate::image_thumbnailer_window::ThumbnailList;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    canvas, div, prelude::FluentBuilder, px, relative, size, App, AppContext, Bounds, ClickEvent, Context, Corners, Entity,
    ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render,
    RenderImage, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, TitlebarOptions, Window,
    WindowBounds, WindowOptions,
};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tools as s, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::animated_gif_maker as maker;
use sharex_ui::controls::{button_frame, button_icon, button_text, ButtonContent};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{combo, dialog, fields, hsla, icon, Theme};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use sharex_ui::text_undo::SetText as _;

/// The default frame delay and the delay box's limits and step (`Minimum="10" Maximum="60000" Increment="100"`).
pub const DEFAULT_DELAY: u32 = 500;
const MAX_DELAY_BOX: u32 = 60_000;
const DELAY_STEP: u32 = 100;

/// `ToolsIntegration.ShowAnimatedGifMakerWindow`: a new, empty window.
pub fn show(cx: &mut App) {
    // Width 1120, Height 650, MinWidth 900, MinHeight 560, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(1120.0), px(650.0)), cx);
    let title = SharedString::from(tr(s::AnimatedGifMakerWindow_Animated_GIF_maker));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(900.0), px(560.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| AnimatedGifMakerWindow::new(window, cx))
    });
    sharex_ui::open_detached(opened, "Animated GIF maker", cx);
}

/// A number typed in the delay or repeat box: a whole number within `min..=max`, or nothing (the last value stays).
pub fn parse_count(text: &str, min: u32, max: u32) -> Option<u32> {
    let v = text.trim().parse::<f64>().ok()?;
    (v.is_finite() && v >= f64::from(min) && v <= f64::from(max)).then_some(v as u32)
}

/// `PreviewInfoText`: "{frames} frames • {delay} ms".
pub fn preview_info(frames: usize, delay: u32) -> String {
    tr(s::AnimatedGifMakerViewModel_Preview_info).replace("{0}", &frames.to_string()).replace("{1}", &delay.to_string())
}

/// `CreateAsync`'s suggested name: the first image's name with `_animated.gif`.
pub fn suggested_name(first: &Path) -> String {
    format!("{}_animated.gif", file_stem(first))
}

/// The preview's next frame after `index` (`OnPreviewTimerTick`), counting the repeats played; `None` stops it.
pub fn next_frame(index: usize, frames: usize, repeats_done: u32, loop_animation: bool, repeat_count: u32) -> Option<(usize, u32)> {
    if index + 1 < frames {
        return Some((index + 1, repeats_done));
    }
    if !loop_animation || (repeat_count > 0 && repeats_done >= repeat_count) {
        return None;
    }
    Some((0, repeats_done + 1))
}

/// The preview frames, as textures.
struct Preview {
    frames: Vec<Arc<RenderImage>>,
    size: (u32, u32),
}

pub struct AnimatedGifMakerWindow {
    list: ThumbnailList,
    delay: u32,
    loop_animation: bool,
    repeat_count: u32,
    delay_input: Entity<InputState>,
    repeat_input: Entity<InputState>,
    preview: Option<Preview>,
    frame: usize,
    preview_loading: bool,
    /// Bumped whenever the preview is rebuilt or restarted, so an old build or player stops.
    version: u64,
    busy: bool,
    output: Option<PathBuf>,
    message: String,
    focus: FocusHandle,
    list_focus: FocusHandle,
    list_scroll: ScrollHandle,
    _player: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl AnimatedGifMakerWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let delay_input = cx.new(|cx| InputState::new(window, cx).default_value(DEFAULT_DELAY.to_string()));
        let repeat_input = cx.new(|cx| InputState::new(window, cx).default_value("0"));
        sharex_ui::text_undo::number_box(&delay_input, cx);
        sharex_ui::text_undo::number_box(&repeat_input, cx);
        let subscriptions = vec![
            cx.subscribe_in(&delay_input, window, |this: &mut Self, input, e: &InputEvent, window, cx| this.count_event(true, input, e, window, cx)),
            cx.subscribe_in(&repeat_input, window, |this: &mut Self, input, e: &InputEvent, window, cx| this.count_event(false, input, e, window, cx)),
        ];
        Self {
            list: ThumbnailList::default(),
            delay: DEFAULT_DELAY,
            loop_animation: true,
            repeat_count: 0,
            delay_input,
            repeat_input,
            preview: None,
            frame: 0,
            preview_loading: false,
            version: 0,
            busy: false,
            output: None,
            message: String::new(),
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            list_scroll: ScrollHandle::new(),
            _player: None,
            _subscriptions: subscriptions,
        }
    }

    fn limits(is_delay: bool) -> (u32, u32) {
        if is_delay { (maker::MIN_DELAY, MAX_DELAY_BOX) } else { (0, maker::MAX_REPEAT_COUNT) }
    }

    fn count_event(&mut self, is_delay: bool, input: &Entity<InputState>, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (min, max) = Self::limits(is_delay);
        match e {
            InputEvent::Change => {
                if let Some(v) = parse_count(&input.read(cx).value(), min, max) {
                    self.set_count(is_delay, v, window, cx);
                }
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let value = (if is_delay { self.delay } else { self.repeat_count }).to_string();
                input.set_text_if_changed(value, window, cx);
            }
            _ => {}
        }
    }

    /// `OnDelayChanged` and `OnRepeatCountChanged`: the options changed, so the output and message go and the preview
    /// starts again.
    fn set_count(&mut self, is_delay: bool, value: u32, window: &mut Window, cx: &mut Context<Self>) {
        let current = if is_delay { &mut self.delay } else { &mut self.repeat_count };
        if *current != value {
            *current = value;
            self.options_changed(window, cx);
        }
    }

    fn step_count(&mut self, is_delay: bool, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (min, max) = Self::limits(is_delay);
        let step = if is_delay { DELAY_STEP } else { 1 };
        let current = if is_delay { self.delay } else { self.repeat_count };
        let value = if up { current.saturating_add(step).min(max) } else { current.saturating_sub(step).max(min) };
        let input = if is_delay { self.delay_input.clone() } else { self.repeat_input.clone() };
        input.set_text(value.to_string(), window, cx);
        self.set_count(is_delay, value, window, cx);
    }

    fn options_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.output = None;
        self.message.clear();
        self.restart_preview(window, cx);
        cx.notify();
    }

    /// `NotifyCollectionChanged`: the output and message go and the preview is rebuilt.
    fn images_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.output = None;
        self.message.clear();
        self.refresh_preview(window, cx);
        cx.notify();
    }

    /// `AddFiles`: the files that exist; the first image is selected when nothing is.
    fn add_files(&mut self, files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let added = self.list.add(files);
        if !added.is_empty() && self.list.active_row().is_none() && !self.list.images.is_empty() {
            self.list.click(0, false, false);
        }
        self.images_changed(window, cx);
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types()).multiple(true).title(tr(s::AnimatedGifMakerWindow_Add_images_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                let _ = this.update_in(cx, |this, window, cx| this.add_files(paths, window, cx));
            }
        })
        .detach();
    }

    /// `Remove`: the selected images go, and the first one left is selected.
    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list.remove_selected();
        if !self.list.images.is_empty() {
            self.list.click(0, false, false);
        }
        self.images_changed(window, cx);
    }

    /// `MoveUp` and `MoveDown`: the selected image one place along.
    fn move_selected(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.list.active_row() else { return };
        let target = if up { index.checked_sub(1) } else { Some(index + 1).filter(|&t| t < self.list.images.len()) };
        let Some(target) = target else { return };
        self.list.images.swap(index, target);
        self.list.click(target, false, false);
        self.list_scroll.scroll_to_item(target);
        self.images_changed(window, cx);
    }

    fn on_list_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = ListKey::of(e, cx) else { return };
        let before = self.list.active_row();
        key.apply(&mut self.list);
        cx.notify();
        if key.moves() {
            if let Some(row) = self.list.active_row() {
                self.list_scroll.scroll_to_item(row);
            }
            // `ListBox` moves the focus to the next item with the arrow keys, without the focus adorner (`Focus()`).
            if self.list.active_row() != before {
                sharex_ui::focus::moved_without_adorner(window, cx);
            }
        }
        cx.stop_propagation();
    }

    /// Shows `preview`, freeing the old frames' textures, as the other tool windows free theirs.
    fn set_preview(&mut self, preview: Option<Preview>, window: &mut Window) {
        if let Some(old) = std::mem::replace(&mut self.preview, preview) {
            for frame in old.frames {
                let _ = window.drop_image(frame);
            }
        }
    }

    /// `RefreshPreviewAsync`: after 100 ms, the frames are made off the UI thread; an older build is dropped.
    fn refresh_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.version += 1;
        let version = self.version;
        self._player = None;
        if self.list.images.len() < 2 {
            self.set_preview(None, window);
            self.preview_loading = false;
            return;
        }
        self.preview_loading = true;
        let files = self.list.images.clone();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            if this.update(cx, |this, _| this.version != version).unwrap_or(true) {
                return;
            }
            let frames = sharex_ui::large_stack::spawn_fallible("gif-maker-preview", move || maker::create_preview_frames(&files)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.version != version {
                    return;
                }
                this.preview_loading = false;
                match frames {
                    Ok(frames) => {
                        let size = frames.first().map(|f| f.dimensions()).unwrap_or((1, 1));
                        let frames = frames.into_iter().map(sharex_ui::to_render_image).collect();
                        this.set_preview(Some(Preview { frames, size }), window);
                        this.restart_preview(window, cx);
                    }
                    Err(e) => {
                        log::warn!("failed to create the animated GIF preview: {e:#}");
                        this.set_preview(None, window);
                        this.message = tr(s::AnimatedGifMakerViewModel_Preview_failed).replace("{0}", &format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `RestartPreview`: from the first frame, each shown for the frame delay.
    fn restart_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.frame = 0;
        self._player = None;
        let frames = self.preview.as_ref().map_or(0, |p| p.frames.len());
        if frames < 2 {
            return;
        }
        self._player = Some(cx.spawn_in(window, async move |this, cx| {
            let mut repeats = 0;
            loop {
                let Ok((delay, loop_animation, repeat_count, index)) = this.update(cx, |t, _| (t.delay, t.loop_animation, t.repeat_count, t.frame)) else { return };
                cx.background_executor().timer(Duration::from_millis(u64::from(delay.max(maker::MIN_DELAY)))).await;
                let Some((next, done)) = next_frame(index, frames, repeats, loop_animation, repeat_count) else { return };
                repeats = done;
                if this.update(cx, |t, cx| {
                    t.frame = next;
                    cx.notify();
                })
                .is_err()
                {
                    return;
                }
            }
        }));
    }

    fn can_create(&self) -> bool {
        !self.busy && self.list.images.len() > 1 && (maker::MIN_DELAY..=maker::MAX_DELAY).contains(&self.delay) && self.repeat_count <= maker::MAX_REPEAT_COUNT
    }

    /// `CreateAsync`: asks where to save (`*_animated.gif` beside the first image), then writes the GIF off the UI thread.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_create() {
            return;
        }
        let first = self.list.images[0].clone();
        let mut dir = first.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut name = suggested_name(&first);
        cx.spawn_in(window, async move |this, cx| {
            let output = loop {
                // `FileTypeChoices`: GIF images.
                let types = [sharex_ui::save_dialog::FileType::new(tr(s::AnimatedGifMakerWindow_GIF_images), &["gif"])];
                let Ok(receiver) = this.update(cx, |_, cx| sharex_ui::save_dialog::prompt_for_new_path(&dir, Some(&name), &types, cx)) else { return };
                let Ok(Ok(Some(path))) = receiver.await else { return };
                let output = gif_path(&path);
                // The dialog asked about replacing `path` only: it opens again on the name with the extension.
                if output == path || !output.exists() {
                    break output;
                }
                dir = output.parent().map(Path::to_path_buf).unwrap_or_default();
                name = output.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            };
            let Ok((files, delay, loop_animation, repeat)) = this.update(cx, |this, cx| {
                this.busy = true;
                this.message = tr(s::AnimatedGifMakerViewModel_Creating).to_string();
                cx.notify();
                (this.list.images.clone(), this.delay, this.loop_animation, this.repeat_count)
            }) else {
                return;
            };
            let target = output.clone();
            let result = sharex_ui::large_stack::spawn_fallible("gif-maker-create", move || maker::create(&target, &files, delay, loop_animation, repeat)).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => {
                        this.output = Some(output);
                        this.message = tr(s::AnimatedGifMakerViewModel_Created).to_string();
                    }
                    Err(e) => {
                        log::warn!("failed to create the animated GIF: {e:#}");
                        this.message = tr(s::AnimatedGifMakerViewModel_Create_failed).replace("{0}", &format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A `NumericUpDown`: the number box with its two spinner buttons.
    fn numeric(&self, is_delay: bool, enabled: bool, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let input = if is_delay { &self.delay_input } else { &self.repeat_input };
        let id = if is_delay { "gif-delay" } else { "gif-repeat" };
        let step = |up: bool| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step_count(is_delay, up, window, cx));
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let ((min, max), value) = (Self::limits(is_delay), if is_delay { self.delay } else { self.repeat_count });
        let (can_up, can_down) = (enabled && value < max, enabled && value > min);
        let label = tr(if is_delay { s::AnimatedGifMakerWindow_Frame_delay } else { s::AnimatedGifMakerWindow_Repeat_count });
        fields::text_box(p)
            .flex_1()
            .min_w(px(140.0))
            .h(px(40.0))
            .pr(px(0.0))
            .when(!enabled, |d| d.opacity(0.5))
            .child(div().flex_1().min_w_0().mr(px(8.0)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(input).appearance(false).px_0().disabled(!enabled), label).text_center(), input)))
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-up")), true, can_up, p, step(true)))
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-down")), false, can_down, p, step(false))),
            )
    }

    fn image_list(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = hsla(p.control_background_hover);
        let focused = sharex_ui::focus::keyboard_focused(&self.list_focus, window, cx);
        let mut rows = sharex_ui::a11y::list_box(div().id("gif-images"), self.list.images.len())
            .map(|d| sharex_ui::focus::list_area(d, &self.list_focus))
            .track_scroll(&self.list_scroll)
            .on_key_down(cx.listener(Self::on_list_key_down))
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        let active = self.list.active_row();
        for (index, path) in self.list.images.iter().enumerate() {
            let selected = self.list.selected.contains(&index);
            let fg = if selected { p.accent_foreground } else { p.text };
            let name = path.to_string_lossy().into_owned();
            rows = rows.child(
                sharex_ui::a11y::OptionA11y::new(name.clone(), index, selected, active == Some(index))
                    .apply(div().id(("gif-image", index))).map(sharex_ui::focus::list_item)
                    .relative()
                    .flex_none()
                    .pl(px(16.0))
                    .pr(px(16.0))
                    .pt(px(12.0))
                    .pb(px(16.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .when(selected, |d| d.bg(sharex_ui::accent_gradient(p)))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                    .child(icon(i::IMAGE, 12.0, if selected { p.accent_foreground } else { p.text_secondary }))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(hsla(fg)).child(name))
                    .when(focused && active == Some(index), |d| d.child(combo::focus_ring(p)))
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        // Another item takes the focus from the pointer, without the focus rectangle.
                        if this.list.active_row() != Some(index) {
                            sharex_ui::focus::moved_without_adorner(window, cx);
                        }
                        window.focus(&this.list_focus, cx);
                        let m = e.modifiers();
                        this.list.click(index, m.secondary(cx), m.shift);
                        cx.notify();
                    })),
            );
        }
        let can_remove = self.list.can_remove();
        let can_up = active.is_some_and(|i| i > 0);
        let can_down = active.is_some_and(|i| i + 1 < self.list.images.len());
        let icon_button = |id: &'static str, name: &'static str, glyph: &'static str, enabled: bool| {
            sharex_ui::a11y::name(button_frame(id, p, false, !enabled), name).min_h(px(40.0)).px(px(10.0)).flex().items_center().child(sharex_ui::fields::icon_only(40.0, 13.0, |size| button_icon(glyph, size, false, enabled, p)))
        };
        tool_panel(p)
            .w(px(360.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        sharex_ui::a11y::name(dialog::button_for("gif-add", ButtonContent::TextBlock, true, p), tr(s::ImageThumbnailerWindow_Add))
                            .child(sharex_ui::fields::icon_label(8.0, |size| button_icon(i::PLUS, size, false, true, p), sharex_ui::fields::button_text_block(tr(s::ImageThumbnailerWindow_Add), cx)))
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    )
                    .child(icon_button("gif-remove", tr(m::AccessibleName_Remove), i::TRASH, can_remove).when(can_remove, |d| d.on_click(cx.listener(|this, _, window, cx| this.remove(window, cx)))))
                    .child(icon_button("gif-up", tr(sharex_l10n::image_effects::ImageEffectsWindow_Move_up), i::ARROW_UP, can_up).when(can_up, |d| d.on_click(cx.listener(|this, _, window, cx| this.move_selected(true, window, cx)))))
                    .child(icon_button("gif-down", tr(sharex_l10n::image_effects::ImageEffectsWindow_Move_down), i::ARROW_DOWN, can_down).when(can_down, |d| d.on_click(cx.listener(|this, _, window, cx| this.move_selected(false, window, cx)))))
                    .child(div().flex_1().flex().justify_end().text_color(hsla(p.text_secondary)).child(image_count_text(self.list.images.len()))),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .bg(hsla(if p.is_dark() { Rgba8::rgb(0x2B2B2B) } else { Rgba8::rgb(0xF2F2F2) }))
                    .child(rows.vertical_scroll_bar(&self.list_scroll, cx))
                    .when(self.list.images.is_empty(), |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(8.0))
                                .child(icon(i::DRAG_DROP_UPLOAD, 42.0, p.text_secondary))
                                .child(drop_hint(tr(s::ImageThumbnailerWindow_Drop_images_here_or_use_the_Add_button), p)),
                        )
                    })
                    .when(focused && active.is_none(), |d| d.child(combo::focus_ring(p))),
            )
    }

    fn options(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |label: &'static str, control: gpui::AnyElement| div().flex().items_center().gap(px(10.0)).child(cut_label(label, 110.0, p)).child(control);
        let unit = tr(s::NetworkMonitorViewModel_Milliseconds).replace("{0:0}", "").trim().to_string();
        let this = cx.entity().downgrade();
        let animation = tool_panel(p)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_heading(tr(s::AnimatedGifMakerWindow_Animation), p))
            .child(row(
                tr(s::AnimatedGifMakerWindow_Frame_delay),
                div().flex_1().flex().items_center().gap(px(10.0)).child(self.numeric(true, true, p, cx)).child(row_label_owned(unit, p)).into_any_element(),
            ))
            .child(sharex_ui::form::check_box("gif-loop", tr(s::AnimatedGifMakerWindow_Loop_animation), self.loop_animation, true, p, move |on, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.loop_animation = on;
                    this.options_changed(window, cx);
                });
            }))
            .child(row(tr(s::AnimatedGifMakerWindow_Repeat_count), self.numeric(false, self.loop_animation, p, cx).into_any_element()))
            .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(tr(s::AnimatedGifMakerWindow_Zero_repeats_forever))));
        // Set only once the GIF is written, so it exists without asking the disk on every preview frame (`HasOutput`
        // is read when `OutputFilePath` changes).
        let output = self.output.as_ref().map(|o| {
            let path = o.clone();
            tool_panel(p)
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(section_heading(tr(s::AnimatedGifMakerWindow_Output), p))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(path_text(o.to_string_lossy().into_owned(), p).flex_1())
                        // `OpenOutput`: the folder with the GIF selected.
                        .child(dialog::button("gif-open-output", p).child(icon(i::FOLDER_OPEN, 16.0, p.text)).on_click(move |_, _, _| sharex_core::shell::show_in_explorer(&path))),
                )
        });
        div()
            .w(px(320.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(animation)
            .children(output)
            .when(!self.message.trim().is_empty(), |d| d.child(tool_panel(p).child(div().text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(self.message.clone())))))
    }

    fn preview_panel(&self, p: &Palette) -> impl IntoElement {
        let header = div()
            .bg(hsla(p.background_toolbar))
            .scaled_border_b(1.0)
            .border_color(hsla(p.border))
            .px(px(12.0))
            .py(px(10.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(section_heading(tr(s::AnimatedGifMakerWindow_Preview), p).flex_1())
            .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(preview_info(self.list.images.len(), self.delay)));
        let body = match &self.preview {
            Some(preview) => {
                let image = preview.frames[self.frame.min(preview.frames.len() - 1)].clone();
                let (w, h) = (preview.size.0 as f32, preview.size.1 as f32);
                // `Margin="12" Stretch="Uniform" StretchDirection="DownOnly"`.
                canvas(
                    |_, _, _| (),
                    move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                        let inner = Bounds::new(bounds.origin + gpui::point(px(12.0), px(12.0)), size(bounds.size.width - px(24.0), bounds.size.height - px(24.0)));
                        let scale = (f32::from(inner.size.width) / w).min(f32::from(inner.size.height) / h).min(1.0);
                        let target_size = size(px(w * scale), px(h * scale));
                        let origin = inner.origin + gpui::point((inner.size.width - target_size.width) / 2.0, (inner.size.height - target_size.height) / 2.0);
                        let target = Bounds::new(origin, target_size);
                        let _ = window.paint_image(target, target, Corners::default(), image, 0, false);
                    },
                )
                .size_full()
                .into_any_element()
            }
            None => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(icon(i::FILM, 54.0, p.text_secondary))
                .child(div().text_color(hsla(p.text_secondary)).child(tr(s::AnimatedGifMakerWindow_Add_two_images_to_preview)))
                .into_any_element(),
        };
        tool_panel(p)
            .p(px(0.0))
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(body)
                    // The indeterminate bar while the frames are made.
                    .when(self.preview_loading, |d| d.child(sharex_ui::progress::busy_bar("gif-maker-preview-loading", p).absolute().top_0().left_0().right_0())),
            )
    }
}

/// `path` with `.gif` after its name, unless it ends with it already.
fn gif_path(path: &Path) -> PathBuf {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif")) {
        return path.to_path_buf();
    }
    let mut name = path.as_os_str().to_owned();
    name.push(".gif");
    PathBuf::from(name)
}

fn row_label_owned(text: String, p: &Palette) -> gpui::Div {
    div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text)).child(text)
}

impl Render for AnimatedGifMakerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let can_create = self.can_create();
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        div()
            .id("animated-gif-maker")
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
            .child(div().flex_1().min_h_0().flex().gap(px(12.0)).child(self.image_list(&p, window, cx)).child(self.options(&p, cx)).child(self.preview_panel(&p)))
            .child(
                div().flex().justify_end().child(
                    sharex_ui::a11y::name(button_frame("gif-create", &p, false, !can_create), tr(s::AnimatedGifMakerWindow_Create_GIF))
                        .min_h(px(40.0))
                        .px(px(10.0))
                        .py(px(6.0))
                        .flex()
                        .items_center()
                        .text_color(hsla(button_text(ButtonContent::TextBlock, can_create, &p).rest))
                        .child(sharex_ui::fields::icon_label(8.0, |size| button_icon(i::FILM, size, false, can_create, &p), sharex_ui::fields::button_text_block(tr(s::AnimatedGifMakerWindow_Create_GIF), cx)))
                        .when(can_create, |d| d.on_click(cx.listener(|this, _, window, cx| this.create(window, cx)))),
                ),
            )
            // `DragDrop.AllowDrop`: dropped files are added.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let files: Vec<PathBuf> = paths.paths().iter().filter(|p| p.is_file()).cloned().collect();
                if !files.is_empty() {
                    this.add_files(files, window, cx);
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_stay_in_their_box_limits() {
        assert_eq!(parse_count("500", 10, 60_000), Some(500));
        assert_eq!(parse_count("5", 10, 60_000), None);
        assert_eq!(parse_count("70000", 10, 60_000), None);
        assert_eq!(parse_count("0", 0, 65_535), Some(0));
        assert_eq!(parse_count("x", 0, 65_535), None);
    }

    #[test]
    fn the_preview_plays_as_the_loop_options_say() {
        // Three frames, then back to the first while looping forever.
        assert_eq!(next_frame(0, 3, 0, true, 0), Some((1, 0)));
        assert_eq!(next_frame(2, 3, 0, true, 0), Some((0, 1)));
        // Not looping: it stops on the last frame.
        assert_eq!(next_frame(2, 3, 0, false, 0), None);
        // Two repeats: the third pass is the last.
        assert_eq!(next_frame(2, 3, 1, true, 2), Some((0, 2)));
        assert_eq!(next_frame(2, 3, 2, true, 2), None);
    }

    #[test]
    fn the_suggested_name_comes_from_the_first_image() {
        assert_eq!(suggested_name(Path::new("C:/shots/one.png")), "one_animated.gif");
    }
}
