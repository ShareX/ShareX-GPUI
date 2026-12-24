//! The remembered tool options (`ImageEditorOptions` in ShareX), and how each tool uses them.

use crate::model::{ArrowStyle, BorderStyle, CursorType, EditorTool, Shadow, StepType, TextAlignment};
use serde::{Deserialize, Serialize};
use sharex_theme::Rgba8;

/// `ImageEditorOptions.PrimaryColor`.
pub const PRIMARY_COLOR: Rgba8 = Rgba8::rgb(0xF23C3C);
/// `ImageEditorOptions.SecondaryColor`.
pub const SECONDARY_COLOR: Rgba8 = Rgba8::rgb(0xFAFAFA);

mod hex {
    use serde::{Deserialize, Deserializer, Serializer};
    use sharex_theme::Rgba8;

    pub fn serialize<S: Serializer>(c: &Rgba8, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&c.to_hex_argb())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Rgba8, D::Error> {
        let text = String::deserialize(d)?;
        Ok(Rgba8::parse(&text).unwrap_or(Rgba8::TRANSPARENT))
    }
}

/// One toolbar item in the saved toolbar layout (`ImageEditorToolbarItemOptions`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ToolbarItemOptions {
    pub id: String,
    pub begin_group: Option<bool>,
    /// Extra space in pixels around the group separator before this item. Only used when the item begins a group.
    pub spacer_width: i32,
    /// Leaves out the line of the group separator before this item, keeping only its space.
    pub hide_spacer_line: bool,
    pub is_visible: bool,
    pub hotkey: String,
    /// Alternate shortcut. `None` means the item's default, so older settings pick up the ShareX 21 numpad keys.
    pub secondary_hotkey: Option<String>,
}

impl Default for ToolbarItemOptions {
    fn default() -> Self {
        Self { id: String::new(), begin_group: None, spacer_width: 0, hide_spacer_line: false, is_visible: true, hotkey: String::new(), secondary_hotkey: None }
    }
}

/// Serialized with the property names of ShareX's `ImageEditorOptions`, so settings carry over.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct EditorOptions {
    #[serde(with = "tool_serde")]
    pub last_used_annotation_tool: EditorTool,
    pub remember_window_state: bool,
    pub is_window_maximized: bool,
    pub window_width: f64,
    pub window_height: f64,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    pub auto_size_window: bool,
    /// The smaller toolbars of ShareX 21, with the tool options in the toolbar's own row.
    pub compact_toolbar: bool,
    pub show_exit_confirmation: bool,
    pub zoom_to_fit_on_open: bool,
    /// Where the top toolbar was dragged to, from its place centered at the top (`TopToolbarOffsetX`, `TopToolbarOffsetY`).
    pub top_toolbar_offset_x: f64,
    pub top_toolbar_offset_y: f64,
    pub quick_crop: bool,
    pub right_click_deletes_shape: bool,
    pub auto_close_editor_on_task: bool,
    pub auto_copy_image_to_clipboard: bool,
    pub show_insert_image_dialog: bool,
    pub show_notifications: bool,
    pub auto_expand_canvas: bool,
    #[serde(rename = "CanvasFillColorHex", with = "hex")]
    pub canvas_fill_color: Rgba8,
    /// The toolbar layout from the toolbar customization. Empty means the default layout.
    pub toolbar_items: Vec<ToolbarItemOptions>,

    // Shared
    #[serde(rename = "BorderColorHex", with = "hex")]
    pub border_color: Rgba8,
    #[serde(rename = "FillColorHex", with = "hex")]
    pub fill_color: Rgba8,
    pub thickness: i32,
    pub corner_radius: i32,
    pub shadow: bool,
    #[serde(rename = "ShadowColorHex", with = "hex")]
    pub shadow_color: Rgba8,
    pub shadow_blur_radius: f64,
    pub shadow_opacity: f64,
    pub shadow_offset_x: f64,
    pub shadow_offset_y: f64,
    #[serde(with = "border_style_serde")]
    pub border_style: BorderStyle,
    #[serde(with = "arrow_style_serde")]
    pub arrow_style: ArrowStyle,
    pub arrow_rounded_corners: bool,
    pub freehand_arrow: bool,
    #[serde(with = "cursor_type_serde")]
    pub cursor_type: CursorType,

    // Text
    #[serde(rename = "TextBorderColorHex", with = "hex")]
    pub text_border_color: Rgba8,
    #[serde(rename = "TextTextColorHex", with = "hex")]
    pub text_text_color: Rgba8,
    pub text_thickness: i32,
    pub text_font_size: f32,
    pub text_font_family: String,
    pub text_bold: bool,
    pub text_italic: bool,
    #[serde(with = "text_alignment_serde")]
    pub text_horizontal_alignment: TextAlignment,

    // Speech balloon
    #[serde(rename = "SpeechBalloonBorderColorHex", with = "hex")]
    pub speech_balloon_border_color: Rgba8,
    #[serde(rename = "SpeechBalloonFillColorHex", with = "hex")]
    pub speech_balloon_fill_color: Rgba8,
    #[serde(rename = "SpeechBalloonTextColorHex", with = "hex")]
    pub speech_balloon_text_color: Rgba8,
    pub speech_balloon_thickness: i32,
    pub speech_balloon_font_size: f32,
    pub speech_balloon_font_family: String,
    #[serde(with = "text_alignment_serde")]
    pub speech_balloon_text_horizontal_alignment: TextAlignment,
    pub speech_balloon_text_bold: bool,
    pub speech_balloon_text_italic: bool,
    pub speech_balloon_tail: bool,
    /// ShareX's "Auto size to text" option. Not read: a balloon always fits its text as it is typed (D121). It stays
    /// a field so the saved value keeps its place in `ImageEditorOptions` (through `other` it would move to the end
    /// of the object and change the written file).
    pub speech_balloon_auto_size: bool,

    // Step
    #[serde(rename = "StepBorderColorHex", with = "hex")]
    pub step_border_color: Rgba8,
    #[serde(rename = "StepFillColorHex", with = "hex")]
    pub step_fill_color: Rgba8,
    #[serde(rename = "StepTextColorHex", with = "hex")]
    pub step_text_color: Rgba8,
    pub step_thickness: i32,
    pub step_font_size: f32,
    pub step_text_bold: bool,
    #[serde(with = "step_type_serde")]
    pub step_type: StepType,
    pub step_tail: bool,

    // Highlight
    #[serde(rename = "HighlightFillColorHex", with = "hex")]
    pub highlight_fill_color: Rgba8,

    // Effects
    pub blur_strength: f32,
    pub pixelate_strength: f32,
    pub magnifier_strength: f32,
    pub magnifier_ellipse: bool,
    #[serde(rename = "MagnifierBorderColorHex", with = "hex")]
    pub magnifier_border_color: Rgba8,
    pub magnifier_thickness: i32,
    #[serde(with = "border_style_serde")]
    pub magnifier_border_style: BorderStyle,
    pub spotlight_strength: f32,
    pub spotlight_blur: f32,
    pub spotlight_ellipse: bool,

    // Background (`BackgroundSettingsPanel`)
    pub background_margin: f64,
    pub background_padding: f64,
    pub background_smart_padding: bool,
    pub background_rounded_corner: f64,
    pub background_shadow_radius: f64,
    pub background_type: String,
    #[serde(rename = "BackgroundGradientColor1Hex", with = "hex")]
    pub background_gradient_color1: Rgba8,
    #[serde(rename = "BackgroundGradientColor2Hex", with = "hex")]
    pub background_gradient_color2: Rgba8,
    #[serde(rename = "BackgroundColorHex", with = "hex")]
    pub background_color: Rgba8,
    pub background_image_path: String,

    pub recent_image_files: Vec<String>,
    /// `int` as in C#, so a hand-edited negative value reads; the list then keeps no files ([`Self::max_recent_files`]).
    pub max_recent_image_files: i32,
    /// Effect ids of the effect browser's Recent group, newest first (`RecentEffects`).
    pub recent_effects: Vec<String>,
    /// Effect ids of the Favorites group, in the order they were added (`FavoriteEffects`).
    pub favorite_effects: Vec<String>,

    /// Settings this version doesn't know, kept so saving does not drop them.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

/// The effects in Favorites until the user changes them (`ImageEditorOptions.DefaultFavoriteEffects`).
pub const DEFAULT_FAVORITE_EFFECTS: &[&str] = &[
    "resize_image",
    "resize_canvas",
    "crop_image",
    "auto_crop_image",
    "rotate_90_clockwise",
    "rotate_90_counter_clockwise",
    "rotate_180",
    "flip_horizontal",
    "flip_vertical",
];

impl Default for EditorOptions {
    fn default() -> Self {
        Self {
            last_used_annotation_tool: EditorTool::Rectangle,
            remember_window_state: true,
            is_window_maximized: true,
            window_width: 1280.0,
            window_height: 720.0,
            window_x: None,
            window_y: None,
            auto_size_window: false,
            compact_toolbar: false,
            show_exit_confirmation: true,
            zoom_to_fit_on_open: false,
            top_toolbar_offset_x: 0.0,
            top_toolbar_offset_y: 0.0,
            quick_crop: true,
            right_click_deletes_shape: false,
            auto_close_editor_on_task: false,
            auto_copy_image_to_clipboard: false,
            show_insert_image_dialog: true,
            show_notifications: true,
            auto_expand_canvas: true,
            canvas_fill_color: Rgba8::TRANSPARENT,
            toolbar_items: Vec::new(),
            border_color: PRIMARY_COLOR,
            fill_color: Rgba8::TRANSPARENT,
            thickness: 4,
            corner_radius: 4,
            shadow: false,
            shadow_color: Rgba8::argb(0x80000000),
            shadow_blur_radius: 4.0,
            shadow_opacity: 1.0,
            shadow_offset_x: 3.0,
            shadow_offset_y: 3.0,
            border_style: BorderStyle::Solid,
            arrow_style: ArrowStyle::Classic,
            arrow_rounded_corners: true,
            freehand_arrow: false,
            cursor_type: CursorType::Default,
            text_border_color: PRIMARY_COLOR,
            text_text_color: SECONDARY_COLOR,
            text_thickness: 8,
            text_font_size: 48.0,
            text_font_family: "Segoe UI".into(),
            text_bold: true,
            text_italic: false,
            text_horizontal_alignment: TextAlignment::Center,
            speech_balloon_border_color: Rgba8::TRANSPARENT,
            speech_balloon_fill_color: PRIMARY_COLOR,
            speech_balloon_text_color: SECONDARY_COLOR,
            speech_balloon_thickness: 4,
            speech_balloon_font_size: 48.0,
            speech_balloon_font_family: "Segoe UI".into(),
            speech_balloon_text_horizontal_alignment: TextAlignment::Center,
            speech_balloon_text_bold: true,
            speech_balloon_text_italic: false,
            speech_balloon_tail: true,
            speech_balloon_auto_size: false,
            step_border_color: Rgba8::TRANSPARENT,
            step_fill_color: PRIMARY_COLOR,
            step_text_color: SECONDARY_COLOR,
            step_thickness: 4,
            step_font_size: 30.0,
            step_text_bold: true,
            step_type: StepType::Numeric,
            step_tail: true,
            highlight_fill_color: Rgba8::rgb(0xFFFF00),
            blur_strength: 30.0,
            pixelate_strength: 20.0,
            magnifier_strength: 2.0,
            magnifier_ellipse: false,
            magnifier_border_color: Rgba8::TRANSPARENT,
            magnifier_thickness: 4,
            magnifier_border_style: BorderStyle::Solid,
            spotlight_strength: 30.0,
            spotlight_blur: 0.0,
            spotlight_ellipse: false,
            background_margin: 80.0,
            background_padding: 40.0,
            background_smart_padding: true,
            background_rounded_corner: 20.0,
            background_shadow_radius: 30.0,
            background_type: "Transparent".into(),
            background_gradient_color1: Rgba8::rgb(0xDD2476),
            background_gradient_color2: Rgba8::rgb(0xFF512F),
            background_color: Rgba8::rgb(0x222222),
            background_image_path: String::new(),
            recent_image_files: Vec::new(),
            max_recent_image_files: 10,
            recent_effects: Vec::new(),
            favorite_effects: DEFAULT_FAVORITE_EFFECTS.iter().map(|s| s.to_string()).collect(),
            other: serde_json::Map::new(),
        }
    }
}

macro_rules! enum_serde {
    ($module:ident, $ty:ty, [$($variant:ident),*]) => {
        mod $module {
            use serde::{Deserialize, Deserializer, Serializer};
            use crate::model::*;
            pub fn serialize<S: Serializer>(v: &$ty, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(match v { $(<$ty>::$variant => stringify!($variant),)* })
            }
            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<$ty, D::Error> {
                // ShareX writes enums as names; numbers are accepted too.
                let v = serde_json::Value::deserialize(d)?;
                let all = [$(<$ty>::$variant),*];
                Ok(match v {
                    serde_json::Value::String(s) => all.into_iter().find(|x| format!("{x:?}") == s).unwrap_or_default(),
                    serde_json::Value::Number(n) => n.as_u64().and_then(|i| all.get(i as usize).copied()).unwrap_or_default(),
                    _ => Default::default(),
                })
            }
        }
    };
}

enum_serde!(border_style_serde, BorderStyle, [Solid, Dash, Dot, DashDot, DashDotDot]);
enum_serde!(arrow_style_serde, ArrowStyle, [Classic, Modern, Double, Basic, Line]);
enum_serde!(step_type_serde, StepType, [Numeric, UppercaseLetter, LowercaseLetter, UppercaseRoman, LowercaseRoman]);
enum_serde!(text_alignment_serde, TextAlignment, [Left, Center, Right]);
enum_serde!(cursor_type_serde, CursorType, [AppStarting, Arrow, Cross, Default, Hand, Help, HSplit, IBeam, No, NoMove2D, NoMoveHoriz, NoMoveVert, PanEast, PanNE, PanNorth, PanNW, PanSE, PanSouth, PanSW, PanWest, SizeAll, SizeNESW, SizeNS, SizeNWSE, SizeWE, UpArrow, VSplit, WaitCursor]);
enum_serde!(tool_serde, EditorTool, [Select, Rectangle, Ellipse, Line, Arrow, Freehand, Text, SpeechBalloon, Step, Image, Clone, Emoji, Cursor, Highlight, SmartEraser, Blur, Pixelate, Magnify, Spotlight, Crop, CutOut]);

/// Which option controls a tool shows (`MainViewModel.ToolOptions`: ShowBorderColor, ShowFillColor, ...).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ToolOptionVisibility {
    pub strength: bool,
    pub border_color: bool,
    pub fill_color: bool,
    pub text_color: bool,
    pub thickness: bool,
    pub border_style: bool,
    pub corner_radius: bool,
    pub font_family: bool,
    pub text_alignment: bool,
    pub arrow_style: bool,
    pub cursor_type: bool,
    pub font_size: bool,
    pub text_style: bool,
    pub step_type: bool,
    pub step_start: bool,
    pub spotlight_blur: bool,
    pub effect_ellipse: bool,
    pub arrow_rounded_corners: bool,
    pub freehand_arrow: bool,
    pub speech_balloon_tail: bool,
    pub shadow: bool,
}

impl ToolOptionVisibility {
    pub fn for_tool(tool: EditorTool) -> Self {
        let mut v = Self::default();
        match tool {
            EditorTool::Rectangle => {
                v.border_color = true;
                v.fill_color = true;
                v.thickness = true;
                v.border_style = true;
                v.corner_radius = true;
                v.shadow = true;
            }
            EditorTool::Ellipse => {
                v.border_color = true;
                v.fill_color = true;
                v.thickness = true;
                v.border_style = true;
                v.shadow = true;
            }
            EditorTool::Line => {
                v.border_color = true;
                v.thickness = true;
                v.border_style = true;
                v.shadow = true;
            }
            EditorTool::Arrow => {
                v.border_color = true;
                v.thickness = true;
                v.arrow_style = true;
                v.arrow_rounded_corners = true;
                v.shadow = true;
            }
            EditorTool::Freehand => {
                v.border_color = true;
                v.thickness = true;
                v.border_style = true;
                v.freehand_arrow = true;
                v.shadow = true;
            }
            EditorTool::Text => {
                v.border_color = true;
                v.text_color = true;
                v.thickness = true;
                v.font_family = true;
                v.text_alignment = true;
                v.font_size = true;
                v.text_style = true;
                v.shadow = true;
            }
            EditorTool::SpeechBalloon => {
                v.border_color = true;
                v.fill_color = true;
                v.text_color = true;
                v.thickness = true;
                v.font_family = true;
                v.text_alignment = true;
                v.font_size = true;
                v.text_style = true;
                v.corner_radius = true;
                v.speech_balloon_tail = true;
                v.shadow = true;
            }
            EditorTool::Step => {
                v.border_color = true;
                v.fill_color = true;
                v.text_color = true;
                v.thickness = true;
                v.font_size = true;
                v.text_style = true;
                v.speech_balloon_tail = true;
                v.step_type = true;
                v.step_start = true;
                v.shadow = true;
            }
            EditorTool::Cursor => v.cursor_type = true,
            EditorTool::Highlight => v.fill_color = true,
            EditorTool::Blur | EditorTool::Pixelate => v.strength = true,
            EditorTool::Magnify => {
                v.strength = true;
                v.border_color = true;
                v.thickness = true;
                v.border_style = true;
                v.effect_ellipse = true;
            }
            EditorTool::Spotlight => {
                v.strength = true;
                v.spotlight_blur = true;
                v.effect_ellipse = true;
            }
            EditorTool::Select
            | EditorTool::Image
            | EditorTool::Emoji
            | EditorTool::Clone
            | EditorTool::SmartEraser
            | EditorTool::Crop
            | EditorTool::CutOut => {}
        }
        v
    }

    /// Whether the options row is shown at all.
    pub fn any(&self) -> bool {
        *self != Self::default()
    }
}

impl EditorOptions {
    /// How many recent image files the list keeps: `MaxRecentImageFiles`, with a negative value as none. C#'s
    /// `AddRecentImageFile` puts the file first and then throws on a negative value (`RemoveRange` with a negative
    /// index), so its list is never trimmed again; keeping none is the safe reading of a value only a hand edit makes.
    pub fn max_recent_files(&self) -> usize {
        usize::try_from(self.max_recent_image_files).unwrap_or(0)
    }

    pub fn shadow_settings(&self) -> Shadow {
        Shadow {
            color: self.shadow_color,
            blur_radius: self.shadow_blur_radius as f32,
            opacity: self.shadow_opacity as f32,
            offset_x: self.shadow_offset_x as f32,
            offset_y: self.shadow_offset_y as f32,
        }
    }

    /// The reverse of [`EditorOptions::shadow_settings`].
    pub fn set_shadow_settings(&mut self, shadow: Shadow) {
        self.shadow_color = shadow.color;
        self.shadow_blur_radius = shadow.blur_radius.into();
        self.shadow_opacity = shadow.opacity.into();
        self.shadow_offset_x = shadow.offset_x.into();
        self.shadow_offset_y = shadow.offset_y.into();
    }

    /// The border color the tool uses.
    pub fn border_color_for(&self, tool: EditorTool) -> Rgba8 {
        match tool {
            EditorTool::Text => self.text_border_color,
            EditorTool::SpeechBalloon => self.speech_balloon_border_color,
            EditorTool::Step => self.step_border_color,
            EditorTool::Magnify => self.magnifier_border_color,
            _ => self.border_color,
        }
    }

    pub fn set_border_color_for(&mut self, tool: EditorTool, color: Rgba8) {
        match tool {
            EditorTool::Text => self.text_border_color = color,
            EditorTool::SpeechBalloon => self.speech_balloon_border_color = color,
            EditorTool::Step => self.step_border_color = color,
            EditorTool::Magnify => self.magnifier_border_color = color,
            _ => self.border_color = color,
        }
    }

    pub fn fill_color_for(&self, tool: EditorTool) -> Rgba8 {
        match tool {
            EditorTool::Step => self.step_fill_color,
            EditorTool::SpeechBalloon => self.speech_balloon_fill_color,
            EditorTool::Highlight => self.highlight_fill_color,
            _ => self.fill_color,
        }
    }

    pub fn set_fill_color_for(&mut self, tool: EditorTool, color: Rgba8) {
        match tool {
            EditorTool::Step => self.step_fill_color = color,
            EditorTool::SpeechBalloon => self.speech_balloon_fill_color = color,
            EditorTool::Highlight => self.highlight_fill_color = color,
            _ => self.fill_color = color,
        }
    }

    pub fn text_color_for(&self, tool: EditorTool) -> Rgba8 {
        match tool {
            EditorTool::Step => self.step_text_color,
            EditorTool::SpeechBalloon => self.speech_balloon_text_color,
            _ => self.text_text_color,
        }
    }

    pub fn set_text_color_for(&mut self, tool: EditorTool, color: Rgba8) {
        match tool {
            EditorTool::Step => self.step_text_color = color,
            EditorTool::SpeechBalloon => self.speech_balloon_text_color = color,
            _ => self.text_text_color = color,
        }
    }

    pub fn thickness_for(&self, tool: EditorTool) -> i32 {
        match tool {
            EditorTool::Text => self.text_thickness,
            EditorTool::SpeechBalloon => self.speech_balloon_thickness,
            EditorTool::Step => self.step_thickness,
            EditorTool::Magnify => self.magnifier_thickness,
            _ => self.thickness,
        }
    }

    pub fn set_thickness_for(&mut self, tool: EditorTool, value: i32) {
        match tool {
            EditorTool::Text => self.text_thickness = value,
            EditorTool::SpeechBalloon => self.speech_balloon_thickness = value,
            EditorTool::Step => self.step_thickness = value,
            EditorTool::Magnify => self.magnifier_thickness = value,
            _ => self.thickness = value,
        }
    }

    /// The border style the tool uses: Magnify keeps its own (`MagnifierBorderStyle`), the other tools share one.
    pub fn border_style_for(&self, tool: EditorTool) -> BorderStyle {
        match tool {
            EditorTool::Magnify => self.magnifier_border_style,
            _ => self.border_style,
        }
    }

    /// `OnSelectedBorderStyleChanged`: remembers `style` for the tools that have a border style.
    pub fn set_border_style_for(&mut self, tool: EditorTool, style: BorderStyle) {
        match tool {
            EditorTool::Magnify => self.magnifier_border_style = style,
            EditorTool::Rectangle | EditorTool::Ellipse | EditorTool::Line | EditorTool::Freehand => self.border_style = style,
            _ => {}
        }
    }

    /// The strength slider value of an effect tool and its maximum.
    pub fn strength_for(&self, tool: EditorTool) -> Option<(f32, f32)> {
        match tool {
            EditorTool::Blur => Some((self.blur_strength, 200.0)),
            EditorTool::Pixelate => Some((self.pixelate_strength, 200.0)),
            EditorTool::Magnify => Some((self.magnifier_strength, 10.0)),
            EditorTool::Spotlight => Some((self.spotlight_strength, 100.0)),
            _ => None,
        }
    }

    pub fn set_strength_for(&mut self, tool: EditorTool, value: f32) {
        match tool {
            EditorTool::Blur => self.blur_strength = value,
            EditorTool::Pixelate => self.pixelate_strength = value,
            EditorTool::Magnify => self.magnifier_strength = value,
            EditorTool::Spotlight => self.spotlight_strength = value,
            _ => {}
        }
    }

    pub fn effect_ellipse_for(&self, tool: EditorTool) -> bool {
        match tool {
            EditorTool::Magnify => self.magnifier_ellipse,
            EditorTool::Spotlight => self.spotlight_ellipse,
            _ => false,
        }
    }

    pub fn text_alignment(&self) -> TextAlignment {
        self.text_horizontal_alignment
    }

    /// The text formatting a text-bearing tool (text, speech balloon, step) creates annotations with.
    pub fn text_style_for(&self, tool: EditorTool) -> crate::model::TextStyle {
        use crate::model::TextStyle;
        match tool {
            EditorTool::SpeechBalloon => TextStyle {
                color: self.speech_balloon_text_color,
                font_family: self.speech_balloon_font_family.clone(),
                font_size: self.speech_balloon_font_size,
                bold: self.speech_balloon_text_bold,
                italic: self.speech_balloon_text_italic,
                alignment: self.speech_balloon_text_horizontal_alignment,
            },
            EditorTool::Step => TextStyle {
                color: self.step_text_color,
                font_family: self.text_font_family.clone(),
                font_size: self.step_font_size,
                bold: self.step_text_bold,
                italic: false,
                alignment: TextAlignment::Center,
            },
            _ => TextStyle {
                color: self.text_text_color,
                font_family: self.text_font_family.clone(),
                font_size: self.text_font_size,
                bold: self.text_bold,
                italic: self.text_italic,
                alignment: self.text_horizontal_alignment,
            },
        }
    }

    /// Changes the remembered text formatting of `tool`.
    pub fn update_text_style_for(&mut self, tool: EditorTool, f: impl FnOnce(&mut crate::model::TextStyle)) {
        let mut s = self.text_style_for(tool);
        f(&mut s);
        match tool {
            EditorTool::SpeechBalloon => {
                self.speech_balloon_text_color = s.color;
                self.speech_balloon_font_family = s.font_family;
                self.speech_balloon_font_size = s.font_size;
                self.speech_balloon_text_bold = s.bold;
                self.speech_balloon_text_italic = s.italic;
                self.speech_balloon_text_horizontal_alignment = s.alignment;
            }
            EditorTool::Step => {
                self.step_text_color = s.color;
                self.step_font_size = s.font_size;
                self.step_text_bold = s.bold;
            }
            _ => {
                self.text_text_color = s.color;
                self.text_font_family = s.font_family;
                self.text_font_size = s.font_size;
                self.text_bold = s.bold;
                self.text_italic = s.italic;
                self.text_horizontal_alignment = s.alignment;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnify_keeps_its_own_border_style() {
        let json = r##"{"BorderStyle":"Dot","MagnifierBorderStyle":"DashDot"}"##;
        let mut o: EditorOptions = serde_json::from_str(json).unwrap();
        assert_eq!(o.border_style_for(EditorTool::Magnify), BorderStyle::DashDot);
        assert_eq!(o.border_style_for(EditorTool::Rectangle), BorderStyle::Dot);

        o.set_border_style_for(EditorTool::Magnify, BorderStyle::Dash);
        assert_eq!((o.magnifier_border_style, o.border_style), (BorderStyle::Dash, BorderStyle::Dot));
        o.set_border_style_for(EditorTool::Freehand, BorderStyle::DashDotDot);
        assert_eq!((o.magnifier_border_style, o.border_style), (BorderStyle::Dash, BorderStyle::DashDotDot));
        // Tools without a border style remember nothing.
        o.set_border_style_for(EditorTool::Arrow, BorderStyle::Solid);
        assert_eq!((o.magnifier_border_style, o.border_style), (BorderStyle::Dash, BorderStyle::DashDotDot));

        // The saved file keeps both under their ShareX keys.
        let text = serde_json::to_string(&o).unwrap();
        assert!(text.contains(r#""MagnifierBorderStyle":"Dash""#), "{text}");
        assert!(text.contains(r#""BorderStyle":"DashDotDot""#), "{text}");
        let back: EditorOptions = serde_json::from_str(&text).unwrap();
        assert_eq!((back.magnifier_border_style, back.border_style), (BorderStyle::Dash, BorderStyle::DashDotDot));
    }

    #[test]
    fn reads_sharex_json() {
        let json = r##"{"BorderColorHex":"#FF00FF00","Thickness":7,"ArrowStyle":"Modern","StepType":3,"Unknown":1}"##;
        let o: EditorOptions = serde_json::from_str(json).unwrap();
        assert_eq!(o.border_color, Rgba8::rgb(0x00FF00));
        assert_eq!(o.thickness, 7);
        assert_eq!(o.arrow_style, ArrowStyle::Modern);
        assert_eq!(o.step_type, StepType::UppercaseRoman);
        assert_eq!(o.text_font_size, 48.0);
    }

    #[test]
    fn a_negative_max_recent_image_files_reads_and_keeps_none() {
        let o: EditorOptions = serde_json::from_str(r#"{"MaxRecentImageFiles":-3,"RecentImageFiles":["a.png"]}"#).unwrap();
        assert_eq!(o.max_recent_image_files, -3);
        assert_eq!(o.max_recent_files(), 0);
        assert_eq!(o.recent_image_files, ["a.png"]);
        // The value is kept as written.
        assert!(serde_json::to_string(&o).unwrap().contains(r#""MaxRecentImageFiles":-3"#));
        assert_eq!(EditorOptions::default().max_recent_files(), 10);
    }

    #[test]
    fn the_saved_speech_balloon_auto_size_keeps_its_value_and_place() {
        let json = r##"{"SpeechBalloonTail":true,"SpeechBalloonAutoSize":true,"StepBorderColorHex":"#00000000"}"##;
        let o: EditorOptions = serde_json::from_str(json).unwrap();
        assert!(o.speech_balloon_auto_size);
        assert!(!o.other.contains_key("SpeechBalloonAutoSize"));
        let text = serde_json::to_string(&o).unwrap();
        let tail = text.find("\"SpeechBalloonTail\"").unwrap();
        let auto_size = text.find("\"SpeechBalloonAutoSize\":true").unwrap();
        let step = text.find("\"StepBorderColorHex\"").unwrap();
        assert!(tail < auto_size && auto_size < step, "{text}");
        assert!(!EditorOptions::default().speech_balloon_auto_size);
    }
}
