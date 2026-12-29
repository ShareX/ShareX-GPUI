//! Pin to screen options (`ShareX.Tools/Tools/PinToScreen/PinToScreenOptionsWindow.axaml`): size and opacity,
//! placement, appearance and the minimized preview of a pinned image, saved with Save and dropped with Cancel.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, size, App, AppContext, ClickEvent, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, WindowBounds,
};
use sharex_core::settings::task::PinToScreenOptions;
use sharex_core::ContentAlignment;
use sharex_l10n::{tools as t, tr};
use sharex_theme::Palette;
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerKind};
use sharex_ui::dismiss::{popup_closed_by, Align, Hanging};
use sharex_ui::form::SpinKeys as _;
use sharex_ui::text_undo::SetText as _;

/// The border and background colors' picker: a bare `ColorView` in a `Button.Flyout`
/// (`PinToScreenOptionsWindow.axaml:82`, `:89`). `ColorView` has alpha and no eyedropper.
const COLOR_PICKER: ColorPickerKind = ColorPickerKind::FlyoutView;
use sharex_ui::controls::disabled_foreground;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::{dialog, fields, form, hsla, Theme};
use std::rc::Rc;

/// A `NumericUpDown` of the window, with its range and format (`FormatString`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    InitialScale,
    ScaleStep,
    InitialOpacity,
    OpacityStep,
    PlacementOffset,
    BorderSize,
    MinimizeWidth,
    MinimizeHeight,
}

impl Field {
    pub const ALL: [Field; 8] = [
        Field::InitialScale,
        Field::ScaleStep,
        Field::InitialOpacity,
        Field::OpacityStep,
        Field::PlacementOffset,
        Field::BorderSize,
        Field::MinimizeWidth,
        Field::MinimizeHeight,
    ];

    /// `Minimum` and `Maximum`.
    pub fn range(self) -> (i32, i32) {
        match self {
            Field::InitialScale => (20, 500),
            Field::ScaleStep => (1, 100),
            Field::InitialOpacity => (10, 100),
            Field::OpacityStep => (1, 90),
            Field::PlacementOffset => (0, 300),
            Field::BorderSize => (1, 30),
            Field::MinimizeWidth | Field::MinimizeHeight => (1, 1000),
        }
    }

    /// `FormatString`: `0'%'`, `0' px'` or `0`.
    pub fn suffix(self) -> &'static str {
        match self {
            Field::InitialScale | Field::ScaleStep | Field::InitialOpacity | Field::OpacityStep => "%",
            Field::PlacementOffset | Field::BorderSize => " px",
            Field::MinimizeWidth | Field::MinimizeHeight => "",
        }
    }

    /// The label in front of the box, which names it for screen readers (D034); both preview size boxes share theirs.
    fn label(self) -> &'static str {
        tr(match self {
            Field::InitialScale => t::PinToScreenOptionsWindow_Initial_scale,
            Field::ScaleStep => t::PinToScreenOptionsWindow_Scale_step,
            Field::InitialOpacity => t::PinToScreenOptionsWindow_Initial_opacity,
            Field::OpacityStep => t::PinToScreenOptionsWindow_Opacity_step,
            Field::PlacementOffset => t::PinToScreenOptionsWindow_Screen_edge_offset,
            Field::BorderSize => t::PinToScreenOptionsWindow_Border_size,
            Field::MinimizeWidth | Field::MinimizeHeight => t::PinToScreenOptionsWindow_Preview_size,
        })
    }

    /// `ShowButtonSpinner="False"` on the preview size.
    fn spinner(self) -> bool {
        !matches!(self, Field::MinimizeWidth | Field::MinimizeHeight)
    }

    fn get(self, o: &PinToScreenOptions) -> i32 {
        match self {
            Field::InitialScale => o.initial_scale,
            Field::ScaleStep => o.scale_step,
            Field::InitialOpacity => o.initial_opacity,
            Field::OpacityStep => o.opacity_step,
            Field::PlacementOffset => o.placement_offset,
            Field::BorderSize => o.border_size,
            Field::MinimizeWidth => o.minimize_size.width,
            Field::MinimizeHeight => o.minimize_size.height,
        }
    }

    fn set(self, o: &mut PinToScreenOptions, v: i32) {
        match self {
            Field::InitialScale => o.initial_scale = v,
            Field::ScaleStep => o.scale_step = v,
            Field::InitialOpacity => o.initial_opacity = v,
            Field::OpacityStep => o.opacity_step = v,
            Field::PlacementOffset => o.placement_offset = v,
            Field::BorderSize => o.border_size = v,
            Field::MinimizeWidth => o.minimize_size.width = v,
            Field::MinimizeHeight => o.minimize_size.height = v,
        }
    }

    /// The text the box shows for `v`.
    pub fn format(self, v: i32) -> String {
        format!("{v}{}", self.suffix())
    }

    /// A typed value: the number at the start of the text (its suffix may be there or not), rounded and kept in
    /// range; `None` when there is no number, so the box keeps its last value.
    pub fn parse(self, text: &str) -> Option<i32> {
        let text = text.trim();
        let end = text.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+')).unwrap_or(text.len());
        let value = text[..end].parse::<f64>().ok().filter(|v| v.is_finite())?;
        let (min, max) = self.range();
        Some((value.round() as i64).clamp(min as i64, max as i64) as i32)
    }
}

/// `PinToScreenOptionsViewModel.Placements`, in their order.
pub fn placement_name(p: ContentAlignment) -> &'static str {
    use ContentAlignment::*;
    tr(match p {
        TopLeft => t::PinToScreenOptionsViewModel_Top_left,
        TopCenter => t::PinToScreenOptionsViewModel_Top_center,
        TopRight => t::PinToScreenOptionsViewModel_Top_right,
        MiddleLeft => t::PinToScreenOptionsViewModel_Middle_left,
        MiddleCenter => t::PinToScreenOptionsViewModel_Center,
        MiddleRight => t::PinToScreenOptionsViewModel_Middle_right,
        BottomLeft => t::PinToScreenOptionsViewModel_Bottom_left,
        BottomCenter => t::PinToScreenOptionsViewModel_Bottom_center,
        BottomRight => t::PinToScreenOptionsViewModel_Bottom_right,
    })
}

type OnSave = Rc<dyn Fn(PinToScreenOptions, &mut App)>;

/// Opens the options window for `options`, above `owner` (the pinned image, which may be always on top) and centred on
/// it (`CenterOwner`; `owner_rect` in desktop pixels, on the display `display`); Save hands the changed options to
/// `on_save`. The task gives the window once it is open, or `None` when it could not open (logged); GPUI opens it
/// asynchronously.
pub fn show(
    options: PinToScreenOptions,
    owner: Option<crate::platform::Owner>,
    owner_rect: Option<(i32, i32, i32, i32)>,
    display: Option<gpui::DisplayId>,
    on_save: impl Fn(PinToScreenOptions, &mut App) + 'static,
    cx: &mut App,
) -> gpui::Task<Option<gpui::AnyWindowHandle>> {
    // 760x560, MinWidth 700, MinHeight 520, CenterOwner: on X11 too, where it is placed before it is mapped, as Avalonia
    // places it there (#1168, #1223).
    let bounds = sharex_ui::window_place::centered_on_owner(owner_rect, display, size(px(760.0), px(560.0)), cx);
    let title = SharedString::from(tr(t::PinToScreenOptionsWindow_ShareX_Pin_to_Screen_options));
    let window_options = gpui::WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(700.0), px(520.0))),
        is_resizable: true,
        // `ShowDialog(this)`: modal, and transient for the pin before it is mapped on X11, where a tiling window
        // manager would tile it otherwise (#1184). The pin has the keyboard: its gear was just clicked.
        kind: sharex_ui::native::owned_dialog_kind(),
        display_id: display,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let on_save: OnSave = Rc::new(on_save);
    let opened = cx.open_window(window_options, move |window, cx| {
        window.set_window_title(&title);
        if let Some(owner) = owner {
            crate::platform::set_owner(window, owner);
        }
        cx.new(|cx| OptionsWindow::new(options, on_save, window, cx))
    });
    cx.spawn(async move |_| opened.await.map(Into::into).map_err(|e| log::error!("opening the Pin to screen options failed: {e:#}")).ok())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorTarget {
    Border,
    Background,
}

struct OptionsWindow {
    options: PinToScreenOptions,
    on_save: OnSave,
    inputs: Vec<(Field, Entity<InputState>)>,
    placement_open: bool,
    picker: Option<(ColorTarget, Entity<ColorPicker>, Subscription)>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl OptionsWindow {
    fn new(options: PinToScreenOptions, on_save: OnSave, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut inputs = Vec::new();
        let mut subscriptions = Vec::new();
        for field in Field::ALL {
            let text = field.format(field.get(&options));
            let state = cx.new(|cx| InputState::new(window, cx).default_value(text));
            sharex_ui::text_undo::number_box(&state, cx);
            subscriptions.push(cx.subscribe_in(&state, window, move |this: &mut Self, state, e: &InputEvent, window, cx| this.field_event(field, state, e, window, cx)));
            inputs.push((field, state));
        }
        Self { options, on_save, inputs, placement_open: false, picker: None, focus: sharex_ui::focus::initial_focus(window, cx), _subscriptions: subscriptions }
    }

    fn input(&self, field: Field) -> &Entity<InputState> {
        &self.inputs.iter().find(|(f, _)| *f == field).expect("every field has a box").1
    }

    /// A number takes effect as it is typed; on Enter or leaving the box the text shows the value in use again, as
    /// `NumericUpDown` does when it commits.
    fn field_event(&mut self, field: Field, state: &Entity<InputState>, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            InputEvent::Change => {
                if let Some(v) = field.parse(&state.read(cx).value()) {
                    field.set(&mut self.options, v);
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let text = field.format(field.get(&self.options));
                state.set_text_if_changed(text, window, cx);
            }
            _ => {}
        }
    }

    fn step(&mut self, field: Field, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        let (min, max) = field.range();
        let v = (field.get(&self.options) + delta).clamp(min, max);
        field.set(&mut self.options, v);
        let text = field.format(v);
        self.input(field).clone().set_text(text, window, cx);
        cx.notify();
    }

    fn toggle_picker(&mut self, target: ColorTarget, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = if target == ColorTarget::Border { "pin-border-color" } else { "pin-background-color" };
        if sharex_ui::dismiss::just_closed(key, e) {
            return;
        }
        self.placement_open = false;
        if let Some((open, _, _)) = self.picker.take()
            && open == target
        {
            cx.notify();
            return;
        }
        let color = if target == ColorTarget::Border { self.options.border_color.0 } else { self.options.background_color.0 };
        let picker = cx.new(|cx| ColorPicker::new(color, window, cx).kind(COLOR_PICKER, window, cx));
        let subscription = cx.subscribe_in(&picker, window, move |this: &mut Self, _, e: &ColorPickerEvent, _, cx| {
            if let ColorPickerEvent::Changed(c) = *e {
                match target {
                    ColorTarget::Border => this.options.border_color.0 = c,
                    ColorTarget::Background => this.options.background_color.0 = c,
                }
                cx.notify();
            }
        });
        self.picker = Some((target, picker, subscription));
        cx.notify();
    }

    /// `SaveCommand`: the boxes' values, kept in range.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut options = self.options.clone();
        for field in Field::ALL {
            let (min, max) = field.range();
            let v = field.get(&options).clamp(min, max);
            field.set(&mut options, v);
        }
        (self.on_save)(options, cx);
        window.remove_window();
    }

    /// A `NumericUpDown` (height 40): the number box, with the two spinner buttons side by side on the right.
    fn numeric(&self, field: Field, enabled: bool, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let state = self.input(field).clone();
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let ((min, max), value) = (field.range(), field.get(&self.options));
        let (can_up, can_down) = (enabled && value < max, enabled && value > min);
        let step = |delta: i32| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step(field, delta, window, cx));
        sharex_ui::focus::skip_input(&state, !enabled, cx);
        form::text_box_frame(enabled, p)
            .flex_1()
            .min_w_0()
            .h(px(40.0))
            .pl(px(8.0))
            .flex()
            .items_center()
            .child(div().flex_1().min_w_0().when(field.spinner(), |d| d.mr(px(6.0))).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&state).appearance(false).px_0(), field.label()).disabled(!enabled), &state)))
            .spin_keys(&state, can_up.then(|| step(1)), can_down.then(|| step(-1)))
            .when(field.spinner(), |d| {
                // The spinner reaches the frame's right border.
                d.pr(px(0.0)).child(
                    sharex_ui::text_menu::keeps_press(div().h_full().flex())
                        .child(form::spin_button(SharedString::from(format!("pin-{field:?}-up")), true, can_up, p, step(1)))
                        .child(form::spin_button(SharedString::from(format!("pin-{field:?}-down")), false, can_down, p, step(-1))),
                )
            })
            .when(!field.spinner(), |d| d.pr(px(8.0)))
            .into_any_element()
    }

    /// A color `Button` (width 40, padding 4) showing the color in a 20x20 swatch, radius 3, with a 1px border; the
    /// color picker opens under it.
    fn color_button(&self, target: ColorTarget, enabled: bool, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (id, color, tip) = match target {
            ColorTarget::Border => ("pin-border-color", self.options.border_color.0, tr(t::PinToScreenOptionsWindow_Border_color)),
            ColorTarget::Background => ("pin-background-color", self.options.background_color.0, tr(t::PinToScreenOptionsWindow_Background_color)),
        };
        // Named after its tooltip.
        let button = sharex_ui::a11y::name(sharex_ui::controls::button_frame(id, p, false, !enabled), tip)
            .w(px(40.0))
            .h(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(20.0)).rounded(px(3.0)).scaled_border(1.0).border_color(hsla(p.border)).bg(hsla(color)))
            .button_tip_if_enabled(enabled, tip)
            .when(enabled, |d| d.on_click(cx.listener(move |this, e, window, cx| this.toggle_picker(target, e, window, cx))));
        let mut el = div().relative().flex_none().child(button);
        if let Some((open, picker, _)) = &self.picker
            && *open == target
        {
            // No dismiss layer closes it, so a press the window cannot see closes it here.
            let view = cx.entity().downgrade();
            el = el.child(Hanging::below(40.0, Align::Right).place(crate::tool_style::flyout_box(id, picker.clone(), p), |placed| {
                popup_closed_by(placed, move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.picker = None;
                        cx.notify();
                    });
                })
                .with_priority(3)
            }));
        }
        el.into_any_element()
    }

    fn placement_combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let names: Vec<SharedString> = ContentAlignment::ALL.iter().map(|a| SharedString::from(placement_name(*a))).collect();
        let selected = self.options.placement.index();
        let select = std::rc::Rc::new(fields::by_value(cx, |this: &mut Self, index: usize, _, cx| {
            this.placement_open = false;
            if let Some(a) = ContentAlignment::ALL.get(index) {
                this.options.placement = *a;
            }
            cx.notify();
        }));
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            if open {
                this.picker = None;
            }
            this.placement_open = open;
            cx.notify();
        });
        let nav = combo::state("pin-placement", window, cx);
        let keys = ComboKeys::new(self.placement_open, names.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let trigger = sharex_ui::a11y::name(fields::combo("pin-placement", names.get(selected).cloned(), "", true, p), tr(t::PinToScreenOptionsWindow_Default_position)).w_full().on_click(cx.listener(|this, e, _, cx| {
            if sharex_ui::dismiss::just_closed("pin-placement", e) {
                return;
            }
            this.picker = None;
            this.placement_open = !this.placement_open;
            cx.notify();
        }));
        let mut el = div().relative().flex_1().child(combo::keyboard(trigger, &nav, keys, p, window, cx));
        if self.placement_open {
            let list = form::combo_list("pin-placement-list", names, selected, 180.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }
}

/// `Border.tool-panel`: the panel background, a 1px border, radius 4 and padding 12; rows 10 apart.
fn tool_panel(heading: &'static str, p: &Palette) -> gpui::Div {
    crate::tool_style::panel(p)
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(div().text_size(px(15.0)).text_color(hsla(p.text)).child(heading))
}

/// A `150,*` row: the `row-label` and its control, 10 apart.
fn row(label: &'static str, control: impl IntoElement, p: &Palette) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(div().w(px(150.0)).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(label))
        .child(control)
}

/// A `*,Auto` row (MinHeight 30) of normal text and a `ToggleSwitch` without its On and Off text.
fn switch_row(id: &'static str, label: &'static str, on: bool, p: &Palette, on_toggle: impl Fn(&mut OptionsWindow, &mut Context<OptionsWindow>) + 'static, cx: &mut Context<OptionsWindow>) -> gpui::Div {
    form::switch_row(
        id,
        label,
        on,
        true,
        p,
        cx.listener(move |this, _, _, cx| {
            on_toggle(this, cx);
            cx.notify();
        }),
    )
}

impl Render for OptionsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let o = self.options.clone();

        let size_and_opacity = tool_panel(tr(t::PinToScreenOptionsWindow_Size_and_opacity), &p)
            .child(row(tr(t::PinToScreenOptionsWindow_Initial_scale), self.numeric(Field::InitialScale, true, &p, cx), &p))
            .child(row(tr(t::PinToScreenOptionsWindow_Scale_step), self.numeric(Field::ScaleStep, true, &p, cx), &p))
            .child(row(tr(t::PinToScreenOptionsWindow_Initial_opacity), self.numeric(Field::InitialOpacity, true, &p, cx), &p))
            .child(row(tr(t::PinToScreenOptionsWindow_Opacity_step), self.numeric(Field::OpacityStep, true, &p, cx), &p))
            .child(switch_row("pin-high-quality", tr(t::PinToScreenOptionsWindow_High_quality_scaling), o.high_quality_scale, &p, |this, _| {
                this.options.high_quality_scale = !this.options.high_quality_scale
            }, cx));
        let placement = tool_panel(tr(t::PinToScreenOptionsWindow_Placement), &p)
            .child(row(tr(t::PinToScreenOptionsWindow_Default_position), self.placement_combo(&p, window, cx), &p))
            .child(row(tr(t::PinToScreenOptionsWindow_Screen_edge_offset), self.numeric(Field::PlacementOffset, true, &p, cx), &p))
            .child(switch_row("pin-keep-center", tr(t::PinToScreenOptionsWindow_Keep_center_while_resizing), o.keep_center_location, &p, |this, _| {
                this.options.keep_center_location = !this.options.keep_center_location
            }, cx));
        let appearance = tool_panel(tr(t::PinToScreenOptionsWindow_Appearance), &p)
            .child(switch_row("pin-top-most", tr(t::PinToScreenOptionsWindow_Always_on_top), o.top_most, &p, |this, _| this.options.top_most = !this.options.top_most, cx))
            .child(switch_row("pin-shadow", tr(t::PinToScreenOptionsWindow_Window_shadow), o.shadow, &p, |this, _| this.options.shadow = !this.options.shadow, cx))
            .child(switch_row("pin-border", tr(t::PinToScreenOptionsWindow_Image_border), o.border, &p, |this, _| {
                this.options.border = !this.options.border;
                if !this.options.border && this.picker.as_ref().is_some_and(|(t, _, _)| *t == ColorTarget::Border) {
                    this.picker = None;
                }
            }, cx))
            .child(
                // `IsEnabled="{Binding Border}"`: the whole row is disabled without a border.
                row(tr(t::PinToScreenOptionsWindow_Border_size), self.numeric(Field::BorderSize, o.border, &p, cx), &p)
                    .when(!o.border, |d| d.text_color(hsla(disabled_foreground(&p))))
                    .child(self.color_button(ColorTarget::Border, o.border, &p, cx)),
            )
            .child(row(tr(t::PinToScreenOptionsWindow_Background_color), div().flex_1(), &p).child(self.color_button(ColorTarget::Background, true, &p, cx)));
        let preview = tool_panel(tr(t::PinToScreenOptionsWindow_Minimized_preview), &p).child(
            // `150,*,Auto,*`, 8 apart.
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().w(px(150.0)).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(t::PinToScreenOptionsWindow_Preview_size)))
                .child(self.numeric(Field::MinimizeWidth, true, &p, cx))
                .child(div().font_weight(FontWeight::NORMAL).child("×"))
                .child(self.numeric(Field::MinimizeHeight, true, &p, cx)),
        );

        div()
            .id("pin-to-screen-options")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .child(
                // Margin 16; rows `*,Auto` 12 apart; the columns `*,*` 12 apart, each a stack 12 apart.
                div()
                    .size_full()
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
                            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(12.0)).child(size_and_opacity).child(placement))
                            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(12.0)).child(appearance).child(preview)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .mt(px(4.0))
                                    .font_weight(FontWeight::NORMAL)
                                    .child(tr(t::PinToScreenOptionsWindow_Mouse_wheel_changes_scale_Ctrl_mouse_wheel_changes_opacity)),
                            )
                            .child(sharex_ui::a11y::name(dialog::button("pin-options-save", &p), tr(t::PinToScreenOptionsWindow_Save)).child(tr(t::PinToScreenOptionsWindow_Save)).on_click(cx.listener(|this, _, window, cx| this.save(window, cx))))
                            .child(sharex_ui::a11y::name(dialog::button("pin-options-cancel", &p), tr(t::PinToScreenOptionsWindow_Cancel)).child(tr(t::PinToScreenOptionsWindow_Cancel)).on_click(|_, window, _| window.remove_window())),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_picker_has_alpha_and_no_eyedropper() {
        // #1069: `ColorView` has no eyedropper, and this window ignores `PickFromScreen`.
        assert!(COLOR_PICKER.has_alpha() && !COLOR_PICKER.has_eyedropper() && COLOR_PICKER.in_button_flyout());
    }

    #[test]
    fn each_number_box_is_named_after_its_label() {
        assert_eq!(Field::InitialScale.label(), tr(t::PinToScreenOptionsWindow_Initial_scale));
        assert_eq!(Field::PlacementOffset.label(), tr(t::PinToScreenOptionsWindow_Screen_edge_offset));
        // The two preview size boxes share the row's label.
        assert_eq!(Field::MinimizeWidth.label(), Field::MinimizeHeight.label());
        assert!(Field::ALL.iter().all(|f| !f.label().is_empty()));
    }

    #[test]
    fn boxes_show_their_format_and_read_typed_numbers() {
        assert_eq!(Field::InitialScale.format(150), "150%");
        assert_eq!(Field::BorderSize.format(2), "2 px");
        assert_eq!(Field::MinimizeWidth.format(100), "100");
        assert_eq!(Field::InitialScale.parse("150%"), Some(150));
        assert_eq!(Field::InitialScale.parse(" 75 "), Some(75));
        assert_eq!(Field::BorderSize.parse("4 px"), Some(4));
        assert_eq!(Field::OpacityStep.parse("12.6"), Some(13));
        assert_eq!(Field::InitialScale.parse("abc"), None);
        assert_eq!(Field::InitialScale.parse(""), None);
    }

    #[test]
    fn typed_numbers_stay_in_range() {
        assert_eq!(Field::InitialScale.parse("5"), Some(20));
        assert_eq!(Field::InitialScale.parse("900%"), Some(500));
        assert_eq!(Field::OpacityStep.parse("95"), Some(90));
        assert_eq!(Field::PlacementOffset.parse("-3"), Some(0));
        assert_eq!(Field::MinimizeHeight.parse("5000"), Some(1000));
    }

    #[test]
    fn every_field_reads_and_writes_its_option() {
        let mut o = PinToScreenOptions::default();
        for (n, field) in Field::ALL.into_iter().enumerate() {
            field.set(&mut o, 40 + n as i32);
        }
        for (n, field) in Field::ALL.into_iter().enumerate() {
            assert_eq!(field.get(&o), 40 + n as i32, "{field:?}");
        }
        assert_eq!(placement_name(ContentAlignment::MiddleCenter), tr(t::PinToScreenOptionsViewModel_Center));
    }
}
