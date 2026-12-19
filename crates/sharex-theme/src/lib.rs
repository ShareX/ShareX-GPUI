//! ShareX theme tokens.
//!
//! The values mirror `ShareX.Avalonia/Theming/ShareXTheme.axaml` (colors) and `ControlStyles.axaml` /
//! `CompactMode.axaml` (spacing). The crate has no UI dependency: colors are plain RGBA values so the
//! same tokens serve the GPUI views and the CPU renderer.

pub mod accent;
pub mod choice;
pub mod density;
pub mod known_colors;
pub mod photo_editor;
pub use known_colors::KNOWN_COLORS;

pub use accent::AccentPalette;
pub use choice::{accent_color, theme_kind, ThemeChoice};
pub use density::{Density, Spacing, SpacingArea};

/// `ApplicationThemeOptions.DefaultAccentColorHex`.
pub const DEFAULT_ACCENT: Rgba8 = Rgba8::rgb(0x09AAFF);

/// An sRGB color with straight alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    pub const TRANSPARENT: Rgba8 = Rgba8::argb(0x00000000);
    pub const WHITE: Rgba8 = Rgba8::rgb(0xFFFFFF);
    pub const BLACK: Rgba8 = Rgba8::rgb(0x000000);

    /// An opaque color from `0xRRGGBB`.
    pub const fn rgb(hex: u32) -> Self {
        Self { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8, a: 0xFF }
    }

    /// A color from `0xAARRGGBB`, the order XAML uses.
    pub const fn argb(hex: u32) -> Self {
        Self { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8, a: (hex >> 24) as u8 }
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// The channels as `[r, g, b, a]`.
    pub const fn to_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Parses `#RGB`, `#ARGB`, `#RRGGBB` or `#AARRGGBB` (the XAML and ShareX settings formats).
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.trim().strip_prefix('#')?;
        // Only ASCII hex digits, so the byte slices below stay on character boundaries.
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let digit = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|d| d * 17);
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        Some(match hex.len() {
            3 => Self { r: digit(0)?, g: digit(1)?, b: digit(2)?, a: 0xFF },
            4 => Self { a: digit(0)?, r: digit(1)?, g: digit(2)?, b: digit(3)? },
            6 => Self { r: byte(0)?, g: byte(2)?, b: byte(4)?, a: 0xFF },
            8 => Self { a: byte(0)?, r: byte(2)?, g: byte(4)?, b: byte(6)? },
            _ => return None,
        })
    }

    /// `#AARRGGBB`, as ShareX stores colors.
    pub fn to_hex_argb(self) -> String {
        format!("#{:02X}{:02X}{:02X}{:02X}", self.a, self.r, self.g, self.b)
    }

    /// `0xRRGGBBAA`, the order GPUI's `rgba()` takes.
    pub const fn to_u32_rgba(self) -> u32 {
        (self.r as u32) << 24 | (self.g as u32) << 16 | (self.b as u32) << 8 | self.a as u32
    }

    /// Relative luminance in 0..1 (Rec. 709 weights on gamma-encoded values, as ShareX uses).
    pub fn luminance(self) -> f32 {
        (0.2126 * self.r as f32 + 0.7152 * self.g as f32 + 0.0722 * self.b as f32) / 255.0
    }
}

/// Light or dark ShareX theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemeKind {
    #[default]
    Dark,
    Light,
}

/// The `ShareX.Color.*` / `ShareX.Brush.*` resources of one theme.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub kind: ThemeKind,

    /// The accent color the accent colors below were derived from (`ApplyAccentColor`'s `accentColor`).
    pub accent: Rgba8,
    pub accent_start: Rgba8,
    pub accent_end: Rgba8,
    pub accent_foreground: Rgba8,
    pub accent_text: Rgba8,
    pub accent_border: Rgba8,
    pub accent_icon: Rgba8,
    /// `SystemAccentColorLight1`: the hovered primary button.
    pub accent_light1: Rgba8,
    /// `SystemAccentColorDark1`: the pressed primary button.
    pub accent_dark1: Rgba8,
    pub link: Rgba8,

    pub text: Rgba8,
    pub text_secondary: Rgba8,
    /// Fluent's `SystemBaseHighColor`, which ShareX doesn't override: the text of a ticked `CheckBox` and of a
    /// hovered or pressed `CheckBox` or `Button` whose content is a string (`CheckBoxForegroundChecked`,
    /// `ButtonForegroundPointerOver`, ...).
    pub text_strong: Rgba8,
    /// Fluent's `SystemBaseMediumLowColor`: the text of a disabled `CheckBox`, `RadioButton` or `Button`
    /// (`CheckBoxForegroundUncheckedDisabled`, `ButtonForegroundDisabled`, ...).
    pub text_disabled: Rgba8,
    pub status_success: Rgba8,
    pub status_error: Rgba8,

    pub background_main: Rgba8,
    pub background_panel: Rgba8,
    pub background_popup: Rgba8,
    pub background_menu: Rgba8,
    pub background_toolbar: Rgba8,

    pub border: Rgba8,
    pub control_background: Rgba8,
    pub control_background_hover: Rgba8,
    pub control_border: Rgba8,
    pub control_background_disabled: Rgba8,
    pub separator: Rgba8,

    pub task_cancel_background: Rgba8,
    pub task_cancel_border: Rgba8,
    pub task_continue_border: Rgba8,
    pub task_foreground: Rgba8,

    pub overlay_soft: Rgba8,
    pub overlay_modal: Rgba8,

    /// The two colors of `ShareX.Brush.Checkered` (30px tiles of 15px squares) and `Checkered.Small` (8/4px).
    pub checker_base: Rgba8,
    pub checker_alt: Rgba8,
}

impl Palette {
    pub fn get(kind: ThemeKind) -> Palette {
        match kind {
            ThemeKind::Dark => Self::dark(),
            ThemeKind::Light => Self::light(),
        }
    }

    pub fn is_dark(&self) -> bool {
        self.kind == ThemeKind::Dark
    }

    /// ShareX Dark with the default accent.
    pub fn dark() -> Palette {
        Self::dark_base().with_accent(DEFAULT_ACCENT)
    }

    /// ShareX Light with the default accent.
    pub fn light() -> Palette {
        Self::light_base().with_accent(DEFAULT_ACCENT)
    }

    /// The theme `kind` with the colors derived from `accent` (`ThemeManager.ApplyAccentColor`).
    pub fn with_kind_and_accent(kind: ThemeKind, accent: Rgba8) -> Palette {
        match kind {
            ThemeKind::Dark => Self::dark_base(),
            ThemeKind::Light => Self::light_base(),
        }
        .with_accent(accent)
    }

    /// The theme backgrounds that accent colored text and indicators are drawn on (`ThemeManager.AccentSurfaceKeys`).
    pub fn accent_surfaces(&self) -> [Rgba8; 7] {
        [
            self.background_main,
            self.background_panel,
            self.background_popup,
            self.background_menu,
            self.background_toolbar,
            self.control_background,
            self.control_background_hover,
        ]
    }

    /// Replaces the accent colors with the ones derived from `accent` for this theme's surfaces.
    pub fn with_accent(mut self, accent: Rgba8) -> Palette {
        let a = AccentPalette::new(accent, &self.accent_surfaces()).expect("a palette always has surfaces");
        self.accent = accent;
        self.accent_start = a.fill_start;
        self.accent_end = a.fill_end;
        self.accent_foreground = a.on_fill;
        self.accent_text = a.text;
        self.accent_border = a.border;
        self.accent_icon = a.icon();
        self.accent_light1 = a.fill_light[0];
        self.accent_dark1 = a.fill_dark[0];
        self.link = a.text;
        self
    }

    /// ShareX Dark before the accent colors are derived (`with_accent` fills them in).
    fn dark_base() -> Palette {
        let accent = DEFAULT_ACCENT;
        Palette {
            kind: ThemeKind::Dark,
            accent,
            accent_start: accent,
            accent_end: accent,
            accent_foreground: accent,
            accent_text: accent,
            accent_border: accent,
            accent_icon: accent,
            accent_light1: accent,
            accent_dark1: accent,
            link: accent,

            text: Rgba8::rgb(0xD8DADB),
            text_secondary: Rgba8::rgb(0xD8DADB),
            text_strong: Rgba8::rgb(0xFFFFFF),
            text_disabled: Rgba8::argb(0x66FFFFFF),
            status_success: Rgba8::rgb(0x79B58A),
            status_error: Rgba8::rgb(0xD07C7C),

            background_main: Rgba8::rgb(0x272727),
            background_panel: Rgba8::rgb(0x242424),
            background_popup: Rgba8::rgb(0x2E2E2E),
            background_menu: Rgba8::rgb(0x2B2B2B),
            background_toolbar: Rgba8::rgb(0x222222),

            border: Rgba8::rgb(0x1F1F1F),
            control_background: Rgba8::rgb(0x2E2E2E),
            control_background_hover: Rgba8::rgb(0x3A3A3A),
            control_border: Rgba8::rgb(0x1F1F1F),
            control_background_disabled: Rgba8::rgb(0x383838),
            separator: Rgba8::rgb(0x333333),

            task_cancel_background: Rgba8::rgb(0xDC2626),
            task_cancel_border: Rgba8::rgb(0xEF4444),
            task_continue_border: Rgba8::rgb(0x13DD9A),
            task_foreground: Rgba8::rgb(0xFFFFFF),

            overlay_soft: Rgba8::argb(0x30000000),
            overlay_modal: Rgba8::argb(0x80000000),

            checker_base: Rgba8::rgb(0x272727),
            checker_alt: Rgba8::rgb(0x2E2E2E),
        }
    }

    /// ShareX Light before the accent colors are derived.
    fn light_base() -> Palette {
        let accent = DEFAULT_ACCENT;
        Palette {
            kind: ThemeKind::Light,
            accent,
            accent_start: accent,
            accent_end: accent,
            accent_foreground: accent,
            accent_text: accent,
            accent_border: accent,
            accent_icon: accent,
            accent_light1: accent,
            accent_dark1: accent,
            link: accent,

            text: Rgba8::rgb(0x4E4E4E),
            text_secondary: Rgba8::rgb(0x4E4E4E),
            text_strong: Rgba8::rgb(0x000000),
            text_disabled: Rgba8::argb(0x66000000),
            status_success: Rgba8::rgb(0x4F8A63),
            status_error: Rgba8::rgb(0xB85F66),

            background_main: Rgba8::rgb(0xF5F5F7),
            background_panel: Rgba8::rgb(0xFDFDFD),
            background_popup: Rgba8::rgb(0xFDFDFD),
            background_menu: Rgba8::rgb(0xF2F2F2),
            background_toolbar: Rgba8::rgb(0xFDFDFD),

            border: Rgba8::rgb(0xE5E5E8),
            control_background: Rgba8::rgb(0xF5F5F7),
            control_background_hover: Rgba8::rgb(0xEBEBEF),
            control_border: Rgba8::rgb(0xDBDBDF),
            control_background_disabled: Rgba8::rgb(0xAEAEB2),
            separator: Rgba8::rgb(0xE3E3E3),

            task_cancel_background: Rgba8::rgb(0xDC2626),
            task_cancel_border: Rgba8::rgb(0xEF4444),
            task_continue_border: Rgba8::rgb(0x13DD9A),
            task_foreground: Rgba8::rgb(0xFFFFFF),

            overlay_soft: Rgba8::argb(0x30000000),
            overlay_modal: Rgba8::argb(0x80000000),

            checker_base: Rgba8::rgb(0xFFFFFF),
            checker_alt: Rgba8::rgb(0xEBEBEB),
        }
    }
}

/// Fluent's `ToggleSwitch` brushes that ShareX's style leaves alone: those of an off switch, and of any disabled one
/// (ShareX keeps an enabled on switch in the accent colours in every state). Each is Fluent's base colour
/// ([`Palette::text_strong`], `SystemBaseHighColor`: white in the dark theme, black in the light one) at the alpha of
/// its `SystemBase*Color`, so it shows what is under the switch through it. `ToggleSwitchFillOff` and
/// `FillOffPointerOver` are transparent, and `ToggleSwitchContainerBackground` is transparent in every state.
///
/// Measured on the reference (#669) over the Borderless window's 36 (dark) and 253 (light) background, border / fill /
/// knob: off 167 / 36 / 255 and 101 / 253 / 0, with the pointer over it 211 / 36 / 255 and 51 / 253 / 0, pressed
/// 255 / 124 / 255 and 0 / 152 / 0; disabled off 152 / 253 / 152 and on (no border) 202 / 162 (light).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToggleSwitchBrushes {
    /// `ToggleSwitchStrokeOff` (`SystemControlForegroundBaseMediumBrush`, the base colour at 0x99).
    pub stroke_off: Rgba8,
    /// `ToggleSwitchStrokeOffPointerOver` (`SystemControlHighlightBaseMediumHighBrush`, 0xCC).
    pub stroke_off_pointer_over: Rgba8,
    /// `ToggleSwitchStrokeOffPressed` (`SystemControlForegroundBaseHighBrush`).
    pub stroke_off_pressed: Rgba8,
    /// `ToggleSwitchFillOffPressed` (`SystemControlHighlightBaseMediumLowBrush`, 0x66).
    pub fill_off_pressed: Rgba8,
    /// `ToggleSwitchKnobFillOff`, `…PointerOver` and `…Pressed` (`SystemControlHighlightBaseHighBrush` and
    /// `ForegroundBaseHighBrush`): the same base colour in all three.
    pub knob_off: Rgba8,
    /// `ToggleSwitchStrokeOffDisabled` and `KnobFillOffDisabled` (`SystemControlDisabledBaseMediumLowBrush`, 0x66);
    /// `FillOffDisabled` is not set, so the track shows through.
    pub off_disabled: Rgba8,
    /// `ToggleSwitchFillOnDisabled` (`SystemControlDisabledBaseLowBrush`, 0x33); `StrokeOnDisabled` is drawn 0 thick
    /// (`ToggleSwitchOnStrokeThickness`).
    pub fill_on_disabled: Rgba8,
    /// `ToggleSwitchKnobFillOnDisabled` (`SystemControlPageBackgroundBaseLowBrush`, 0x33), over the track's own 0x33.
    pub knob_on_disabled: Rgba8,
}

impl Palette {
    /// Fluent's `ToggleSwitch` brushes for this theme.
    pub fn toggle_switch(&self) -> ToggleSwitchBrushes {
        let base = |alpha: u8| Rgba8 { a: alpha, ..self.text_strong };
        ToggleSwitchBrushes {
            stroke_off: base(0x99),
            stroke_off_pointer_over: base(0xCC),
            stroke_off_pressed: base(0xFF),
            fill_off_pressed: base(0x66),
            knob_off: base(0xFF),
            off_disabled: base(0x66),
            fill_on_disabled: base(0x33),
            knob_on_disabled: base(0x33),
        }
    }
}

/// The backgrounds of a list item in each pointer state, unselected and selected. The unselected ones are Fluent's base
/// colour at an alpha, so they show what is under the item through them; the selected ones are the accent fills
/// `ThemeManager.AddFluentAccentResources` puts in place of Fluent's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListItemBrushes {
    /// At rest and not selected: nothing is drawn.
    pub rest: Rgba8,
    pub pointer_over: Rgba8,
    pub pressed: Rgba8,
    pub selected: Rgba8,
    pub selected_pointer_over: Rgba8,
    pub selected_pressed: Rgba8,
}

/// A list item's state, as Avalonia's `:selected`, `:pointerover` and `:pressed` pseudo-classes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListItemState {
    pub selected: bool,
    pub pointer_over: bool,
    pub pressed: bool,
}

impl ListItemBrushes {
    /// The background of an item in `state`. A press shows only while the pointer is over the item, as `TreeViewItem`'s
    /// pressed setters are on `:pressed /template/ Border#PART_LayoutRoot:pointerover` (a press dragged off the item,
    /// which holds the pointer, shows its rest look), and then wins, as they come after the `:pointerover` ones.
    pub fn background(&self, state: ListItemState) -> Rgba8 {
        let pressed = state.pressed && state.pointer_over;
        match (state.selected, pressed, state.pointer_over) {
            (false, false, false) => self.rest,
            (false, false, true) => self.pointer_over,
            (false, true, _) => self.pressed,
            (true, false, false) => self.selected,
            (true, false, true) => self.selected_pointer_over,
            (true, true, _) => self.selected_pressed,
        }
    }
}

impl Palette {
    /// A `TextBox`'s placeholder: Fluent's `PART_Watermark` draws `TextControlPlaceholderForeground` (the base colour at
    /// 0x99) under its 0.5 opacity, so the base colour at 0x4C. Measured on the C# Hash checker (#1123): #ACACAD at the
    /// darkest over the light #F5F5F7 and #6C6C6C over the dark #2E2E2E.
    pub fn placeholder(&self) -> Rgba8 {
        Rgba8 { a: 0x4C, ..self.text_strong }
    }
}

impl Palette {
    /// `SystemListMediumColor`: the base colour at 0x33, which Fluent's list items take pressed
    /// (`ListBoxItemBackgroundPressed`) and, on a `TreeViewItem`, with the pointer over them. Measured 80 over 36 dark.
    pub fn list_medium(&self) -> Rgba8 {
        Rgba8 { a: 0x33, ..self.text_strong }
    }

    /// Fluent's `TreeViewItem` backgrounds (`TreeViewItemBackground*`), as on Application and Task settings' page list.
    /// The pointer over an item and a press on it both use `SystemControlHighlightListLowRevealBackgroundBrush` and
    /// `…ListMediumRevealBackgroundBrush`, which are both `SystemListMediumColor` (the base colour at 0x33); ShareX
    /// sets the selected ones to the accent fill, `SystemAccentColorLight1` and `SystemAccentColorDark1`.
    ///
    /// Measured on the reference with a real pointer (#697), over the sidebar's 34 (dark) and 253 (light): pointer
    /// over 78 and 202, selected (9,170,255), selected with the pointer over it (34,178,255), pressed (8,153,230) in
    /// both themes. A press on an unselected page selects it at once, so it shows the selected pressed fill; dragged
    /// off the page while held, it shows the selected fill.
    pub fn tree_view_item(&self) -> ListItemBrushes {
        let list_medium = self.list_medium();
        ListItemBrushes {
            rest: Rgba8::TRANSPARENT,
            pointer_over: list_medium,
            pressed: list_medium,
            selected: self.accent_start,
            selected_pointer_over: self.accent_light1,
            selected_pressed: self.accent_dark1,
        }
    }
}

/// Moves `from` toward `to` by `amount` (0..1) per channel, as `AccentPalette.Approach` does.
pub fn approach(from: Rgba8, to: Rgba8, amount: f32) -> Rgba8 {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount).round().clamp(0.0, 255.0) as u8;
    Rgba8 { r: mix(from.r, to.r), g: mix(from.g, to.g), b: mix(from.b, to.b), a: from.a }
}

/// Font sizes. The families are chosen in `sharex_ui` (`default_font_family`).
pub mod fonts {
    /// `ShareX.FontSize.Default`.
    pub const DEFAULT_SIZE: f32 = 13.0;
}

/// A XAML `Thickness`: left, top, right, bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Thickness {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Thickness {
    pub const fn all(v: f32) -> Self {
        Self { left: v, top: v, right: v, bottom: v }
    }
    pub const fn hv(h: f32, v: f32) -> Self {
        Self { left: h, top: v, right: h, bottom: v }
    }
    pub const fn ltrb(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self { left, top, right, bottom }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xaml_colors() {
        assert_eq!(Rgba8::parse("#80000000"), Some(Rgba8::argb(0x80000000)));
        assert_eq!(Rgba8::parse("#ef4444"), Some(Rgba8::rgb(0xEF4444)));
        assert_eq!(Rgba8::parse("#fff"), Some(Rgba8::WHITE));
        assert_eq!(Rgba8::argb(0x80102030).to_hex_argb(), "#80102030");
    }

    /// The grey of `c` drawn over the grey `bg`.
    fn over(c: Rgba8, bg: u8) -> u8 {
        (bg as f32 + (c.r as f32 - bg as f32) * c.a as f32 / 255.0).round() as u8
    }

    #[test]
    fn toggle_switch_brushes_match_the_reference_over_the_window_background() {
        // Measured on the reference's Borderless window (#669): its background is 36 dark and 253 light. Avalonia's
        // anti-aliasing puts the 1px border within 2 of these.
        let dark = Palette::dark().toggle_switch();
        assert_eq!([dark.stroke_off, dark.stroke_off_pointer_over, dark.stroke_off_pressed].map(|c| over(c, 36)), [167, 211, 255]);
        assert_eq!((over(dark.fill_off_pressed, 36), over(dark.knob_off, 36)), (124, 255));
        let light = Palette::light().toggle_switch();
        assert_eq!([light.stroke_off, light.stroke_off_pointer_over, light.stroke_off_pressed].map(|c| over(c, 253)), [101, 51, 0]);
        assert_eq!((over(light.fill_off_pressed, 253), over(light.knob_off, 253)), (152, 0));
        // Disabled (the Directory indexer's "Limit paths to root folder", light): off border and knob 152; on, the
        // track 202 and the knob 162 over it.
        assert_eq!(over(light.off_disabled, 253), 152);
        let track = over(light.fill_on_disabled, 253);
        assert_eq!((track, over(light.knob_on_disabled, track)), (202, 162));
    }

    #[test]
    fn spinner_and_placeholder_brushes_match_the_reference() {
        // The QR code window's size box at 0 (#1112): its disabled down button (Fluent's `RepeatButtonBackgroundDisabled`,
        // the base colour at 0x33, as `sharex_ui::form::number_spinner_look` fills it) over the box's control
        // background: #585858 over the dark #2E2E2E and #C4C4C6 over the light #F5F5F7.
        let (dark, light) = (Palette::dark(), Palette::light());
        assert_eq!(over(Rgba8 { a: 0x33, ..dark.text_strong }, 0x2E), 0x58);
        assert_eq!(over(Rgba8 { a: 0x33, ..light.text_strong }, 0xF5), 0xC4);
        // The Hash checker's placeholders over each theme's control background.
        assert_eq!(over(light.placeholder(), 0xF5), 0xAC);
        assert_eq!(over(dark.placeholder(), 0x2E), 0x6C);
    }

    #[test]
    fn tree_view_item_backgrounds_match_the_reference_settings_page_list() {
        // Measured on Application settings' page list with a real pointer (#697), over the sidebar (34 dark, 253 light).
        let state = |selected, pointer_over, pressed| ListItemState { selected, pointer_over, pressed };
        for (p, sidebar, over_item) in [(Palette::dark(), 34, 78), (Palette::light(), 253, 202)] {
            let b = p.tree_view_item();
            assert_eq!(over(b.background(state(false, false, false)), sidebar), sidebar);
            assert_eq!(over(b.background(state(false, true, false)), sidebar), over_item);
            assert_eq!(over(b.background(state(false, true, true)), sidebar), over_item);
            assert_eq!(b.background(state(true, false, false)), Rgba8::rgb(0x09AAFF));
            assert_eq!(b.background(state(true, true, false)), Rgba8::rgb(0x22B2FF));
            assert_eq!(b.background(state(true, true, true)), Rgba8::rgb(0x0899E6));
            // A press dragged off the item (held) shows the item at rest.
            assert_eq!(b.background(state(true, false, true)), b.selected);
            assert_eq!(b.background(state(false, false, true)), b.rest);
        }
    }
}
