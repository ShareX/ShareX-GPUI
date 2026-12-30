//! ShareX UI building blocks for GPUI: the theme global, icons, and controls styled like the Avalonia
//! ShareX controls (`ShareX.Avalonia/Theming/ControlStyles.axaml`).

pub mod a11y;
pub mod bidi;
pub mod auto_complete;
pub mod border;
pub mod code_menu;
pub mod color_picker;
pub mod close_shortcut;
pub mod edit_menu;
pub mod combo;
pub mod date_picker;
pub mod controls;
pub mod cursor;
pub mod dismiss;
pub mod dialog;
pub mod drop_target;
pub mod edit_combo;
pub mod escape;
pub mod fields;
pub mod file_drag;
pub mod file_uri;
pub mod flyout;
pub mod focus;
pub mod form;
pub mod hold_repeat;
pub mod list_item;
pub mod keys;
pub mod numeric;
pub mod open_dialog;
pub mod pointer;
pub mod own_frame;
pub mod progress;
pub mod settings;
pub mod shadow;
mod settings_nav;
pub mod single_window;
pub mod size_to_content;
pub mod slider;
pub mod tool_grid;
pub mod hairline;
mod element;
pub mod layout_round;
pub mod line_text;
pub mod icon;
pub mod large_stack;
pub mod launch;
pub mod menu;
pub mod message_box;
pub mod rounded_text;
pub mod save_dialog;
pub mod scroll_bar;
pub mod selectable_text;
pub mod text_area;
pub mod text_links;
pub mod text_menu;
pub mod text_selection;
pub mod text_undo;
pub mod tooltip;
pub mod vector;
pub mod wheel;
pub mod window_icon;
pub mod window_place;
mod sys;

pub use sys::{application, file_thumbnail, native, set_max_size, set_min_size, FILE_THUMBNAILS};

pub use icon::{icon, Icon};
pub use launch::run;

use gpui::{App, Global, Hsla, Rgba};
use sharex_icons::IconPack;
use sharex_theme::{Density, Palette, Rgba8, ThemeKind};

/// The current theme, as a GPUI global.
#[derive(Clone, Debug)]
pub struct Theme {
    pub palette: Palette,
    pub icon_pack: IconPack,
    /// The `ShareX.Density.*` values for the configured spacing (`ThemeManager.ApplySpacing`). Views read their
    /// spacing from here instead of hard-coding the default.
    pub density: Density,
    /// The UI font family: Segoe UI where available, otherwise Inter.
    pub font_family: &'static str,
    /// The font's natural line spacing relative to its size, which Avalonia uses for `TextBlock` lines
    /// (Segoe UI: (2210 + 514) / 2048; Inter: 1.21).
    pub line_height: f32,
    /// The font of text that is not a `TextBlock`: text boxes and the string content of buttons, check boxes, combo
    /// boxes and menu items, which Avalonia's `ContentPresenter` and `TextPresenter` draw in the application's default
    /// font (Inter, `WithInterFont`), not in `ShareX.FontFamily.Default`.
    pub content_font_family: &'static str,
    /// The line spacing of `content_font_family`.
    pub content_line_height: f32,
    /// `ShareX.FontSize.Default`: the size of text in ShareX's global `TextBlock` style, which no window overrides but
    /// the Photo editor.
    pub font_size: f32,
    /// `ThemeOptions.AlwaysExpandScrollBars`: scroll bars stay expanded beside the content instead of a thin line
    /// over it that expands on hover (`scroll_bar`).
    pub always_expand_scroll_bars: bool,
}

impl Global for Theme {}

impl Theme {
    pub fn new(kind: ThemeKind) -> Self {
        Self {
            palette: Palette::get(kind),
            icon_pack: IconPack::Modern,
            density: Density::default(),
            font_family: default_font_family(),
            line_height: default_line_height(),
            content_font_family: fonts::INTER,
            content_line_height: fonts::INTER_LINE_HEIGHT,
            font_size: sharex_theme::fonts::DEFAULT_SIZE,
            always_expand_scroll_bars: false,
        }
    }

    pub fn get(cx: &App) -> &Theme {
        cx.global::<Theme>()
    }

    pub fn init(cx: &mut App, kind: ThemeKind) {
        fonts::load(cx);
        focus::init(cx);
        date_picker::init(cx);
        cx.set_global(Theme::new(kind));
        text_selection::init(cx);
        text_undo::init(cx);
        close_shortcut::init(cx);
    }
}

/// Whether the pointer has left `window`, by the window's own hover flag (Windows, Linux, FreeBSD): a view that tracks
/// the pointer checks this when it renders, because the element hover GPUI keeps on X11 and Wayland can come back after a
/// `MouseExitEvent`.
pub fn pointer_left_window(window: &gpui::Window) -> bool {
    sys::pointer_left_window(window)
}

/// Runs `then` once the window `opening` opens, with its handle, or with the error when it could not open. GPUI Fast
/// opens a window asynchronously: `App::open_window` gives a task that opens it on the next turn of the main thread,
/// outside the caller's update, and dropping that task cancels the window, so it must be awaited or detached. A window
/// that exists once at a time asks [`single_window::begin`] first, so two requests in one turn open one window.
pub fn when_open<T: 'static>(
    opening: gpui::Task<anyhow::Result<T>>,
    cx: &mut App,
    then: impl FnOnce(anyhow::Result<T>, &mut App) + 'static,
) {
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| then(opened, cx));
    })
    .detach();
}

/// An RGBA image as a GPUI image, which holds BGRA: red and blue trade places.
pub fn to_render_image(mut rgba: image::RgbaImage) -> std::sync::Arc<gpui::RenderImage> {
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    std::sync::Arc::new(gpui::RenderImage::new([image::Frame::new(rgba)]))
}

/// Opens a window whose handle the caller doesn't need ([`when_open`]), and logs the error when it could not open
/// (`what` names the window).
pub fn open_detached<T: 'static>(opening: gpui::Task<anyhow::Result<T>>, what: &'static str, cx: &mut App) {
    when_open(opening, cx, move |opened, _| {
        if let Err(e) = opened {
            log::error!("opening the {what} failed: {e:#}");
        }
    });
}

/// The bundled fonts, and the one way ShareX picks a font for GPUI to shape text with.
///
/// The reference shapes every text with HarfBuzz, which kerns by default. GPUI's DirectWrite backend gives each run its
/// own list of OpenType features (`liga`, `clig` and `calt`), and DirectWrite applies no `kern` unless the list has it,
/// so text on Windows comes out a little wider than the reference's: "Screen recording (GIF)..." in Inter 13 is 150.28
/// unkerned and 149.61 kerned, as in the reference, which puts the Capture menu at 279 instead of 278 (#1089).
/// CoreText and cosmic-text kern by default, so asking for `kern` there changes nothing.
///
/// So text is set in a font family only through [`fonts::TextFont::text_font`], a hand-built [`gpui::Font`] comes from
/// [`fonts::font`], and a width measured before a window shapes the text comes from [`fonts::Shaper`]
/// (`tests/kerning_guard.rs` keeps it so).
pub mod fonts {
    use gpui::{App, Font, FontFeatureTag, FontFeatures, SharedString, Styled, TextRun, WindowTextSystem};
    use std::borrow::Cow;
    use std::sync::LazyLock;

    const KERN: FontFeatureTag = FontFeatureTag::expect_valid(*b"kern");
    static FEATURES: LazyLock<FontFeatures> = LazyLock::new(|| FontFeatures::new([(KERN, 1)]));

    /// The OpenType features text is shaped with: kerning on, as HarfBuzz shapes it.
    pub fn features() -> FontFeatures {
        FEATURES.clone()
    }

    /// `features` with `kern` turned on and the rest kept.
    pub fn kerned(features: &FontFeatures) -> FontFeatures {
        if features.tag_value_list().iter().any(|&(tag, value)| tag == KERN && value == 1) {
            return features.clone();
        }
        FontFeatures::new(
            features
                .tag_value_list()
                .iter()
                .copied()
                .filter(|&(tag, _)| tag != KERN)
                .chain([(KERN, 1)]),
        )
    }

    /// The monospace family of this system (`ShareX.FontFamily.Monospace`), for hashes, hex colours and code.
    pub fn monospace() -> &'static str {
        if cfg!(target_os = "windows") {
            "Cascadia Mono"
        } else if cfg!(target_os = "macos") {
            "Menlo"
        } else {
            "DejaVu Sans Mono"
        }
    }

    /// `family` at the normal weight, with the [`features`] text is shaped with: the font of a `TextRun` or a
    /// measurement. Set the weight or style with struct update syntax (`Font { weight, ..fonts::font(family) }`).
    pub fn font(family: impl Into<SharedString>) -> Font {
        Font { features: features(), ..gpui::font(family) }
    }

    /// Sets an element's font family as ShareX sets every one: with the [`features`] text is shaped with, which the
    /// element's text inherits along with the family.
    pub trait TextFont: Styled + Sized {
        fn text_font(self, family: impl Into<SharedString>) -> Self {
            self.font_family(family).font_features(features())
        }
    }

    impl<E: Styled> TextFont for E {}

    /// Lines shaped as a window shapes them (kerned), for a size measured before the text is in a window, such as a
    /// menu's before it opens. A glyph's advance is the same with or without a window; only shaping kerns.
    pub struct Shaper(WindowTextSystem);

    impl Shaper {
        pub fn new(cx: &App) -> Self {
            Shaper(WindowTextSystem::new(cx.text_system().clone()))
        }

        /// The width of one line of `text` in `font` at `size` (any line breaks are measured as spaces).
        pub fn width(&self, text: &str, font: &Font, size: f32) -> f32 {
            line_width(&self.0, text, font, size)
        }
    }

    /// The width of one line of `text` in `font` at `size` as `system` shapes it (line breaks as spaces).
    pub fn line_width(system: &WindowTextSystem, text: &str, font: &Font, size: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let text: SharedString = if text.contains(['\n', '\r']) { text.replace(['\r', '\n'], " ").into() } else { SharedString::from(text.to_owned()) };
        let run = TextRun { len: text.len(), font: font.clone(), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
        f32::from(system.layout_line(text, gpui::px(size), &[run], None).width)
    }

    /// `text` shortened from its start to fit `max_width`, as Avalonia's `TextTrimming.LeadingCharacterEllipsis` trims
    /// a `TextBlock` with a `MaxWidth` (a path whose file name has to stay readable): the text as it is when it fits,
    /// else "…" and as much of its end as fits after it. `width` measures one shaped line ([`Shaper::width`],
    /// [`line_width`]).
    pub fn leading_ellipsis(text: &str, max_width: f32, width: impl Fn(&str) -> f32) -> String {
        if width(text) <= max_width {
            return text.to_string();
        }
        // Where each shorter end starts; the longer the end, the wider, so the first start that fits is the answer.
        let starts: Vec<usize> = text.char_indices().map(|(i, _)| i).skip(1).collect();
        let fits = |start: usize| width(&format!("…{}", &text[start..])) <= max_width;
        let (mut lo, mut hi) = (0, starts.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if fits(starts[mid]) { hi = mid } else { lo = mid + 1 }
        }
        format!("…{}", starts.get(lo).map_or("", |&start| &text[start..]))
    }

    /// Inter as `Avalonia.Fonts.Inter` 12.1.6 ships it (the reference's default font, version 3.019), under the SIL
    /// Open Font License (`assets/fonts/Inter-LICENSE.txt`). The reference reaches the Regular, SemiBold and Bold
    /// faces: Avalonia files each face under its typographic family name as well (name ID 16, "Inter" in all of
    /// them), so SemiBold text in Inter is drawn with the real SemiBold face, at its own widths (#575; the label of
    /// a plain `CheckBox`, a `ToggleSwitch` header, a `Button.primary`). Thin, Light and Medium are never asked for.
    pub const INTER: &str = "Inter";
    /// Inter's line spacing relative to its size: (ascender 1984 + descender 494) / 2048.
    pub const INTER_LINE_HEIGHT: f32 = 2478.0 / 2048.0;

    /// The font files of [`INTER`] (Regular, SemiBold and Bold), also for text drawn outside GPUI (the Stats
    /// window's snapshot).
    pub static FILES: [&[u8]; 3] = [
        include_bytes!("../assets/fonts/Inter-Regular.ttf"),
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
        include_bytes!("../assets/fonts/Inter-Bold.ttf"),
    ];

    /// The font a password box draws its mask in while it has text: C#'s `PasswordChar="●"` (U+25CF) in Inter. GPUI
    /// Kit's masked input draws a fixed U+2022 (•) per character and has no setting for it; this font, built from
    /// Inter by `scripts/password-mask-font.py`, draws U+2022 as Inter's ● with its advance and has Inter's vertical
    /// metrics, so the box only changes the look of its dots (#698). It also keeps Inter's `m`, which GPUI's macOS and
    /// Linux text systems ask every font for. The kit still lays out, selects and hides the value from the clipboard and
    /// from assistive technology as it does in any masked box.
    pub const PASSWORD_MASK: &str = "ShareX Password Mask";
    /// The file of [`PASSWORD_MASK`], a modified Inter under the same SIL Open Font License (`assets/fonts/Inter-LICENSE.txt`).
    pub static PASSWORD_MASK_FILE: &[u8] = include_bytes!("../assets/fonts/ShareXPasswordMask.ttf");

    struct Loaded;
    impl gpui::Global for Loaded {}

    /// Adds the bundled fonts to the text system, once.
    pub fn load(cx: &mut App) {
        if cx.has_global::<Loaded>() {
            return;
        }
        let files = FILES.iter().chain([&PASSWORD_MASK_FILE]).map(|f| Cow::Borrowed(*f)).collect();
        if let Err(e) = cx.text_system().add_fonts(files) {
            log::error!("loading the bundled fonts failed: {e:#}");
        }
        cx.set_global(Loaded);
    }
}

/// `ShareX.FontFamily.Default`: `Segoe UI, Inter`.
fn default_font_family() -> &'static str {
    if cfg!(target_os = "windows") { "Segoe UI" } else { "Inter" }
}

/// The natural line spacing of [`default_font_family`] relative to its size: Segoe UI's (2210 + 514) / 2048, or Inter's.
fn default_line_height() -> f32 {
    if default_font_family() == "Segoe UI" { 2724.0 / 2048.0 } else { fonts::INTER_LINE_HEIGHT }
}

/// Text drawn like Avalonia's `ContentPresenter` and `TextPresenter` draw it: in Inter with Inter's line spacing
/// (text boxes and the string content of buttons, check boxes and combo boxes).
pub fn content_text<E: gpui::Styled>(element: E) -> E {
    fonts::TextFont::text_font(element, fonts::INTER).line_height(gpui::relative(fonts::INTER_LINE_HEIGHT))
}

/// Converts a theme color to a GPUI color.
pub fn rgba8(c: Rgba8) -> Rgba {
    Rgba { r: c.r as f32 / 255.0, g: c.g as f32 / 255.0, b: c.b as f32 / 255.0, a: c.a as f32 / 255.0 }
}

pub fn hsla(c: Rgba8) -> Hsla {
    rgba8(c).into()
}

/// `ShareX.Brush.Accent`: the accent gradient from the top-left to the bottom-right corner.
pub fn accent_gradient(p: &Palette) -> gpui::Background {
    gpui::linear_gradient(135.0, gpui::linear_color_stop(hsla(p.accent_start), 0.0), gpui::linear_color_stop(hsla(p.accent_end), 1.0))
        .color_space(gpui::ColorSpace::Srgb)
}

#[cfg(test)]
mod fonts_tests {
    use super::fonts::leading_ellipsis;

    #[test]
    fn a_long_path_keeps_its_end_after_an_ellipsis() {
        // Every character 6px wide: 120px hold "…" and 19 characters.
        let w = |s: &str| 6.0 * s.chars().count() as f32;
        assert_eq!(leading_ellipsis("C:\\a.png", 343.0, w), "C:\\a.png");
        let long = format!("C:\\{}\\image.png", "x".repeat(60));
        let short = leading_ellipsis(&long, 120.0, w);
        assert_eq!(short.chars().count(), 20);
        assert!(short.starts_with('…') && short.ends_with("\\image.png"), "{short}");
        // Exactly as wide as the room still fits; not even the ellipsis and one character leaves the ellipsis.
        assert_eq!(leading_ellipsis("abcd", 24.0, w), "abcd");
        assert_eq!(leading_ellipsis("abcd", 11.0, w), "…");
        // Characters of several bytes are cut whole.
        assert_eq!(leading_ellipsis("ééééé", 18.0, w), "…éé");
    }
}
