//! The Photo editor's own theme (`ShareX.PhotoEditor/UI/Theme/PhotoEditorTheme.axaml`): a dense, dark look that the
//! editor window and its dialogs keep whatever the app's theme is. [`colors`] holds the `PE.Color.*` keys and the
//! literal colors its styles and windows use, [`metrics`] the sizes, and [`palette`] re-points the shared
//! `ShareX.*` resources as the theme file does, so the shared controls drawn inside the editor follow it.

use crate::{Palette, ThemeKind};

/// The `PE.Color.*` keys, then the literal colors of the theme's styles and of the window's parts.
pub mod colors {
    use crate::Rgba8;

    pub const CHROME: Rgba8 = Rgba8::rgb(0x323232);
    pub const DEEP: Rgba8 = Rgba8::rgb(0x262626);
    pub const GUTTER: Rgba8 = Rgba8::rgb(0x1E1E1E);
    pub const PASTEBOARD: Rgba8 = Rgba8::rgb(0x282828);
    pub const FIELD: Rgba8 = Rgba8::rgb(0x262626);
    pub const FIELD_BORDER: Rgba8 = Rgba8::rgb(0x454545);
    pub const HOVER: Rgba8 = Rgba8::rgb(0x3E3E3E);
    /// A selected menu header (`Menu > MenuItem:selected`: Fluent's dark pointer-over brush, #19FFFFFF over the chrome;
    /// measured, the same in the light theme as the editor keeps the dark brushes) and its text.
    pub const MENU_SELECTED: Rgba8 = Rgba8::rgb(0x464646);
    pub const MENU_SELECTED_TEXT: Rgba8 = Rgba8::rgb(0xFFFFFF);
    pub const PRESSED: Rgba8 = Rgba8::rgb(0x474747);
    pub const SELECTED: Rgba8 = Rgba8::rgb(0x535353);
    pub const ROW_SELECTED: Rgba8 = Rgba8::rgb(0x4B4B4B);
    pub const DIVIDER: Rgba8 = Rgba8::rgb(0x474747);
    pub const TEXT: Rgba8 = Rgba8::rgb(0xD9D9D9);
    pub const TEXT_DIM: Rgba8 = Rgba8::rgb(0xA3A3A3);
    pub const TEXT_DISABLED: Rgba8 = Rgba8::rgb(0x6F6F6F);
    /// A `TextBox`'s placeholder (`PART_Placeholder`): Fluent's dark `TextControlPlaceholderForeground` under the
    /// placeholder's half opacity, over [`FIELD`]. Measured on the C# shortcuts dialog's filter and the Pixel editor's
    /// command palette, the same in both app themes (#1135).
    pub const PLACEHOLDER: Rgba8 = Rgba8::rgb(0x676767);
    pub const MENU: Rgba8 = Rgba8::rgb(0x2F2F2F);

    /// `TextBlock.header`.
    pub const HEADER_TEXT: Rgba8 = Rgba8::rgb(0xEDEDED);
    /// The outline of a plain `Button`, and when hovered.
    pub const BUTTON_BORDER: Rgba8 = Rgba8::rgb(0x5E5E5E);
    pub const BUTTON_BORDER_HOVER: Rgba8 = Rgba8::rgb(0x7A7A7A);
    /// `Button.secondary`'s 2px outline, and when hovered.
    pub const SECONDARY_BORDER: Rgba8 = Rgba8::rgb(0x8F8F8F);
    pub const SECONDARY_BORDER_HOVER: Rgba8 = Rgba8::rgb(0xC8C8C8);
    /// `Button.caption.close` hovered and pressed.
    pub const CLOSE_HOVER: Rgba8 = Rgba8::rgb(0xC42B1C);
    pub const CLOSE_PRESSED: Rgba8 = Rgba8::rgb(0xA51D12);
    /// The document tab strip (`_tabHost`).
    pub const TAB_STRIP: Rgba8 = Rgba8::rgb(0x262626);
    /// The inactive document tabs and their text.
    pub const TAB_INACTIVE: Rgba8 = Rgba8::rgb(0x2A2A2A);
    pub const TAB_INACTIVE_TEXT: Rgba8 = Rgba8::rgb(0x9E9E9E);
    /// The corner between the rulers (`_rulerCorner`).
    pub const RULER_CORNER: Rgba8 = Rgba8::rgb(0x2C2C2C);
    /// The start screen (`StartScreen`): its background, a hovered recent file, a thumbnail's frame and the dividers.
    pub const START_BACKGROUND: Rgba8 = Rgba8::rgb(0x282828);
    pub const START_CARD_HOVER: Rgba8 = Rgba8::rgb(0x3E3E3E);
    pub const START_THUMB: Rgba8 = Rgba8::rgb(0x262626);
    pub const START_DIVIDER: Rgba8 = Rgba8::rgb(0x474747);
    /// The start screen's headings (`Foreground = Brushes.White`).
    pub const WHITE: Rgba8 = Rgba8::rgb(0xFFFFFF);
    /// `ToolTip`.
    pub const TOOLTIP_BACKGROUND: Rgba8 = Rgba8::rgb(0xF2F2F2);
    pub const TOOLTIP_FOREGROUND: Rgba8 = Rgba8::rgb(0x1E1E1E);
    pub const TOOLTIP_BORDER: Rgba8 = Rgba8::rgb(0x9A9A9A);
}

/// Sizes from the theme's styles and the window's layout, in logical pixels.
pub mod metrics {
    /// `window.FontSize` and the `TextBlock` style.
    pub const FONT_SIZE: f32 = 12.0;
    /// The `dim` status bar texts (`FontSize = 11`).
    pub const SMALL_FONT_SIZE: f32 = 11.0;
    /// `TitleBarHeight`.
    pub const TITLE_BAR_HEIGHT: f32 = 32.0;
    /// `Button.caption`.
    pub const CAPTION_BUTTON_WIDTH: f32 = 46.0;
    /// The title bar's icon: 16px with a 10,0,4,0 margin.
    pub const TITLE_ICON_SIZE: f32 = 16.0;
    pub const TITLE_ICON_MARGIN_LEFT: f32 = 10.0;
    pub const TITLE_ICON_MARGIN_RIGHT: f32 = 4.0;
    /// The document title's 12,0 margin.
    pub const TITLE_TEXT_MARGIN: f32 = 12.0;
    /// `Menu`: 26 high with 4,0 padding; `Menu > MenuItem`: 24 high, 9,3 padding, radius 3.
    pub const MENU_HEIGHT: f32 = 26.0;
    pub const MENU_PADDING_X: f32 = 4.0;
    pub const MENU_HEADER_HEIGHT: f32 = 24.0;
    pub const MENU_HEADER_PADDING_X: f32 = 9.0;
    pub const MENU_HEADER_RADIUS: f32 = 3.0;
    /// The tool options bar (`_optionsHost`): 38 high, 6,3 padding, 2 below it.
    pub const OPTIONS_HEIGHT: f32 = 38.0;
    pub const OPTIONS_MARGIN_BOTTOM: f32 = 2.0;
    /// The status bar: 22 high, 4,0 margin, 2 above it.
    pub const STATUS_HEIGHT: f32 = 22.0;
    pub const STATUS_MARGIN_X: f32 = 4.0;
    pub const STATUS_MARGIN_TOP: f32 = 2.0;
    /// The document tabs' strip.
    pub const TAB_STRIP_HEIGHT: f32 = 28.0;
    /// The toolbar's host has 2px on its right; the toolbar is two 34px columns plus 8 wide.
    pub const TOOLBAR_MARGIN_RIGHT: f32 = 2.0;
    pub const TOOLBAR_BUTTON_WIDTH: f32 = 34.0;
    /// The splitter between the canvas and the dock: `Width = 2`, but Fluent's `GridSplitter` style has
    /// `MinWidth = 6`, which wins (measured on the reference).
    pub const DOCK_SPLITTER_WIDTH: f32 = 6.0;
    /// `Math.Clamp(Settings.RightDockWidth, 220, 600)`, `MinWidth = 200`.
    pub const DOCK_MIN_WIDTH: f32 = 220.0;
    pub const DOCK_MAX_WIDTH: f32 = 600.0;
    /// The window: 1500 by 920, at least 900 by 600.
    pub const WINDOW_WIDTH: f32 = 1500.0;
    pub const WINDOW_HEIGHT: f32 = 920.0;
    pub const WINDOW_MIN_WIDTH: f32 = 900.0;
    pub const WINDOW_MIN_HEIGHT: f32 = 600.0;
}

/// The palette the shared controls use inside the editor: the theme file points the `ShareX.*` text, background,
/// border, control and separator brushes at its own colors, and the window forces the Dark variant. The accent fills
/// (`ShareX.Brush.Accent` and the Fluent accent keys) come from the accent alone, so they are the app's; the accent
/// text and border colors drawn on the backgrounds are the Dark theme's (`GetSurfaceAccentResources(_darkPalette)`).
pub fn palette(app: &Palette) -> Palette {
    use colors::*;
    let mut p = Palette::with_kind_and_accent(ThemeKind::Dark, app.accent);
    p.text = TEXT;
    p.text_secondary = TEXT;
    p.background_main = CHROME;
    p.background_panel = CHROME;
    p.background_toolbar = CHROME;
    p.background_popup = MENU;
    p.background_menu = MENU;
    p.border = GUTTER;
    p.control_background = FIELD;
    p.control_background_hover = HOVER;
    p.separator = DIVIDER;
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_editor_stays_dark_with_the_apps_accent_fills() {
        use crate::Rgba8;
        let accent = Rgba8::rgb(0xE81123);
        let light = Palette::with_kind_and_accent(ThemeKind::Light, accent);
        let p = palette(&light);
        assert_eq!(p.kind, ThemeKind::Dark);
        assert_eq!((p.accent, p.accent_start, p.accent_end), (accent, light.accent_start, light.accent_end));
        let dark = Palette::with_kind_and_accent(ThemeKind::Dark, accent);
        assert_eq!((p.accent_text, p.accent_border), (dark.accent_text, dark.accent_border));
        assert_eq!((p.text, p.background_menu, p.separator), (colors::TEXT, colors::MENU, colors::DIVIDER));
    }
}
