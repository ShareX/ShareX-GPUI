//! The Image combiner window (`ShareX.Tools/Tools/ImageCombiner/ImageCombinerWindow.axaml` and
//! `ImageCombinerViewModel`): the images in order on the left with Add, Remove, Move up and Move down, the layout
//! options and a live preview on the right, and Combine images below. Combining is `sharex_tools::image_combiner`;
//! the result goes through the task's after capture tasks (`UploadManager.RunImageTask`), as in legacy.
//!
//! The options are the task's `ToolsSettings.ImageCombinerOptions` and are saved as they change, as the view model
//! writes them back to the shared options object.

use crate::image_list::{add_button, drop_hint, icon_button, image_list_box, ImageList, ImageListWindow};
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{section_heading, tool_panel};
use crate::image_resizer_window::cut_label;
use crate::state::AppState;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, ClickEvent, Context, Corners,
    Entity, ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, RenderImage, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_core::settings::{ImageCombinerAlignment, ImageCombinerOptions, ImageCombinerOrientation, TaskSettings};
use sharex_icons::app as i;
use sharex_l10n::{tools as s, tr};
use sharex_theme::Palette;
use sharex_tools::image_combiner::{self as combiner, Alignment, CombineOptions, Orientation};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::form::{check_box_with, combo_list, radio_button, RadioContent};
use sharex_ui::{fields, flyout::dismiss_layer, hsla, icon, Theme};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use sharex_ui::form::SpinKeys as _;
use sharex_ui::text_undo::SetText as _;

/// What the options need for their boxes to show their values and buttons: their width in the window as it opens.
const OPTIONS_WIDTH: f32 = 496.0;
/// C# allows 820, where the boxes for the alignment, the spacing and the wrapping are cut down to nothing.
const MIN_WIDTH: f32 = 900.0;

/// `TaskHelpers.OpenImageCombiner(imageFiles, taskSettings)`: opens a new window with `files` already added. The
/// options come from `task`'s tools settings, and Combine images runs `task`'s after capture tasks.
pub fn show(files: Vec<PathBuf>, task: TaskSettings, cx: &mut App) {
    // Width 980, Height 650, MinHeight 560, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(980.0), px(650.0)), cx);
    let title = SharedString::from(tr(s::ImageCombinerWindow_ShareX_Image_Combiner));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(MIN_WIDTH), px(560.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| {
            let mut view = ImageCombinerWindow::new(task, window, cx);
            view.add_files(files, window, cx);
            view
        })
    });
    sharex_ui::open_detached(opened, "Image combiner window", cx);
}

/// `TaskHelpers.CombineImages(imageFiles, orientation)`: the task list's Combine images submenu. Combines `files`
/// with `orientation` and the rest of the task's combiner options, off the UI thread, and hands the result to the
/// task's after capture tasks.
pub fn combine_files(files: Vec<PathBuf>, orientation: ImageCombinerOrientation, task: TaskSettings, cx: &mut App) {
    let mut options = task.tools().image_combiner_options;
    options.orientation = orientation;
    let options = combine_options(&options);
    let job = sharex_ui::large_stack::spawn_opt("image-combiner", move || combiner::combine_files(&files, &options));
    cx.spawn(async move |cx| {
        let image = job.await;
        cx.update(|cx| finish_combine(image, task, cx));
    })
    .detach();
}

/// Runs the combined image's task, or says that there was nothing to combine.
fn finish_combine(image: Option<image::RgbaImage>, task: TaskSettings, cx: &mut App) {
    match image {
        Some(image) => crate::tasks::run_capture_task(image, Default::default(), task, cx),
        None => {
            log::warn!("combining images gave no image");
            crate::message_box::show_over_active(crate::message_box::MessageBox::error(tr(s::ImageCombinerViewModel_Too_few_images)), |_, _, _| {}, cx);
        }
    }
}

/// The options as `sharex_tools` takes them, with the alignment clamped and negative numbers as 0.
pub fn combine_options(o: &ImageCombinerOptions) -> CombineOptions {
    CombineOptions {
        orientation: match o.orientation {
            ImageCombinerOrientation::Horizontal => Orientation::Horizontal,
            ImageCombinerOrientation::Vertical => Orientation::Vertical,
        },
        alignment: Alignment::from_index(o.alignment.index()),
        space: o.space.max(0) as u32,
        wrap_after: o.wrap_after.max(0) as u32,
        auto_fill_background: o.auto_fill_background,
    }
}

/// `AlignmentOptions`: Top, Center, Bottom for a horizontal combine, Left, Center, Right for a vertical one.
pub fn alignment_items(orientation: ImageCombinerOrientation) -> [&'static str; 3] {
    match orientation {
        ImageCombinerOrientation::Horizontal => [tr(s::ImageCombinerViewModel_Top), tr(s::ImageCombinerViewModel_Center), tr(s::ImageCombinerViewModel_Bottom)],
        ImageCombinerOrientation::Vertical => [tr(s::ImageCombinerViewModel_Left), tr(s::ImageCombinerViewModel_Center), tr(s::ImageCombinerViewModel_Right)],
    }
}

/// `ImageCountText`.
pub fn image_count_text(count: usize) -> String {
    let format = if count == 1 { tr(s::ImageCombinerViewModel_One_image) } else { tr(s::ImageCombinerViewModel_Image_count) };
    format.replace("{0}", &count.to_string())
}

/// A typed `NumericUpDown` value (`Minimum="0" Maximum="1000" FormatString="0"`): the whole number, clamped; text that
/// is not a number keeps the last value.
pub fn parse_number(text: &str) -> Option<i32> {
    let value = text.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
    Some(value.round().clamp(0.0, f64::from(combiner::MAX_SPACE)) as i32)
}

/// `Image Stretch="Uniform"`: the image scaled up or down to fit `bounds`, keeping its aspect ratio, centred.
pub fn uniform_bounds(x: f32, y: f32, width: f32, height: f32, image_width: f32, image_height: f32) -> (f32, f32, f32, f32) {
    if image_width <= 0.0 || image_height <= 0.0 || width <= 0.0 || height <= 0.0 {
        return (x, y, 0.0, 0.0);
    }
    let scale = (width / image_width).min(height / image_height);
    let (w, h) = (image_width * scale, image_height * scale);
    (x + (width - w) / 2.0, y + (height - h) / 2.0, w, h)
}

/// The preview: the combined image and its size in pixels.
type Preview = (Arc<RenderImage>, u32, u32);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Number {
    Space,
    WrapAfter,
}

impl Number {
    fn id(self) -> &'static str {
        match self {
            Number::Space => "combine-space",
            Number::WrapAfter => "combine-wrap",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Number::Space => tr(s::ImageCombinerWindow_Spacing),
            Number::WrapAfter => tr(s::ImageCombinerWindow_Wrap_after),
        }
    }
}

pub struct ImageCombinerWindow {
    /// The Layout panel's rows, for the Grid's `RowSpacing="10"` (#1087).
    layout_rows: sharex_ui::layout_round::Measured,
    list: ImageList,
    task: TaskSettings,
    options: ImageCombinerOptions,
    space_input: Entity<InputState>,
    wrap_input: Entity<InputState>,
    alignment_open: bool,
    preview: Option<Preview>,
    preview_version: u64,
    preview_task: Option<Task<()>>,
    busy: bool,
    focus: FocusHandle,
    list_focus: FocusHandle,
    list_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl ImageListWindow for ImageCombinerWindow {
    const IDS: (&'static str, &'static str) = ("combine-images", "combine-image");
    const NORMAL_TEXT: bool = true;

    fn list(&self) -> &ImageList {
        &self.list
    }

    fn list_mut(&mut self) -> &mut ImageList {
        &mut self.list
    }

    fn list_handles(&self) -> (&FocusHandle, &ScrollHandle) {
        (&self.list_focus, &self.list_scroll)
    }
}

impl ImageCombinerWindow {
    fn new(task: TaskSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let options = task.tools().image_combiner_options;
        let space_input = cx.new(|cx| InputState::new(window, cx).default_value(options.space.max(0).to_string()));
        let wrap_input = cx.new(|cx| InputState::new(window, cx).default_value(options.wrap_after.max(0).to_string()));
        sharex_ui::text_undo::number_box(&space_input, cx);
        sharex_ui::text_undo::number_box(&wrap_input, cx);
        let subscriptions = vec![
            cx.subscribe_in(&space_input, window, |this: &mut Self, state, e: &InputEvent, window, cx| this.number_event(Number::Space, state, e, window, cx)),
            cx.subscribe_in(&wrap_input, window, |this: &mut Self, state, e: &InputEvent, window, cx| this.number_event(Number::WrapAfter, state, e, window, cx)),
        ];
        Self {
            layout_rows: Default::default(),
            list: ImageList::default(),
            task,
            options,
            space_input,
            wrap_input,
            alignment_open: false,
            preview: None,
            preview_version: 0,
            preview_task: None,
            busy: false,
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            list_scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    fn number(&self, number: Number) -> i32 {
        match number {
            Number::Space => self.options.space,
            Number::WrapAfter => self.options.wrap_after,
        }
    }

    fn number_input(&self, number: Number) -> Entity<InputState> {
        match number {
            Number::Space => self.space_input.clone(),
            Number::WrapAfter => self.wrap_input.clone(),
        }
    }

    fn set_number(&mut self, number: Number, value: i32, window: &mut Window, cx: &mut Context<Self>) {
        self.update_options(
            |o| match number {
                Number::Space => o.space = value,
                Number::WrapAfter => o.wrap_after = value,
            },
            window,
            cx,
        );
    }

    /// A number box changed: a valid number takes effect as it is typed; on Enter or leaving the box the text shows
    /// the value in use again, as `NumericUpDown` does when it commits.
    fn number_event(&mut self, number: Number, state: &Entity<InputState>, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            InputEvent::Change => {
                if let Some(v) = parse_number(&state.read(cx).value())
                    && v != self.number(number)
                {
                    self.set_number(number, v, window, cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let value = self.number(number).max(0).to_string();
                state.set_text_if_changed(value, window, cx);
            }
            _ => {}
        }
    }

    /// A spinner button: steps the value in use and shows it in the box.
    fn step_number(&mut self, number: Number, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.number(number).max(0);
        let value = current.saturating_add(delta).clamp(0, combiner::MAX_SPACE as i32);
        self.number_input(number).set_text(value.to_string(), window, cx);
        if value != self.number(number) {
            self.set_number(number, value, window, cx);
        }
        cx.notify();
    }

    /// `OptionsChanged`: the options are written back to the task's tools settings and the preview is redrawn.
    fn update_options(&mut self, f: impl FnOnce(&mut ImageCombinerOptions), window: &mut Window, cx: &mut Context<Self>) {
        let before = self.options.clone();
        f(&mut self.options);
        if self.options == before {
            return;
        }
        save_options(&self.task, &self.options, cx);
        self.refresh_preview(window, cx);
        cx.notify();
    }

    /// `AddFiles`: the files that exist are added at the end; the selection is left alone.
    fn add_files(&mut self, files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let had_selection = self.list.primary.is_some() || !self.list.selected.is_empty();
        let added = self.list.add(files);
        if !had_selection && !added.is_empty() {
            self.list.clear_selection();
        }
        self.collection_changed(window, cx);
    }

    fn collection_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_preview(window, cx);
        cx.notify();
    }

    fn set_preview(&mut self, preview: Option<Preview>, window: &mut Window) {
        if let Some((old, _, _)) = std::mem::replace(&mut self.preview, preview) {
            let _ = window.drop_image(old);
        }
    }

    /// `RefreshPreviewAsync`: after 100 ms, as the other tools wait, combines the images off the UI thread; a newer
    /// refresh wins, so a held spinner button doesn't read and combine every image for each step. Fewer than two images
    /// clear the preview.
    fn refresh_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview_version += 1;
        let version = self.preview_version;
        if self.list.images.len() < 2 {
            self.preview_task = None;
            self.set_preview(None, window);
            return;
        }
        let files = self.list.images.clone();
        let options = combine_options(&self.options);
        self.preview_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let preview = sharex_ui::large_stack::spawn_opt("image-combiner-preview", move || {
                combiner::combine_files(&files, &options).map(|image| {
                    let (w, h) = image.dimensions();
                    (crate::image_preview::preview_texture(&image), w, h)
                })
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.preview_version != version {
                    return;
                }
                // A failed combine keeps the last preview, as `png == null` returns early in legacy.
                if preview.is_some() {
                    this.set_preview(preview, window);
                }
                cx.notify();
            });
        }));
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::image_list::ask_images(s::ImageCombinerWindow_Add_images_dialog, window, cx, Self::add_files);
    }

    /// `Remove`: the selected images go and nothing stays selected.
    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list.remove_selected();
        self.list.clear_selection();
        self.collection_changed(window, cx);
    }

    fn move_selected(&mut self, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.list.move_primary(delta) {
            if let Some(row) = self.list.primary {
                self.list_scroll.scroll_to_item(row);
            }
            self.collection_changed(window, cx);
        }
    }

    /// `CombineAsync`: combines the images off the UI thread and hands the result to the task's after capture tasks.
    fn combine(&mut self, cx: &mut Context<Self>) {
        if !combiner::can_combine(self.list.images.len(), self.busy) {
            return;
        }
        let files = self.list.images.clone();
        let options = combine_options(&self.options);
        let task = self.task.clone();
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let image = sharex_ui::large_stack::spawn_opt("image-combiner", move || combiner::combine_files(&files, &options)).await;
            // Also when the window was closed meanwhile.
            cx.update(|cx| finish_combine(image, task, cx));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn image_list(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toolbar = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(add_button("combine-add", tr(s::ImageCombinerWindow_Add), Self::add, p, cx))
            .child(icon_button("combine-remove", tr(sharex_l10n::main::AccessibleName_Remove), i::TRASH, self.list.can_remove(), Self::remove, p, cx))
            .child(icon_button("combine-up", tr(sharex_l10n::image_effects::ImageEffectsWindow_Move_up), i::ARROW_UP, self.list.can_move(-1), |this: &mut Self, window, cx| this.move_selected(-1, window, cx), p, cx))
            .child(icon_button("combine-down", tr(sharex_l10n::image_effects::ImageEffectsWindow_Move_down), i::ARROW_DOWN, self.list.can_move(1), |this: &mut Self, window, cx| this.move_selected(1, window, cx), p, cx))
            .child(div().flex_1().flex().justify_end().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(image_count_text(self.list.images.len())));
        let hint = drop_hint(tr(s::ImageCombinerWindow_Drop_images_here_or_use_the_Add_button), p).font_weight(FontWeight::NORMAL);
        // Gives up its width before the options do.
        div().w(px(440.0)).flex_shrink(1.0).min_w_0().min_h_0().child(tool_panel(p).size_full().flex().flex_col().gap(px(10.0)).child(toolbar).child(image_list_box(self, hint, p, window, cx)))
    }

    /// A `NumericUpDown`: the number box with the two spinner buttons side by side on the right, filling its own `*`
    /// cell. As a flex item itself, the box's padding and border would be a floor under its zero basis, and it would
    /// take 10px more than the other `*` column of its row (#617: the Auto fill check box was 5px right of the
    /// reference's).
    fn numeric(&self, number: Number, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let id = number.id();
        let state = self.number_input(number);
        let step = |delta: i32| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step_number(number, delta, window, cx));
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let value = self.number(number);
        let (can_up, can_down) = (value < combiner::MAX_SPACE as i32, value > 0);
        let number_box = fields::text_box(p)
            .flex_1()
            .min_w_0()
            .h(px(40.0))
            .pr(px(0.0))
            .child(div().flex_1().min_w_0().mr(px(6.0)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&state).appearance(false).px_0(), number.label()), &state)))
            .spin_keys(&state, can_up.then(|| step(1)), can_down.then(|| step(-1)))
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-up")), true, can_up, p, step(1)))
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-down")), false, can_down, p, step(-1))),
            );
        div().flex_1().min_w_0().flex().child(number_box)
    }

    fn toggle_alignment(&mut self, e: &ClickEvent, cx: &mut Context<Self>) {
        if sharex_ui::dismiss::just_closed("combine-alignment", e) {
            return;
        }
        self.alignment_open = !self.alignment_open;
        cx.notify();
    }

    fn alignment_combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = "combine-alignment";
        let items: Vec<SharedString> = alignment_items(self.options.orientation).iter().map(|t| SharedString::from(*t)).collect();
        let selected = self.options.alignment.index();
        let button = sharex_ui::a11y::name(fields::combo(id, items.get(selected).cloned(), "", true, p), tr(s::ImageCombinerWindow_Alignment))
            .w_full()
            .font_weight(FontWeight::SEMIBOLD)
            .on_click(cx.listener(|this, e, _, cx| this.toggle_alignment(e, cx)));
        let select = Rc::new(fields::by_value(cx, |this: &mut Self, index: usize, window, cx| {
            this.alignment_open = false;
            let alignment = ImageCombinerAlignment::ALL[index.min(2)];
            this.update_options(|o| o.alignment = alignment, window, cx);
            cx.notify();
        }));
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.alignment_open = open;
            cx.notify();
        });
        let keys = ComboKeys::new(self.alignment_open, items.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let (button, list_keys) = combo::attach(id, button, keys, p, window, cx);
        let mut el = div().relative().flex_1().min_w_0().child(button);
        if self.alignment_open {
            let list = combo_list("combine-alignment-list", items, selected, 160.0, list_keys, p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el
    }

    fn layout_panel(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &theme.palette;
        let label = |text: &'static str| cut_label(text, 120.0, p);
        let radio = |orientation: ImageCombinerOrientation, text: &'static str, cx: &mut Context<Self>| {
            let entity = cx.entity().downgrade();
            radio_button(("combine-orientation", orientation.index()), text, RadioContent::TextBlock, div().font_weight(FontWeight::NORMAL).child(text), self.options.orientation == orientation, p, move |window, cx| {
                let _ = entity.update(cx, |this, cx| this.update_options(|o| o.orientation = orientation, window, cx));
            })
        };
        let horizontal = radio(ImageCombinerOrientation::Horizontal, tr(s::ImageCombinerWindow_Horizontal), cx);
        let vertical = radio(ImageCombinerOrientation::Vertical, tr(s::ImageCombinerWindow_Vertical), cx);
        let auto_fill = {
            let entity = cx.entity().downgrade();
            let text = tr(s::ImageCombinerWindow_Auto_fill_background);
            // Its content is a `TextBlock FontWeight="Normal"`, so the global `TextBlock` style draws it in the TextBlock
            // font and `Text.Secondary`, checked or not, not in Inter (#575).
            let label = div()
                .text_font(theme.font_family)
                .line_height(gpui::relative(theme.line_height))
                .text_color(hsla(p.text_secondary))
                .child(sharex_ui::rounded_text::rounded_text(text));
            sharex_ui::a11y::name(
                check_box_with("combine-auto-fill", label, self.options.auto_fill_background, true, p, move |checked, window, cx| {
                    let _ = entity.update(cx, |this, cx| this.update_options(|o| o.auto_fill_background = checked, window, cx));
                }),
                text,
            )
        };
        // Avalonia places the Grid's rows at the running sum of their heights and the 10px spacings, rounded.
        let rows = vec![
            section_heading(tr(s::ImageCombinerWindow_Layout), p).into_any_element(),
            div().flex().items_center().gap(px(10.0)).child(label(tr(s::ImageCombinerWindow_Orientation))).child(div().flex().items_center().gap(px(16.0)).child(horizontal).child(vertical)).into_any_element(),
            div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(label(tr(s::ImageCombinerWindow_Alignment)))
                    .child(self.alignment_combo(p, window, cx))
                    .child(label(tr(s::ImageCombinerWindow_Spacing)))
                    .child(self.numeric(Number::Space, p, cx))
                .into_any_element(),
            div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(label(tr(s::ImageCombinerWindow_Wrap_after)))
                    .child(self.numeric(Number::WrapAfter, p, cx))
                    // `Grid.ColumnSpan="2"` over the 120px label column and the `*` column, so the number box keeps the
                    // width of the Alignment box above it. The check box is left aligned in it.
                    .child(div().flex_grow(1.0).flex_shrink(1.0).flex_basis(px(130.0)).min_w_0().flex().child(auto_fill))
                .into_any_element(),
        ];
        tool_panel(p).p(px(16.0)).flex().flex_col().children(self.layout_rows.column(rows, 10.0, false, window.scale_factor()))
    }

    fn preview_panel(&self, p: &Palette) -> impl IntoElement {
        let mut body = div().size_full().relative();
        if let Some((image, w, h)) = self.preview.clone() {
            let (w, h) = (w as f32, h as f32);
            body = body.child(
                canvas(
                    |_, _, _| (),
                    move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                        let (x, y, bw, bh) = uniform_bounds(f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width), f32::from(bounds.size.height), w, h);
                        let target = Bounds::new(point(px(x), px(y)), size(px(bw), px(bh)));
                        let _ = window.paint_image(target, target, Corners::default(), image, 0, false);
                    },
                )
                .absolute()
                .inset_0(),
            );
        } else {
            body = body.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .child(icon(i::IMAGES, 46.0, p.text_secondary))
                    .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(s::ImageCombinerWindow_Add_at_least_two_images_to_preview))),
            );
        }
        tool_panel(p).p(px(16.0)).flex_1().min_h_0().overflow_hidden().child(body)
    }
}

/// Writes the options back where they came from (C# shares `ImageCombinerOptions` with the task settings): the
/// hotkey's own tools settings, or the default task settings.
fn save_options(task: &TaskSettings, options: &ImageCombinerOptions, cx: &mut App) {
    AppState::get_mut(cx).tools_owner_mut(task).set_image_combiner_options(options);
}

impl Render for ImageCombinerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let can_combine = combiner::can_combine(self.list.images.len(), self.busy);
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        div()
            .id("image-combiner")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(12.0))
                    .child(self.image_list(&p, window, cx))
                    .child(div().flex_1().min_w(px(OPTIONS_WIDTH)).min_h_0().flex().flex_col().gap(px(12.0)).child(self.layout_panel(&theme, window, cx)).child(self.preview_panel(&p))),
            )
            .child(
                div().flex().justify_end().child(
                    sharex_ui::a11y::name(sharex_ui::controls::button_frame("combine-run", &p, false, !can_combine), tr(s::ImageCombinerWindow_Combine_images))
                        .min_h(px(40.0))
                        .px(px(10.0))
                        .py(px(6.0))
                        .flex()
                        .items_center()
                        .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, can_combine, &p).rest))
                        .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::COMBINE, size, false, can_combine, &p), sharex_ui::fields::button_text_block(tr(s::ImageCombinerWindow_Combine_images), cx)))
                        .when(can_combine, |d| d.on_click(cx.listener(|this, _, _, cx| this.combine(cx)))),
                ),
            )
            .when(self.alignment_open, |d| {
                let e = cx.entity().downgrade();
                d.child(dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |w, cx| {
                    let _ = e.update(cx, |v, cx| {
                        sharex_ui::dismiss::closed_by_press("combine-alignment", w.mouse_position());
                        v.alignment_open = false;
                        cx.notify();
                    });
                }))
            })
            // `DragDrop.AllowDrop`: dropped files are added.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.add_files(paths.paths().to_vec(), window, cx);
            }))
            .children(crate::message_box::owner_blocker(window.window_handle(), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_map_to_the_tool() {
        let mut o = ImageCombinerOptions::default();
        assert_eq!(combine_options(&o), CombineOptions::default());
        o.orientation = ImageCombinerOrientation::Horizontal;
        o.alignment = ImageCombinerAlignment::RightOrBottom;
        o.space = -3;
        o.wrap_after = 4;
        let c = combine_options(&o);
        assert_eq!((c.orientation, c.alignment, c.space, c.wrap_after), (Orientation::Horizontal, Alignment::RightOrBottom, 0, 4));
    }

    #[test]
    fn alignment_labels_follow_the_orientation() {
        assert_eq!(alignment_items(ImageCombinerOrientation::Horizontal), ["Top", "Center", "Bottom"]);
        assert_eq!(alignment_items(ImageCombinerOrientation::Vertical), ["Left", "Center", "Right"]);
        assert_eq!(image_count_text(1), "1 image");
        assert_eq!(image_count_text(3), "3 images");
    }

    #[test]
    fn number_boxes_clamp_to_their_range() {
        assert_eq!(parse_number(" 12 "), Some(12));
        assert_eq!(parse_number("-5"), Some(0));
        assert_eq!(parse_number("5000"), Some(1000));
        assert_eq!(parse_number("2.6"), Some(3));
        assert_eq!(parse_number("x"), None);
    }

    #[test]
    fn the_preview_scales_up_and_down_to_fit() {
        assert_eq!(uniform_bounds(0.0, 0.0, 200.0, 100.0, 50.0, 50.0), (50.0, 0.0, 100.0, 100.0));
        assert_eq!(uniform_bounds(10.0, 10.0, 100.0, 100.0, 400.0, 200.0), (10.0, 35.0, 100.0, 50.0));
    }

    #[test]
    fn moving_keeps_the_moved_image_selected() {
        let dir = sharex_test_support::temp_dir("image-combiner");
        let files: Vec<PathBuf> = ["a.png", "b.png", "c.png"].iter().map(|n| {
            let f = dir.join(n);
            std::fs::write(&f, b"x").unwrap();
            f
        }).collect();
        let mut list = ImageList::default();
        list.add(files.clone());
        list.clear_selection();
        assert!(!list.can_move(-1) && !list.can_move(1) && !list.can_remove());
        list.click(1, false, false);
        assert!(list.can_move(-1) && list.can_move(1));
        assert!(list.move_primary(-1));
        assert_eq!(list.images, vec![files[1].clone(), files[0].clone(), files[2].clone()]);
        assert_eq!(list.primary, Some(0));
        assert!(!list.can_move(-1));
        assert!(!list.move_primary(-1));
    }
}
