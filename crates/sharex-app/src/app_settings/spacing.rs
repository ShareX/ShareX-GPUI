//! The Spacing card of the Theme page (`ApplicationSettingsWindow.axaml`, `ApplicationSettingsViewModel`): Compact
//! mode, a slider for each spacing area, Reset, and a preview of the main window part the last slider moved
//! (`SpacingPreview`). Every change applies at once.

use sharex_ui::border::ScaledBorder;
use crate::menus::{self, NavAction};
use crate::state::AppState;
use crate::theme::{reset_spacing, set_spacing, spacing};
use gpui::{div, px, AnyElement, App, Global, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Window};
use sharex_l10n::{main as m, tr};
use sharex_theme::density::{snap_spacing, COMPACT_SPACING, DEFAULT_SPACING, MAXIMUM_SPACING, SPACING_STEP};
use sharex_theme::SpacingArea;
use sharex_ui::flyout::FlyoutMenu;
use sharex_ui::settings::{settings_button, Card, Row};
use sharex_ui::slider::Slider;
use sharex_ui::tool_grid::{ToolCategory, ToolGrid, ToolGridSource};
use sharex_ui::{hsla, Theme};
use std::rc::Rc;

/// `SpacingPreview.SidebarSectionCount`.
const SIDEBAR_SECTION_COUNT: usize = 6;
/// `SpacingPreview.MenuEntryCount`.
const MENU_ENTRY_COUNT: usize = 7;

/// The areas the preview can show (`SpacingPreviewOptions`). The settings windows have none: this window is one.
const PREVIEW_AREAS: [SpacingArea; 3] = [SpacingArea::Sidebar, SpacingArea::Menus, SpacingArea::ToolMenus];

/// Which part the preview draws (`SelectedSpacingPreview`). Not saved; it follows the last slider moved.
#[derive(Clone, Copy)]
struct PreviewArea(SpacingArea);

impl Global for PreviewArea {}

fn preview_area(cx: &App) -> SpacingArea {
    cx.try_global::<PreviewArea>().map(|p| p.0).unwrap_or(SpacingArea::Sidebar)
}

/// `FormatSpacing`: "Compact" at 0, "Default" at 100, otherwise the percentage.
pub fn format_spacing(spacing: i32) -> String {
    match spacing {
        COMPACT_SPACING => tr(m::ApplicationSettingsWindow_SpacingCompact).to_string(),
        DEFAULT_SPACING => tr(m::ApplicationSettingsWindow_SpacingDefault).to_string(),
        s => format!("{s}%"),
    }
}

/// `ApplicationSettingsViewModel.SetSpacing`: snaps the slider's value to 5% steps, stores it when it changed and
/// shows the area in the preview. Returns whether it changed.
fn set_area_spacing(area: SpacingArea, value: f32, cx: &mut App) -> bool {
    let snapped = snap_spacing(value as f64);
    let options = &mut AppState::get_mut(cx).config.theme_options;
    if spacing(options).get(area) == snapped {
        return false;
    }
    set_spacing(options, area, Some(snapped));
    if PREVIEW_AREAS.contains(&area) {
        cx.set_global(PreviewArea(area));
    }
    crate::apply_theme(cx);
    // The slider's text changes even when no spacing value does.
    cx.refresh_windows();
    true
}

/// The Spacing card.
pub fn card() -> Card {
    let label = |area: SpacingArea| match area {
        SpacingArea::Sidebar => tr(m::ApplicationSettingsWindow_SpacingSidebarLabel),
        SpacingArea::Menus => tr(m::ApplicationSettingsWindow_SpacingMenusLabel),
        SpacingArea::ToolMenus => tr(m::ApplicationSettingsWindow_SpacingToolMenusLabel),
        SpacingArea::SettingsWindows => tr(m::ApplicationSettingsWindow_SpacingSettingsWindowsLabel),
    };
    let preview_names: Vec<SharedString> = [m::ApplicationSettingsWindow_SpacingSidebar, m::ApplicationSettingsWindow_SpacingMenus, m::ApplicationSettingsWindow_SpacingToolMenus]
        .into_iter()
        .map(|k| tr(k).into())
        .collect();
    Card::new(
        tr(m::ApplicationSettingsWindow_Spacing),
        vec![
            // Compact mode is a preset for the sliders, so switching it drops any slider adjustments.
            Row::check(
                tr(m::ApplicationSettingsWindow_CompactMode),
                |cx| AppState::get(cx).config.theme_options.compact_mode,
                |v, cx| {
                    let options = &mut AppState::get_mut(cx).config.theme_options;
                    if options.compact_mode != v {
                        reset_spacing(options);
                        options.compact_mode = v;
                        crate::apply_theme(cx);
                        cx.refresh_windows();
                    }
                },
            ),
            // `StackPanel Spacing="2"` of `Grid ColumnDefinitions="190,*,80" ColumnSpacing="8"` rows. With its content
            // margins cut to 2px the Fluent slider is 32 tall (measured: the rows are 34 apart) with its track 14px
            // down, a 2px track in `SliderTrackFill` (as in the Monitor test window).
            Row::Custom(Rc::new(move |_window: &mut Window, cx: &mut App| {
                let p = Theme::get(cx).palette.clone();
                let track = sharex_ui::slider::fluent_track(&p);
                let current = spacing(&AppState::get(cx).config.theme_options);
                let mut rows = div().flex().flex_col().gap(px(2.0));
                for area in SpacingArea::ALL {
                    let value = current.get(area);
                    rows = rows.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(sharex_ui::settings::row_label(190.0, hsla(p.text)).child(label(area)))
                            .child(
                                div().flex_1().min_w_0().h(px(32.0)).flex().child(
                                    Slider::new(SharedString::from(format!("spacing-{area:?}")), value as f32, COMPACT_SPACING as f32, MAXIMUM_SPACING as f32)
                                        .step(SPACING_STEP as f32)
                                        // `Slider.spacing-slider`: SmallChange 5, LargeChange 25.
                                        .small_change(5.0)
                                        .large_change(25.0)
                                        .height(28.0)
                                        .track(track)
                                        .track_height(2.0)
                                        .fill()
                                        .name(label(area))
                                        .on_change(move |v, _, cx| {
                                            set_area_spacing(area, v, cx);
                                        }),
                                ),
                            )
                            .child(div().w(px(80.0)).flex_none().text_color(hsla(p.text)).child(format_spacing(value))),
                    );
                }
                rows.into_any_element()
            })),
            Row::Custom(Rc::new(|_window: &mut Window, cx: &mut App| {
                let theme = Theme::get(cx);
                let (p, d) = (theme.palette.clone(), theme.density.clone());
                div()
                    .flex()
                    .child(settings_button("spacing-reset", tr(m::ApplicationSettingsWindow_Reset), &p, &d, |_, cx| {
                        reset_spacing(&mut AppState::get_mut(cx).config.theme_options);
                        crate::apply_theme(cx);
                        cx.refresh_windows();
                    }))
                    .into_any_element()
            }))
            .search_text([tr(m::ApplicationSettingsWindow_Reset)]),
            Row::combo(
                tr(m::ApplicationSettingsWindow_SpacingPreviewLabel),
                preview_names,
                |cx| PREVIEW_AREAS.iter().position(|a| *a == preview_area(cx)).unwrap_or(0),
                |i, cx| cx.set_global(PreviewArea(PREVIEW_AREAS[i.min(PREVIEW_AREAS.len() - 1)])),
            )
            .min_width(130.0),
            Row::Custom(Rc::new(|window: &mut Window, cx: &mut App| preview(window, cx))),
        ],
    )
    .spacing(6.0)
    .search_terms(SpacingArea::ALL.into_iter().map(|a| label(a).into()).collect())
}

/// `Border.spacing-preview` around the part being adjusted: `Background.Main`, a 1px border, radius 6, padding 12,
/// clipped. The part is drawn with the same code as the real one, so it shows the spacing as it changes, and takes
/// no input (`IsHitTestVisible="False"`).
fn preview(window: &mut Window, cx: &mut App) -> AnyElement {
    let p = Theme::get(cx).palette.clone();
    let part: AnyElement = match preview_area(cx) {
        SpacingArea::Sidebar => sidebar_preview(window.scale_factor(), cx),
        SpacingArea::Menus => window.use_keyed_state("spacing-preview-menu", cx, |_, _| FlyoutMenu::new("spacing-preview-menu", menu_preview_entries, |_, _| {}).passive()).into_any_element(),
        SpacingArea::ToolMenus | SpacingArea::SettingsWindows => {
            window.use_keyed_state("spacing-preview-tools", cx, |_, _| ToolGrid::new(tool_preview_source(), 8.0, Rc::new(|_, _| {})).preview()).into_any_element()
        }
    };
    div()
        .bg(hsla(p.background_main))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .rounded(px(6.0))
        .p(px(12.0))
        .overflow_hidden()
        .child(
            div()
                .relative()
                .flex()
                .child(part)
                // Covers the part so it takes no clicks or hovers; the wheel still scrolls the page.
                .child(div().id("spacing-preview-cover").absolute().inset_0().block_mouse_except_scroll()),
        )
        .into_any_element()
}

/// `SpacingPreview.CreateSidebar`: the first sections of the main window sidebar, with the separator where it is
/// there, in a `Background.Toolbar` panel with its right border.
fn sidebar_preview(scale: f32, cx: &App) -> AnyElement {
    let theme = Theme::get(cx);
    let (p, d) = (theme.palette.clone(), theme.density.clone());
    // Rounded as the main window rounds them (`MainWindow::navigation`).
    let round = |v: f32| px(sharex_ui::layout_round::round(v, scale));
    let mut panel = div()
        .flex()
        .flex_col()
        .pl(round(d.nav_panel_margin.left))
        .pt(round(d.nav_panel_margin.top))
        .pr(round(d.nav_panel_margin.right))
        .pb(round(d.nav_panel_margin.bottom));
    for (index, section) in menus::navigation(cx).into_iter().take(SIDEBAR_SECTION_COUNT).enumerate() {
        if index == 4 {
            panel = panel.child(crate::main_window::nav_separator(scale, cx));
        }
        let is_menu = matches!(section.action, NavAction::Menu(_) | NavAction::Grid(_));
        panel = panel.child(crate::main_window::nav_button(("spacing-preview-nav", index), section.label, section.icon, is_menu, scale, cx));
    }
    div()
        .flex_none()
        .min_w(px(d.nav_min_width))
        .bg(hsla(p.background_toolbar))
        .scaled_border_r(1.0)
        .border_color(hsla(p.border))
        .text_size(px(13.0))
        .child(panel)
        .into_any_element()
}

/// `SpacingPreview.CreateMenu`: the first entries of the first sidebar menu (Capture).
fn menu_preview_entries(cx: &App) -> Vec<sharex_ui::flyout::FlyoutEntry> {
    menus::navigation(cx)
        .into_iter()
        .find_map(|s| match s.action {
            NavAction::Menu(build) => Some(build(cx)),
            _ => None,
        })
        .unwrap_or_default()
        .into_iter()
        .take(MENU_ENTRY_COUNT)
        .collect()
}

/// `SpacingPreview.CreateToolMenu`: the first category of the Tools grid and the start of the second, which shows
/// headers, buttons and the separator between them.
fn tool_preview_source() -> ToolGridSource {
    let tools = menus::tools_source(false);
    let categories = tools.categories.clone();
    ToolGridSource {
        categories: Rc::new(move |cx| {
            let mut all = categories(cx).into_iter();
            let mut preview: Vec<ToolCategory> = all.next().into_iter().collect();
            if let Some(second) = all.next() {
                preview.push(ToolCategory { header: second.header, entries: second.entries.into_iter().filter(|e| e.visible).take(3).collect() });
            }
            preview
        }),
        set_visible: Rc::new(|_, _, _| {}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacing_text() {
        assert_eq!(format_spacing(0), tr(m::ApplicationSettingsWindow_SpacingCompact));
        assert_eq!(format_spacing(100), tr(m::ApplicationSettingsWindow_SpacingDefault));
        assert_eq!(format_spacing(35), "35%");
        assert_eq!(format_spacing(200), "200%");
    }
}
