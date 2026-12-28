//! The icon pack prompt (`ShareX/Presentation/IconPackPrompt`): asks once which icon pack to use, showing a few icons
//! from each. It shows over the main window while `ShowIconPackPrompt` is on (never with `-sandbox`), the first time
//! the main window opens in a run: at once, or after a silent start when the user first opens it. Picking a card
//! applies the pack at once, so the windows behind it change too. Continue or closing it turns `ShowIconPackPrompt`
//! off and saves.
//!
//! A new settings file never shows it: the start screen comes first and turns it off. It shows for a settings file
//! that had the start screen turned off before this prompt existed, which reads `ShowIconPackPrompt` as on.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::start_screen::{icon_pack, primary_button, set_icon_pack};
use sharex_ui::size_to_content::{fit_to_content, text_block, text_block_line, Fit, Placement};
use crate::state::AppState;
use gpui::{
    div, prelude::FluentBuilder, px, size, App, AppContext, Context, FocusHandle, FontWeight, Global,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_core::settings::ApplicationConfig;
use sharex_icons::{app as i, sidebar, IconPack};
use sharex_l10n::{main as m, tr};
use sharex_theme::Palette;
use sharex_ui::{hsla, icon, Theme};
use std::cell::RefCell;
use std::rc::Rc;

/// `IconPackPromptWindow.PreviewIcons`: main menu commands that look clearly different in the two packs.
pub const PREVIEW_ICONS: [&str; 8] = [i::REGION, i::SCREEN_RECORDING, i::IMAGE_UPLOAD, i::IMAGE_EDITOR, i::CLIPBOARD, i::HISTORY, i::SCREEN_COLOR_PICKER, i::SETTINGS];
/// The Vivid pack's, which are pictures of its own.
const VIVID_PREVIEW_ICONS: [&str; 8] = [sidebar::CAPTURE, sidebar::TOOLS, sidebar::UPLOAD, sidebar::AFTER_CAPTURE_TASKS, sidebar::SCREENSHOTS_FOLDER, sidebar::HISTORY, sidebar::STATS, sidebar::APPLICATION_SETTINGS];
/// The window's width: 620 in C#, whose two cards are as wide as the three here.
const WIDTH: f32 = 918.0;

/// Whether the prompt is wanted on this run (`ShowOnceWithMainWindow`: `ShowIconPackPrompt && !StartupOptions.Sandbox`).
pub fn should_show(config: &ApplicationConfig, sandbox: bool) -> bool {
    config.show_icon_pack_prompt && !sandbox
}

/// `IconPackPromptWindow.OnClosed`: the prompt is not shown again.
pub fn finish(config: &mut ApplicationConfig) {
    config.show_icon_pack_prompt = false;
}

/// Waiting for the main window to open (a silent start), so the prompt can show over it.
#[derive(Default)]
struct Pending(bool);
impl Global for Pending {}

/// `ShowOnceWithMainWindow`, at startup: shows the prompt over the main window if it is open, otherwise waits until it
/// first opens.
pub fn show_once_with_main_window(cx: &mut App) {
    let state = AppState::get(cx);
    if !should_show(&state.config, state.paths.sandbox) {
        return;
    }
    // At once, before the command line opens its windows, as `ShowOnceWithMainWindow` runs before
    // `ExecuteInitialAsync`.
    if crate::main_window::is_open(cx) {
        show(cx);
    } else {
        cx.set_global(Pending(true));
    }
}

/// The main window just opened: shows the prompt if it was waiting for that.
pub fn main_window_opened(cx: &mut App) {
    if cx.try_global::<Pending>().is_some_and(|p| p.0) {
        cx.set_global(Pending(false));
        cx.defer(show);
    }
}

/// Opens the prompt over the main window, if it is still wanted.
fn show(cx: &mut App) {
    if !AppState::get(cx).config.show_icon_pack_prompt {
        return;
    }
    let owner = crate::main_window::owner(cx);
    // The height follows the content once it is laid out, centred over the main window.
    let display = crate::main_window::visible_display(cx);
    let bounds = sharex_ui::window_place::centered_on_owner(owner.and_then(|(_, rect)| rect), display, size(px(WIDTH), px(400.0)), cx);
    let title = SharedString::from(tr(m::IconPackPrompt_Title));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        is_resizable: false,
        display_id: display,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        if let Some((Some(owner), _)) = owner {
            // `Show(owner)`: not modal, so the main window can still be closed or minimised.
            crate::platform::set_modeless_owner(window, owner);
        }
        window.on_window_should_close(cx, |_, cx| {
            close(cx);
            true
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.new(|_| IconPackPrompt { focus, fit: Rc::default(), owner_rect: owner.and_then(|(_, r)| r) })
    });
    sharex_ui::open_detached(opened, "icon pack prompt", cx);
}

/// `OnClosed`: turns the prompt off and saves. Then the question about the C# app's registrations, which waits for
/// this prompt so the two don't open at once (#1764).
fn close(cx: &mut App) {
    let state = AppState::get_mut(cx);
    if state.config.show_icon_pack_prompt {
        finish(&mut state.config);
        state.save();
        cx.defer(crate::csharp_takeover::offer_once);
    }
}

pub struct IconPackPrompt {
    focus: FocusHandle,
    fit: Rc<RefCell<Fit>>,
    owner_rect: Option<(i32, i32, i32, i32)>,
}

impl IconPackPrompt {
    fn continue_(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        close(cx);
        window.remove_window();
    }

    /// `SelectPack`: applies the pack at once.
    fn select(&mut self, pack: IconPack, cx: &mut Context<Self>) {
        if set_icon_pack(&mut AppState::get_mut(cx).config.theme_options, pack) {
            crate::apply_theme(cx);
        }
        cx.notify();
    }

    /// `Button.pack-card`: the panel color, a 2px border (`Accent.Border` when selected) with radius 10 and padding 12;
    /// the preview of eight icons from the pack, the pack's name with a check when selected, and its description.
    fn card(&self, pack: IconPack, selected: bool, p: &Palette, scale: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lh = Theme::get(cx).line_height;
        let title = crate::start_screen::icon_pack_label(pack);
        let (id, description) = match pack {
            IconPack::Modern => ("pack-modern", m::IconPackPrompt_ModernDescription),
            IconPack::Vivid => ("pack-vivid", m::IconPackPrompt_VividDescription),
            IconPack::Legacy => ("pack-legacy", m::IconPackPrompt_LegacyDescription),
        };
        let hover = hsla(p.control_background_hover);
        // `Border.preview`: `Background.Main`, radius 8, padding 10,12; a 4-column `UniformGrid` of 22px icons with a
        // 6px margin above and below, centred in their cells. `MeasureCore` rounds the icon's size up and its margin to
        // the nearest device pixel on their own (#1436): at 125% the icon is 28 device pixels (27.5 up) and each margin
        // 8 (7.5 to even), so the rows are 44 apart where 34 logical pixels would be 42.5, and the icon is drawn 28 high.
        let (cell_icon, cell_margin) = (sharex_ui::layout_round::round_up(22.0, scale), sharex_ui::layout_round::round(6.0, scale));
        let preview = div().bg(hsla(p.background_main)).rounded(px(8.0)).px(px(10.0)).py(px(sharex_ui::layout_round::round(12.0, scale))).flex().flex_wrap().children(
            // The Vivid pictures are 24px, as they are made for, in cells as high as the others'.
            if pack == IconPack::Vivid { VIVID_PREVIEW_ICONS.map(|key| (key, 24.0)) } else { PREVIEW_ICONS.map(|key| (key, cell_icon)) }
                .map(|(key, size)| div().w_1_4().h(px(cell_icon + 2.0 * cell_margin)).flex().items_center().justify_center().child(icon(key, size, p.text).pack(pack))),
        );
        // `StackPanel Spacing="10"`: each child's origin from the unrounded sum of the sizes before it (#1436), which are
        // fixed: the preview (its padding and two rows) and the title's row (the 15px line; the 18px check is shorter).
        let preview_height = 2.0 * sharex_ui::layout_round::round(12.0, scale) + 2.0 * (cell_icon + 2.0 * cell_margin);
        let title_height = text_block_line(15.0, lh).max(if selected { sharex_ui::layout_round::round_up(18.0, scale) } else { 0.0 });
        let (gaps, _) = sharex_ui::layout_round::stack(&[preview_height, title_height, text_block_line(12.0, lh)], 10.0, scale);
        // A `Button` named after the pack, as `ModernCard` and `LegacyCard` are, with the description read after it.
        sharex_ui::a11y::button(div().id(id), title)
            .aria_description(tr(description))
            .flex_1()
            .min_w_0()
            .bg(hsla(p.background_panel))
            .scaled_border(2.0)
            .border_color(hsla(if selected { p.accent_border } else { p.border }))
            .rounded(px(10.0))
            .p(px(12.0))
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .flex()
            .flex_col()
            .child(preview)
            .child(
                div()
                    .mt(px(gaps[0]))
                    .flex()
                    .items_center()
                    .child(text_block(15.0, lh).flex_1().text_color(hsla(p.text_secondary)).child(title))
                    .when(selected, |d| d.child(icon(i::CIRCLE_CHECK, 18.0, p.accent_icon))),
            )
            .child(text_block(12.0, lh).mt(px(gaps[1])).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(description)))
            .on_click(cx.listener(move |this, _, _, cx| this.select(pack, cx)))
            // `ModernCard` and `LegacyCard` are `Button`s: tab stops, and Enter or Space picks the pack.
            .map(|d| sharex_ui::focus::tab_stop(d, true, p))
    }
}

impl Render for IconPackPrompt {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let pack = icon_pack(&AppState::get(cx).config.theme_options);
        let placement = Placement::CenterOwner(self.owner_rect);
        let lh = theme.line_height;

        // The header (`Background.Toolbar`, padding 18,14): the theme icon in a 40px panel-colored square with radius
        // 8, the 19px title in `Text` and the subtitle (`StackPanel Spacing="2"`). As Avalonia rounds them (#1436): the
        // paddings to the nearest device pixel (halves to even, 18 at 125%), the subtitle's origin from the unrounded
        // sum and the stack's height up, so the header is 93 device pixels high at 125% and 109 at 150%.
        let scale = window.scale_factor();
        let (stack_gaps, stack_height) = sharex_ui::layout_round::stack(&[text_block_line(19.0, lh), text_block_line(13.0, lh)], 2.0, scale);
        let header = div()
            .bg(hsla(p.background_toolbar))
            .px(px(sharex_ui::layout_round::round(18.0, scale)))
            .py(px(sharex_ui::layout_round::round(14.0, scale)))
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(div().size(px(40.0)).flex_none().rounded(px(8.0)).bg(hsla(p.background_panel)).flex().items_center().justify_center().child(icon(i::THEME, 20.0, p.accent_icon)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(stack_height))
                    .flex()
                    .flex_col()
                    .child(text_block(19.0, lh).text_color(hsla(p.text)).child(tr(m::IconPackPrompt_Title)))
                    .child(text_block(13.0, lh).mt(px(stack_gaps[0])).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(tr(m::IconPackPrompt_Subtitle)))),
            );
        let cards = div()
            .mx(px(18.0))
            .mt(px(16.0))
            .flex()
            .gap(px(12.0))
            .children(IconPack::ALL.map(|card| self.card(card, pack == card, &p, scale, cx)));
        let footer = div()
            .mx(px(18.0))
            .mt(px(16.0))
            .mb(px(18.0))
            .flex()
            .items_center()
            .gap(px(16.0))
            .child(text_block(11.0, lh).flex_1().min_w_0().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(tr(m::IconPackPrompt_ChangeLater))))
            // `MinHeight="38"`, but the app `Button` style fixes the height at 40.
            .child(primary_button("pack-continue", tr(m::AfterCaptureWindow_Continue), 8.0, 40.0, 20.0, 6.0, &p).on_click(cx.listener(|this, _, window, cx| this.continue_(window, cx))));

        div()
            .id("icon-pack-prompt")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            // `IsDefault="True"`: Enter presses Continue.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "enter" {
                    cx.stop_propagation();
                    this.continue_(window, cx);
                }
            }))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(fit_to_content(self.fit.clone(), placement))
                    .child(header)
                    .child(cards)
                    .child(footer),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_once_unless_the_start_screen_ran() {
        let mut c = ApplicationConfig::default();
        assert!(should_show(&c, false));
        assert!(!should_show(&c, true), "never in the sandbox");
        finish(&mut c);
        assert!(!should_show(&c, false));
        // The start screen turns it off too.
        let mut c = ApplicationConfig::default();
        crate::start_screen::finish(&mut c);
        assert!(!should_show(&c, false));
        // A settings file from before the prompt: the start screen was done, the prompt field is missing.
        let c: ApplicationConfig = serde_json::from_str(r#"{"ShowStartScreen":false}"#).unwrap();
        assert!(!crate::start_screen::should_show(&c, false));
        assert!(should_show(&c, false));
    }

    #[test]
    fn preview_icons_exist_in_every_pack() {
        for key in PREVIEW_ICONS {
            assert!(sharex_icons::svg_source(key, IconPack::Modern, false).is_some(), "{key}");
            assert!(sharex_icons::svg_source(key, IconPack::Legacy, false).is_some(), "{key}");
        }
        for key in VIVID_PREVIEW_ICONS {
            assert!(sharex_icons::svg_source(key, IconPack::Vivid, false).is_some(), "{key}");
        }
        // They look different in the two packs.
        assert!(PREVIEW_ICONS.iter().filter(|k| sharex_icons::svg_source(k, IconPack::Modern, false) != sharex_icons::svg_source(k, IconPack::Legacy, false)).count() >= 6);
    }
}
