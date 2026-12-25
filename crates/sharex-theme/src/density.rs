//! Spacing (`ApplicationThemeOptions` spacing, `ThemeManager.ApplySpacing`): every `ShareX.Density.*` value at its
//! compact end (`CompactMode.axaml`) and its default (`ControlStyles.axaml`), and the blend between them that the
//! four spacing sliders of the Theme page choose.
//!
//! A slider is a percentage: 0 is the compact layout, 100 the default, up to 200 past the default. Each value moves
//! linearly from its compact size to its default by spacing / 100 (and on past it above 100). Text and icon sizes
//! round to half pixels and everything else to whole pixels, as .NET's `Math.Round` does (halves to even), and
//! nothing goes below 0. The settings window width only shrinks.

use crate::Thickness;

/// `ApplicationThemeOptions.CompactSpacing`.
pub const COMPACT_SPACING: i32 = 0;
/// `ApplicationThemeOptions.DefaultSpacing`.
pub const DEFAULT_SPACING: i32 = 100;
/// `ApplicationThemeOptions.MaximumSpacing`.
pub const MAXIMUM_SPACING: i32 = 200;
/// The slider step (`Slider.spacing-slider`: `TickFrequency` and `SmallChange` 5, snapped to ticks).
pub const SPACING_STEP: i32 = 5;

/// Parts of the interface whose spacing can be adjusted separately (`SpacingArea`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpacingArea {
    Sidebar,
    Menus,
    ToolMenus,
    SettingsWindows,
}

impl SpacingArea {
    pub const ALL: [SpacingArea; 4] = [SpacingArea::Sidebar, SpacingArea::Menus, SpacingArea::ToolMenus, SpacingArea::SettingsWindows];
}

/// `ApplicationThemeOptions.ClampSpacing`: a stored spacing is kept within 0 to 200 (the setters clamp, so a value
/// read from the settings file is clamped too).
pub fn clamp_spacing(spacing: Option<i32>) -> Option<i32> {
    spacing.map(|s| s.clamp(COMPACT_SPACING, MAXIMUM_SPACING))
}

/// `ApplicationThemeOptions.GetSpacing`: the stored spacing of an area, or, when it has none, 0 in compact mode
/// and 100 otherwise.
pub fn effective_spacing(stored: Option<i32>, compact_mode: bool) -> i32 {
    clamp_spacing(stored).unwrap_or(if compact_mode { COMPACT_SPACING } else { DEFAULT_SPACING })
}

/// `ApplicationSettingsViewModel.SetSpacing`: a slider position snapped to the 5% steps and clamped.
pub fn snap_spacing(value: f64) -> i32 {
    let snapped = (value / SPACING_STEP as f64).round_ties_even() * SPACING_STEP as f64;
    snapped.clamp(COMPACT_SPACING as f64, MAXIMUM_SPACING as f64) as i32
}

/// The resolved spacing of each area, in percent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spacing {
    pub sidebar: i32,
    pub menus: i32,
    pub tool_menus: i32,
    pub settings: i32,
}

impl Default for Spacing {
    fn default() -> Self {
        Self::uniform(DEFAULT_SPACING)
    }
}

impl Spacing {
    pub const fn uniform(spacing: i32) -> Self {
        Self { sidebar: spacing, menus: spacing, tool_menus: spacing, settings: spacing }
    }

    pub fn get(&self, area: SpacingArea) -> i32 {
        match area {
            SpacingArea::Sidebar => self.sidebar,
            SpacingArea::Menus => self.menus,
            SpacingArea::ToolMenus => self.tool_menus,
            SpacingArea::SettingsWindows => self.settings,
        }
    }

    /// Each area's `effective_spacing`.
    pub fn resolve(sidebar: Option<i32>, menus: Option<i32>, tool_menus: Option<i32>, settings: Option<i32>, compact_mode: bool) -> Self {
        Self {
            sidebar: effective_spacing(sidebar, compact_mode),
            menus: effective_spacing(menus, compact_mode),
            tool_menus: effective_spacing(tool_menus, compact_mode),
            settings: effective_spacing(settings, compact_mode),
        }
    }
}

/// `ThemeManager.InterpolateSpacing` for one number.
fn lerp(compact: f32, default: f32, amount: f64, text_size: bool) -> f32 {
    let v = (compact as f64 + (default as f64 - compact as f64) * amount).max(0.0);
    // .NET's `Math.Round(double)`: halves round to the even neighbour.
    (if text_size { (v * 2.0).round_ties_even() / 2.0 } else { v.round_ties_even() }) as f32
}

fn lerp_thickness(compact: Thickness, default: Thickness, amount: f64) -> Thickness {
    Thickness {
        left: lerp(compact.left, default.left, amount, false),
        top: lerp(compact.top, default.top, amount, false),
        right: lerp(compact.right, default.right, amount, false),
        bottom: lerp(compact.bottom, default.bottom, amount, false),
    }
}

/// The `ShareX.Density.*` resources, plus the two Fluent menu resources the Menus slider also moves
/// (`MenuFlyoutPresenterThemePadding`, `MenuIconPresenterMargin`).
#[derive(Clone, Debug, PartialEq)]
pub struct Density {
    // Sidebar: the main window navigation.
    pub nav_min_width: f32,
    pub nav_panel_margin: Thickness,
    pub nav_button_height: f32,
    pub nav_button_padding: Thickness,
    pub nav_label_margin: Thickness,

    // Menus: `ContextMenu` padding, `MenuItem.compact-menu-item` and `Separator.compact-menu-separator` (the main
    // window, tray and task menus), and Fluent's menu padding and icon margin (every menu).
    pub menu_padding: Thickness,
    pub menu_item_height: f32,
    pub menu_item_padding: Thickness,
    pub menu_separator_margin: Thickness,
    /// `MenuFlyoutPresenterThemePadding` (6,2, set in `ControlStyles.axaml`).
    pub menu_flyout_padding: Thickness,
    /// `MenuIconPresenterMargin` (Fluent's default 0,0,12,0): after the check mark and icon columns.
    pub menu_icon_margin: Thickness,

    // Tool menus: the Tools grid.
    pub tool_grid_padding: Thickness,
    pub tool_grid_button_height: f32,
    pub tool_grid_button_padding: Thickness,
    pub tool_grid_item_spacing: f32,
    pub tool_grid_header_font_size: f32,
    pub tool_grid_header_margin: Thickness,
    pub tool_grid_first_header_margin: Thickness,
    pub tool_grid_separator_margin: Thickness,

    // Settings windows: Application settings and Task settings, and the navigation of every settings window.
    pub settings_page_margin: Thickness,
    pub settings_page_title_margin: Thickness,
    pub settings_page_title_font_size: f32,
    pub settings_page_title_icon_size: f32,
    pub settings_section_title_font_size: f32,
    pub settings_card_padding: Thickness,
    pub settings_card_margin: Thickness,
    pub settings_check_box_min_height: f32,
    pub settings_control_min_height: f32,
    pub settings_control_padding: Thickness,
    pub settings_number_box_height: f32,
    pub settings_button_padding: Thickness,
    pub settings_nav_item_min_height: f32,
    pub settings_nav_item_margin: Thickness,
    pub settings_search_padding: Thickness,
    pub settings_nav_spacing: f32,
    /// The starting and minimum width of the Application and Task settings windows.
    pub settings_window_width: f32,
}

impl Default for Density {
    fn default() -> Self {
        Self::default_spacing()
    }
}

impl Density {
    /// `ControlStyles.axaml` (and Fluent's default `MenuIconPresenterMargin`).
    pub fn default_spacing() -> Self {
        Self {
            nav_min_width: 210.0,
            nav_panel_margin: Thickness::ltrb(6.0, 6.0, 6.0, 0.0),
            nav_button_height: 30.0,
            nav_button_padding: Thickness::hv(8.0, 2.0),
            nav_label_margin: Thickness::ltrb(7.0, 0.0, 0.0, 0.0),

            menu_padding: Thickness::hv(6.0, 2.0),
            menu_item_height: 28.0,
            menu_item_padding: Thickness::hv(7.0, 2.0),
            menu_separator_margin: Thickness::hv(6.0, 2.0),
            menu_flyout_padding: Thickness::hv(6.0, 2.0),
            menu_icon_margin: Thickness::ltrb(0.0, 0.0, 12.0, 0.0),

            tool_grid_padding: Thickness::all(10.0),
            tool_grid_button_height: 40.0,
            tool_grid_button_padding: Thickness::hv(8.0, 4.0),
            tool_grid_item_spacing: 8.0,
            tool_grid_header_font_size: 16.0,
            tool_grid_header_margin: Thickness::ltrb(7.0, 3.0, 7.0, 3.0),
            tool_grid_first_header_margin: Thickness::ltrb(7.0, 1.0, 7.0, 3.0),
            tool_grid_separator_margin: Thickness::ltrb(7.0, 9.0, 7.0, 7.0),

            settings_page_margin: Thickness::ltrb(28.0, 24.0, 28.0, 32.0),
            settings_page_title_margin: Thickness::ltrb(0.0, 0.0, 0.0, 14.0),
            settings_page_title_font_size: 24.0,
            settings_page_title_icon_size: 22.0,
            settings_section_title_font_size: 15.0,
            settings_card_padding: Thickness::all(12.0),
            settings_card_margin: Thickness::ltrb(0.0, 0.0, 0.0, 8.0),
            settings_check_box_min_height: 32.0,
            settings_control_min_height: 32.0,
            settings_control_padding: Thickness::hv(8.0, 4.0),
            settings_number_box_height: 40.0,
            settings_button_padding: Thickness::hv(10.0, 4.0),
            settings_nav_item_min_height: 32.0,
            settings_nav_item_margin: Thickness::hv(2.0, 3.0),
            settings_search_padding: Thickness::ltrb(30.0, 8.0, 8.0, 8.0),
            settings_nav_spacing: 10.0,
            settings_window_width: 950.0,
        }
    }

    /// `CompactMode.axaml`.
    pub fn compact() -> Self {
        Self {
            nav_min_width: 180.0,
            nav_panel_margin: Thickness::ltrb(4.0, 4.0, 4.0, 0.0),
            nav_button_height: 24.0,
            nav_button_padding: Thickness::hv(6.0, 0.0),
            nav_label_margin: Thickness::ltrb(5.0, 0.0, 0.0, 0.0),

            menu_padding: Thickness::all(2.0),
            menu_item_height: 22.0,
            menu_item_padding: Thickness::hv(5.0, 0.0),
            menu_separator_margin: Thickness::hv(4.0, 2.0),
            menu_flyout_padding: Thickness::all(2.0),
            menu_icon_margin: Thickness::ltrb(0.0, 0.0, 8.0, 0.0),

            tool_grid_padding: Thickness::all(6.0),
            tool_grid_button_height: 34.0,
            tool_grid_button_padding: Thickness::hv(6.0, 2.0),
            tool_grid_item_spacing: 6.0,
            tool_grid_header_font_size: 14.0,
            tool_grid_header_margin: Thickness::ltrb(7.0, 1.0, 7.0, 1.0),
            tool_grid_first_header_margin: Thickness::ltrb(7.0, 0.0, 7.0, 1.0),
            tool_grid_separator_margin: Thickness::ltrb(7.0, 5.0, 7.0, 4.0),

            settings_page_margin: Thickness::ltrb(18.0, 12.0, 18.0, 16.0),
            settings_page_title_margin: Thickness::ltrb(0.0, 0.0, 0.0, 8.0),
            settings_page_title_font_size: 19.0,
            settings_page_title_icon_size: 18.0,
            settings_section_title_font_size: 14.0,
            settings_card_padding: Thickness::hv(10.0, 6.0),
            settings_card_margin: Thickness::ltrb(0.0, 0.0, 0.0, 6.0),
            settings_check_box_min_height: 24.0,
            settings_control_min_height: 26.0,
            settings_control_padding: Thickness::hv(6.0, 2.0),
            settings_number_box_height: 26.0,
            settings_button_padding: Thickness::hv(8.0, 2.0),
            settings_nav_item_min_height: 24.0,
            settings_nav_item_margin: Thickness::hv(2.0, 1.0),
            settings_search_padding: Thickness::ltrb(30.0, 4.0, 8.0, 4.0),
            settings_nav_spacing: 6.0,
            settings_window_width: 840.0,
        }
    }

    /// The values for `spacing` (`ThemeManager.ApplySpacing`): each blended by its area's spacing / 100.
    pub fn for_spacing(spacing: Spacing) -> Self {
        let (c, d) = (Self::compact(), Self::default_spacing());
        let amount = |area: SpacingArea| spacing.get(area) as f64 / DEFAULT_SPACING as f64;
        let (nav, menu, tool, set) =
            (amount(SpacingArea::Sidebar), amount(SpacingArea::Menus), amount(SpacingArea::ToolMenus), amount(SpacingArea::SettingsWindows));
        let n = |c: f32, d: f32, a: f64| lerp(c, d, a, false);
        let text = |c: f32, d: f32, a: f64| lerp(c, d, a, true);
        let t = lerp_thickness;
        Self {
            nav_min_width: n(c.nav_min_width, d.nav_min_width, nav),
            nav_panel_margin: t(c.nav_panel_margin, d.nav_panel_margin, nav),
            nav_button_height: n(c.nav_button_height, d.nav_button_height, nav),
            nav_button_padding: t(c.nav_button_padding, d.nav_button_padding, nav),
            nav_label_margin: t(c.nav_label_margin, d.nav_label_margin, nav),

            menu_padding: t(c.menu_padding, d.menu_padding, menu),
            menu_item_height: n(c.menu_item_height, d.menu_item_height, menu),
            menu_item_padding: t(c.menu_item_padding, d.menu_item_padding, menu),
            menu_separator_margin: t(c.menu_separator_margin, d.menu_separator_margin, menu),
            menu_flyout_padding: t(c.menu_flyout_padding, d.menu_flyout_padding, menu),
            menu_icon_margin: t(c.menu_icon_margin, d.menu_icon_margin, menu),

            tool_grid_padding: t(c.tool_grid_padding, d.tool_grid_padding, tool),
            tool_grid_button_height: n(c.tool_grid_button_height, d.tool_grid_button_height, tool),
            tool_grid_button_padding: t(c.tool_grid_button_padding, d.tool_grid_button_padding, tool),
            tool_grid_item_spacing: n(c.tool_grid_item_spacing, d.tool_grid_item_spacing, tool),
            tool_grid_header_font_size: text(c.tool_grid_header_font_size, d.tool_grid_header_font_size, tool),
            tool_grid_header_margin: t(c.tool_grid_header_margin, d.tool_grid_header_margin, tool),
            tool_grid_first_header_margin: t(c.tool_grid_first_header_margin, d.tool_grid_first_header_margin, tool),
            tool_grid_separator_margin: t(c.tool_grid_separator_margin, d.tool_grid_separator_margin, tool),

            settings_page_margin: t(c.settings_page_margin, d.settings_page_margin, set),
            settings_page_title_margin: t(c.settings_page_title_margin, d.settings_page_title_margin, set),
            settings_page_title_font_size: text(c.settings_page_title_font_size, d.settings_page_title_font_size, set),
            settings_page_title_icon_size: text(c.settings_page_title_icon_size, d.settings_page_title_icon_size, set),
            settings_section_title_font_size: text(c.settings_section_title_font_size, d.settings_section_title_font_size, set),
            settings_card_padding: t(c.settings_card_padding, d.settings_card_padding, set),
            settings_card_margin: t(c.settings_card_margin, d.settings_card_margin, set),
            settings_check_box_min_height: n(c.settings_check_box_min_height, d.settings_check_box_min_height, set),
            settings_control_min_height: n(c.settings_control_min_height, d.settings_control_min_height, set),
            settings_control_padding: t(c.settings_control_padding, d.settings_control_padding, set),
            settings_number_box_height: n(c.settings_number_box_height, d.settings_number_box_height, set),
            settings_button_padding: t(c.settings_button_padding, d.settings_button_padding, set),
            settings_nav_item_min_height: n(c.settings_nav_item_min_height, d.settings_nav_item_min_height, set),
            settings_nav_item_margin: t(c.settings_nav_item_margin, d.settings_nav_item_margin, set),
            settings_search_padding: t(c.settings_search_padding, d.settings_search_padding, set),
            settings_nav_spacing: n(c.settings_nav_spacing, d.settings_nav_spacing, set),
            // Wider spacing does not need a wider settings window, so the width only shrinks.
            settings_window_width: n(c.settings_window_width, d.settings_window_width, set.min(1.0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_are_the_two_dictionaries() {
        assert_eq!(Density::for_spacing(Spacing::uniform(100)), Density::default_spacing());
        assert_eq!(Density::for_spacing(Spacing::uniform(0)), Density::compact());
    }

    #[test]
    fn null_spacing_follows_compact_mode() {
        assert_eq!(effective_spacing(None, false), 100);
        assert_eq!(effective_spacing(None, true), 0);
        assert_eq!(effective_spacing(Some(35), true), 35);
        // Out of range values from a hand-edited settings file are clamped, as the C# setters do.
        assert_eq!(effective_spacing(Some(500), false), 200);
        assert_eq!(effective_spacing(Some(-5), false), 0);
        assert_eq!(clamp_spacing(None), None);
    }

    #[test]
    fn slider_snaps_to_steps_of_five() {
        assert_eq!(snap_spacing(0.0), 0);
        assert_eq!(snap_spacing(52.4), 50);
        assert_eq!(snap_spacing(53.0), 55);
        // 12.5 / 5 = 2.5 rounds to even: 10, as Math.Round does.
        assert_eq!(snap_spacing(12.5), 10);
        assert_eq!(snap_spacing(17.5), 20);
        assert_eq!(snap_spacing(260.0), 200);
        assert_eq!(snap_spacing(-3.0), 0);
    }

    #[test]
    fn each_area_moves_only_its_own_values() {
        let d = Density::for_spacing(Spacing { sidebar: 0, ..Spacing::default() });
        assert_eq!(d.nav_button_height, 24.0);
        assert_eq!(d.menu_item_height, 28.0);
        assert_eq!(d.tool_grid_button_height, 40.0);
        assert_eq!(d.settings_control_min_height, 32.0);

        let d = Density::for_spacing(Spacing { menus: 0, ..Spacing::default() });
        assert_eq!((d.nav_button_height, d.menu_item_height, d.menu_icon_margin.right, d.menu_flyout_padding), (30.0, 22.0, 8.0, Thickness::all(2.0)));
        // 200%: the flyout padding's sides go on to 10 (2 + 4 * 2), as in the reference.
        assert_eq!(Density::for_spacing(Spacing::uniform(200)).menu_flyout_padding, Thickness::hv(10.0, 2.0));

        let d = Density::for_spacing(Spacing { tool_menus: 0, ..Spacing::default() });
        assert_eq!((d.menu_item_height, d.tool_grid_button_height, d.tool_grid_header_font_size), (28.0, 34.0, 14.0));

        let d = Density::for_spacing(Spacing { settings: 0, ..Spacing::default() });
        assert_eq!((d.tool_grid_button_height, d.settings_number_box_height, d.settings_window_width), (40.0, 26.0, 840.0));
    }

    #[test]
    fn values_between_and_past_the_ends() {
        // 50%: halfway, rounded half to even. Nav button height 24..30 -> 27; button padding 6,0..8,2 -> 7,1.
        let d = Density::for_spacing(Spacing::uniform(50));
        assert_eq!(d.nav_button_height, 27.0);
        assert_eq!(d.nav_button_padding, Thickness::hv(7.0, 1.0));
        // Page title 19..24 -> 21.5 (half pixels for text); section title 14..15 -> 14.5.
        assert_eq!(d.settings_page_title_font_size, 21.5);
        assert_eq!(d.settings_section_title_font_size, 14.5);
        // Window width 840..950 -> 895.
        assert_eq!(d.settings_window_width, 895.0);

        // 25%: menu item height 22 + 6 * 0.25 = 23.5 -> 24 (even); separator margin 4..6 -> 4.5 -> 4 (even).
        let d = Density::for_spacing(Spacing::uniform(25));
        assert_eq!(d.menu_item_height, 24.0);
        assert_eq!(d.menu_separator_margin.left, 4.0);
        // 75%: 5.5 -> 6 (even).
        let d = Density::for_spacing(Spacing::uniform(75));
        assert_eq!(d.menu_separator_margin.left, 6.0);

        // 200%: twice the step past the default; the settings window keeps its default width.
        let d = Density::for_spacing(Spacing::uniform(200));
        assert_eq!(d.nav_button_height, 36.0);
        assert_eq!(d.nav_min_width, 240.0);
        assert_eq!(d.settings_page_title_font_size, 29.0);
        assert_eq!(d.settings_window_width, 950.0);
        // Values that are equal at both ends stay put.
        assert_eq!(d.tool_grid_header_margin.left, 7.0);
    }

    #[test]
    fn nothing_goes_below_zero() {
        assert_eq!(lerp(2.0, 1.0, 3.0, false), 0.0);
        assert_eq!(lerp(2.0, 1.0, 3.0, true), 0.0);
    }

    #[test]
    fn every_compact_value_is_at_most_its_default() {
        // Sanity check of the two tables: compact is never larger, so spacing above 100 never shrinks a value.
        let (c, d) = (Density::compact(), Density::default_spacing());
        let up = Density::for_spacing(Spacing::uniform(150));
        let fields = |x: &Density| {
            let t = |v: Thickness| [v.left, v.top, v.right, v.bottom];
            let mut all = vec![x.nav_min_width, x.nav_button_height, x.menu_item_height, x.tool_grid_button_height, x.tool_grid_item_spacing];
            all.extend([x.tool_grid_header_font_size, x.settings_page_title_font_size, x.settings_page_title_icon_size, x.settings_section_title_font_size]);
            all.extend([x.settings_check_box_min_height, x.settings_control_min_height, x.settings_number_box_height, x.settings_nav_item_min_height, x.settings_nav_spacing]);
            for v in [x.nav_panel_margin, x.nav_button_padding, x.nav_label_margin, x.menu_padding, x.menu_item_padding, x.menu_separator_margin, x.menu_flyout_padding, x.menu_icon_margin] {
                all.extend(t(v));
            }
            for v in [x.tool_grid_padding, x.tool_grid_button_padding, x.tool_grid_header_margin, x.tool_grid_first_header_margin, x.tool_grid_separator_margin] {
                all.extend(t(v));
            }
            for v in [x.settings_page_margin, x.settings_page_title_margin, x.settings_card_padding, x.settings_card_margin, x.settings_control_padding, x.settings_button_padding, x.settings_nav_item_margin, x.settings_search_padding] {
                all.extend(t(v));
            }
            all
        };
        for ((c, d), u) in fields(&c).into_iter().zip(fields(&d)).zip(fields(&up)) {
            assert!(c <= d && d <= u, "{c} {d} {u}");
        }
    }
}
