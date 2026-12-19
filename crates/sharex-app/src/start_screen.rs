//! The start screen (`ShareX/Presentation/StartScreen`): shown before anything else on the first run, while
//! `ShowStartScreen` is on, and never with `-sandbox`. It offers the theme, accent color, icon pack, spacing,
//! language and start with the system; each choice is written to the settings at once. Get started or closing the
//! window turns `ShowStartScreen` off, and `ShowIconPackPrompt` too (the start screen has its own icon pack choice),
//! saves the settings, and ShareX starts.
//!
//! The layout is tighter than the C# window, so it fits a 1080p screen at 125% scaling: the logo beside the title,
//! smaller theme previews, closer sections and shorter rows (about 680px of content instead of 850). The controls,
//! their order and what they write are the same.
//!
//! The settings are written as the C# app writes them, so its settings file stays compatible, and each applies at
//! once, compact spacing included. Start with the system reads and changes the system's startup entry at once
//! (`crate::startup`), as the Integration page does.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::state::AppState;
use gpui::{
    div, img, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, ClickEvent, Context, Entity,
    FocusHandle, FontWeight, ImageSource, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    RenderImage, SharedString, StatefulInteractiveElement, Styled, Subscription, TextAlign, TitlebarOptions, Window,
    WindowBounds, WindowOptions,
};
use sharex_core::settings::{ApplicationConfig, ThemeOptions};
use sharex_core::SupportedLanguage;
use sharex_icons::{app as i, IconPack};
use sharex_l10n::{main as m, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent};
use sharex_ui::combo::{self, ComboKeys, ListKeys};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{accent_gradient, form, hsla, icon, Theme};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

// ---------------------------------------------------------------------------------------------------------------
// What the start screen shows and writes, without a window.
// ---------------------------------------------------------------------------------------------------------------

/// Whether the start screen opens on this run (`Program.cs`: `ShowStartScreen && !StartupOptions.Sandbox`).
pub fn should_show(config: &ApplicationConfig, sandbox: bool) -> bool {
    config.show_start_screen && !sandbox
}

/// `StartScreenWindow.OnClosed`: the start screen is not shown again, and neither is the icon pack prompt, since the
/// start screen has its own icon pack choice.
pub fn finish(config: &mut ApplicationConfig) {
    config.show_start_screen = false;
    config.show_icon_pack_prompt = false;
}

/// A theme tile (`StartScreenViewModel.ThemeOptions`). `System` stands for `UseSystemTheme` rather than a theme name,
/// so one choice covers both settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeChoice {
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark];

    fn label(self) -> &'static str {
        tr(match self {
            ThemeChoice::System => m::StartScreen_UseSystemSetting,
            ThemeChoice::Light => m::ApplicationSettingsWindow_Light,
            ThemeChoice::Dark => m::ApplicationSettingsWindow_Dark,
        })
    }
}

/// `SelectedTheme` getter: `System` while `UseSystemTheme` is on, otherwise the theme, where anything but `Light` is
/// `Dark` (`NormalizeTheme`).
pub fn theme_choice(o: &ThemeOptions) -> ThemeChoice {
    if o.use_system_theme {
        ThemeChoice::System
    } else if o.theme.eq_ignore_ascii_case("Light") {
        ThemeChoice::Light
    } else {
        ThemeChoice::Dark
    }
}

/// `SelectedTheme` setter: `System` turns `UseSystemTheme` on and keeps the theme; `Light` and `Dark` set the theme
/// and turn it off. Returns whether anything changed.
pub fn set_theme_choice(o: &mut ThemeOptions, choice: ThemeChoice) -> bool {
    if theme_choice(o) == choice {
        return false;
    }
    match choice {
        ThemeChoice::System => o.use_system_theme = true,
        ThemeChoice::Light | ThemeChoice::Dark => {
            o.theme = if choice == ThemeChoice::Light { "Light" } else { "Dark" }.into();
            o.use_system_theme = false;
        }
    }
    true
}

/// `ApplicationThemeOptions.DefaultAccentColorHex`.
pub const DEFAULT_ACCENT: &str = "#09AAFF";

/// `StartScreenViewModel.AccentOptions`: the default accent first, so a fresh install starts with it selected.
pub const ACCENT_PRESETS: [&str; 8] = [DEFAULT_ACCENT, "#6366F1", "#8B5CF6", "#EC4899", "#EF4444", "#F97316", "#10B981", "#64748B"];

fn preset(i: usize) -> Rgba8 {
    Rgba8::parse(ACCENT_PRESETS[i]).expect("preset colors parse")
}

/// `ApplicationThemeOptions.AccentColor` getter: the stored color, or the default when it does not parse or is fully
/// transparent.
pub fn accent_color(o: &ThemeOptions) -> Rgba8 {
    Rgba8::parse(o.accent_color_hex.trim()).filter(|c| c.a > 0).unwrap_or_else(|| preset(0))
}

/// `ApplicationThemeOptions.AccentColor` setter: stored as `#AARRGGBB`. Returns whether it changed.
pub fn set_accent_color(o: &mut ThemeOptions, color: Rgba8) -> bool {
    if accent_color(o) == color {
        return false;
    }
    o.accent_color_hex = color.to_hex_argb();
    true
}

/// `SelectedAccent`: the preset swatch of the accent color, or none for a custom color from the picker.
pub fn selected_accent(o: &ThemeOptions) -> Option<usize> {
    let color = accent_color(o);
    (0..ACCENT_PRESETS.len()).find(|&i| preset(i) == color)
}

/// `IconPack`, as the settings file stores it.
pub fn icon_pack(o: &ThemeOptions) -> IconPack {
    if o.icon_pack.eq_ignore_ascii_case("Legacy") { IconPack::Legacy } else { IconPack::Modern }
}

/// `SelectedIconPack` setter. Returns whether it changed.
pub fn set_icon_pack(o: &mut ThemeOptions, pack: IconPack) -> bool {
    if icon_pack(o) == pack {
        return false;
    }
    o.icon_pack = if pack == IconPack::Legacy { "Legacy" } else { "Modern" }.into();
    true
}

/// `SelectedSpacing` setter: compact mode is a spacing preset, so changing it drops the per-area spacing
/// (`ResetSpacing`), as the settings window does. Returns whether it changed.
pub fn set_compact(o: &mut ThemeOptions, compact: bool) -> bool {
    if o.compact_mode == compact {
        return false;
    }
    crate::theme::reset_spacing(o);
    o.compact_mode = compact;
    true
}

/// The country of a language's flag (`LanguageFlags.Get`: the region of `LanguageHelper.GetCultureName`); none for
/// Automatic, which shows the language icon instead.
pub fn flag_country(language: SupportedLanguage) -> Option<&'static str> {
    use SupportedLanguage::*;
    Some(match language {
        Automatic => return None,
        Arabic => "ye",
        Czech => "cz",
        Danish => "dk",
        Dutch => "nl",
        English => "us",
        French => "fr",
        German => "de",
        Hebrew => "il",
        Hindi => "in",
        Hungarian => "hu",
        Indonesian => "id",
        Italian => "it",
        Japanese => "jp",
        Korean => "kr",
        MexicanSpanish => "mx",
        Persian => "ir",
        Polish => "pl",
        Portuguese => "pt",
        PortugueseBrazil => "br",
        Romanian => "ro",
        Russian => "ru",
        SimplifiedChinese => "cn",
        Spanish => "es",
        Swedish => "se",
        Thai => "th",
        TraditionalChinese => "tw",
        Turkish => "tr",
        Ukrainian => "ua",
        Vietnamese => "vn",
    })
}

/// `RemoveTrailingColon`: labels such as `Theme:` become section titles.
pub fn remove_trailing_colon(text: &str) -> &str {
    text.trim_end().trim_end_matches([':', '：']).trim_end()
}

/// The theme tiles' small picture of a ShareX window (`MiniWindowTemplate`, 186x84): a sidebar, a few text lines and an
/// accent button, in the colors of the light or dark theme whatever the current theme is. `System` shows the light
/// one with the dark one over its right part, split diagonally.
pub fn mini_window_svg(choice: ThemeChoice, accent_start: Rgba8, accent_end: Rgba8) -> String {
    fn hex(c: Rgba8) -> String {
        format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
    }
    // frame background, frame border, sidebar background, sidebar border, line.
    fn window(dark: bool) -> String {
        let (frame, frame_border, sidebar, sidebar_border, line) = if dark {
            ("#272727", "#3A3A3A", "#222222", "#333333", "#454545")
        } else {
            ("#F5F5F7", "#DBDBDF", "#FDFDFD", "#E5E5E8", "#D4D4D8")
        };
        // The frame's 1px border is inside it, so the grid starts at 1,1: the 28px sidebar (with its 1px right
        // border) and the content column. `ClipToBounds` cuts the content to the rounded frame.
        format!(
            r##"<g clip-path="url(#frame)"><rect width="186" height="84" fill="{frame}"/><rect x="1" y="1" width="28" height="82" fill="{sidebar}"/><rect x="28" y="1" width="1" height="82" fill="{sidebar_border}"/><rect x="8" y="11" width="13" height="4" rx="2" fill="url(#accent)"/><rect x="8" y="21" width="13" height="4" rx="2" fill="{line}"/><rect x="8" y="31" width="13" height="4" rx="2" fill="{line}"/><rect x="8" y="41" width="13" height="4" rx="2" fill="{line}"/><rect x="39" y="11" width="64" height="5" rx="2.5" fill="{line}"/><rect x="39" y="22" width="96" height="5" rx="2.5" fill="{line}"/><rect x="39" y="33" width="48" height="5" rx="2.5" fill="{line}"/><rect x="39" y="49" width="46" height="13" rx="4" fill="url(#accent)"/></g><rect x="0.5" y="0.5" width="185" height="83" rx="5.5" fill="none" stroke="{frame_border}"/>"##
        )
    }
    let body = match choice {
        ThemeChoice::Light => window(false),
        ThemeChoice::Dark => window(true),
        ThemeChoice::System => format!(r#"{}<g clip-path="url(#split)">{}</g>"#, window(false), window(true)),
    };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="186" height="84" viewBox="0 0 186 84"><defs><linearGradient id="accent" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{}"/><stop offset="1" stop-color="{}"/></linearGradient><clipPath id="frame"><rect width="186" height="84" rx="6"/></clipPath><clipPath id="split"><path d="M140,0 L186,0 L186,84 L98,84 Z"/></clipPath></defs>{body}</svg>"##,
        hex(accent_start),
        hex(accent_end)
    )
}

// The window that sizes to its content: shared with the icon pack question and the message box.
pub(crate) use sharex_ui::size_to_content::{fit_window, measure, text_block, Fit, Placement};

/// The flags drawn so far, by language index and scale in percent (they are the same in every window).
type FlagCache = HashMap<(usize, u32), Option<Arc<RenderImage>>>;

thread_local! {
    static FLAGS: RefCell<FlagCache> = RefCell::new(HashMap::new());
}

/// A language's flag at 16x12 (`Border Width="16" Height="12"`, the image stretched to fill it); none for Automatic.
fn flag(language: SupportedLanguage, window: &Window) -> Option<Arc<RenderImage>> {
    let scale = window.scale_factor();
    let key = (language.index(), (scale * 100.0).round() as u32);
    FLAGS.with_borrow_mut(|flags| {
        flags
            .entry(key)
            .or_insert_with(|| {
                let svg = sharex_icons::flag(flag_country(language)?)?;
                svg_image(svg, 16.0, 12.0, scale)
            })
            .clone()
    })
}

/// The icon or flag before a language (`LanguageOption`'s `Grid Width="16" Height="16"`), in the Start screen and in
/// Application settings: the language icon for Automatic, otherwise the 16x12 flag with radius 2 and a faint 1px border.
pub(crate) fn language_mark(language: SupportedLanguage, p: &Palette, window: &Window) -> AnyElement {
    let mark = div().size(px(16.0)).flex_none().flex().items_center().justify_center();
    if language == SupportedLanguage::Automatic {
        return mark.child(icon(i::LANGUAGE, 16.0, p.text)).into_any_element();
    }
    match flag(language, window) {
        Some(image) => mark
            .child(
                div()
                    .relative()
                    .w(px(16.0))
                    .h(px(12.0))
                    .rounded(px(2.0))
                    .overflow_hidden()
                    .child(img(ImageSource::Render(image)).w(px(16.0)).h(px(12.0)))
                    .child(div().absolute().inset_0().rounded(px(2.0)).scaled_border(1.0).border_color(hsla(Rgba8::argb(0x26000000)))),
            )
            .into_any_element(),
        None => mark.into_any_element(),
    }
}

/// An SVG drawn at `w` x `h` logical pixels at the window's scale, ready to paint.
pub(crate) fn svg_image(svg: &[u8], w: f32, h: f32, scale: f32) -> Option<Arc<RenderImage>> {
    let bmp = sharex_icons::rasterize_svg(svg, (w * scale).round().max(1.0) as u32, (h * scale).round().max(1.0) as u32)?;
    let data = bmp.rgba;
    Some(sharex_ui::to_render_image(image::RgbaImage::from_raw(bmp.width, bmp.height, data)?))
}

// ---------------------------------------------------------------------------------------------------------------
// The window.
// ---------------------------------------------------------------------------------------------------------------

type OnClosed = Box<dyn FnOnce(&mut App)>;

/// Opens the start screen; `on_closed` runs once it is closed (with Get started or the window's close button), after
/// the settings are saved.
pub fn show(on_closed: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    log::info!("Start screen opening.");
    let on_closed: Rc<RefCell<Option<OnClosed>>> = Rc::new(RefCell::new(Some(Box::new(on_closed))));
    // `Width="700"`; the height follows the content once it is laid out.
    let bounds = sharex_ui::window_place::centered(None, size(px(WIDTH), px(INITIAL_HEIGHT)), cx);
    let title = SharedString::from(tr(m::StartScreen_Welcome));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        is_resizable: false,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let close_hook = on_closed.clone();
    let fallback = on_closed.clone();
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        window.on_window_should_close(cx, move |_, cx| {
            close(&close_hook, cx);
            true
        });
        let view = cx.new(|cx| StartScreen::new(on_closed, cx));
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
        view
    });
    sharex_ui::when_open(opened, cx, move |opened, cx| {
        if let Err(e) = opened {
            log::error!("opening the start screen failed: {e:#}");
            // Without the window, ShareX still starts, and the start screen comes again next time.
            if let Some(f) = fallback.borrow_mut().take() {
                f(cx);
            }
        }
    });
}

/// `OnClosed`: turns both first-run prompts off, saves, and lets ShareX start. Runs once.
fn close(on_closed: &Rc<RefCell<Option<OnClosed>>>, cx: &mut App) {
    let Some(f) = on_closed.borrow_mut().take() else { return };
    let state = AppState::get_mut(cx);
    finish(&mut state.config);
    state.save();
    log::info!("Start screen closed.");
    cx.defer(f);
}

const WIDTH: f32 = 700.0;
const INITIAL_HEIGHT: f32 = 680.0;
/// `StackPanel Margin="32,24,32,0"` (32 at the top in the C# window): the content is 636px wide.
const CONTENT_WIDTH: f32 = WIDTH - 64.0;
/// The theme previews are drawn at 140px wide (186 in the C# window), keeping the 186:84 picture's shape.
const MINI_W: f32 = 140.0;
const MINI_H: f32 = MINI_W * 84.0 / 186.0;
/// The logo beside the title (72px above it in the C# window).
const LOGO: f32 = 40.0;
const SETTING_ROW_HEIGHT: f32 = 48.0;
const GET_STARTED_HEIGHT: f32 = 36.0;
/// The drop-down glyph's height: its path is 2010 x 1095 units, drawn 12px wide.
const GLYPH_H: f32 = 12.0 * 1095.0 / 2010.0;
/// The accent popup's height with the color picker in it, for choosing its side (measured: 386px).
const ACCENT_POPUP_HEIGHT: f32 = 390.0;
const LANGUAGE_POPUP: &str = "start-language";
const ACCENT_POPUP: &str = "start-accent";

/// A list of choices drawn as tiles or swatches (`ListBox.choices`), which takes the focus and moves its selection
/// with the arrow keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choices {
    Theme,
    Accent,
    IconPack,
    Spacing,
}

pub struct StartScreen {
    focus: FocusHandle,
    lists: HashMap<&'static str, FocusHandle>,
    on_closed: Rc<RefCell<Option<OnClosed>>>,
    logo: Option<(u32, Arc<RenderImage>)>,
    /// Each theme's preview, with the scale and accent colours it was drawn for: one each, the old one freed when they
    /// change (dragging the accent colour changes them on every move).
    minis: HashMap<u8, ((u32, u32, u32), Arc<RenderImage>)>,
    glyph: Option<(f32, bool, Arc<RenderImage>)>,
    language_open: bool,
    picker: Option<(Entity<ColorPicker>, Subscription)>,
    fit: Rc<RefCell<Fit>>,
    content_height: Rc<Cell<f32>>,
    footer_height: Rc<Cell<f32>>,
    /// The space above and under the language box in the last frame, to open its list where it fits.
    language_space: Rc<Cell<(f32, f32)>>,
    /// The same for the accent color button, and the window's height.
    accent_space: Rc<Cell<(f32, f32, f32)>>,
}

impl StartScreen {
    fn new(on_closed: Rc<RefCell<Option<OnClosed>>>, cx: &mut Context<Self>) -> Self {
        let lists = ["theme", "accent", "icon-pack", "spacing"].into_iter().map(|k| (k, cx.focus_handle().tab_stop(true))).collect();
        // `Reload` calls `RefreshStartWithWindows`.
        crate::startup::refresh(cx);
        Self {
            // Before Get started in the tab order, so the first Tab from the window lands on it.
            focus: cx.focus_handle().tab_index(-1),
            lists,
            on_closed,
            logo: None,
            minis: HashMap::new(),
            glyph: None,
            language_open: false,
            picker: None,
            fit: Rc::default(),
            content_height: Rc::default(),
            footer_height: Rc::default(),
            language_space: Rc::new(Cell::new((0.0, f32::MAX))),
            accent_space: Rc::new(Cell::new((0.0, f32::MAX, f32::MAX))),
        }
    }

    fn list_focus(&self, list: Choices) -> FocusHandle {
        self.lists[match list {
            Choices::Theme => "theme",
            Choices::Accent => "accent",
            Choices::IconPack => "icon-pack",
            Choices::Spacing => "spacing",
        }]
        .clone()
    }

    fn get_started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        close(&self.on_closed, cx);
        window.remove_window();
    }

    /// Changes the theme options and applies them to every window, as `ThemeManager` does when they change.
    fn update_theme(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ThemeOptions) -> bool) {
        if f(&mut AppState::get_mut(cx).config.theme_options) {
            crate::apply_theme(cx);
        }
        cx.notify();
    }

    fn selected(&self, list: Choices, cx: &App) -> Option<usize> {
        let o = &AppState::get(cx).config.theme_options;
        match list {
            Choices::Theme => ThemeChoice::ALL.iter().position(|c| *c == theme_choice(o)),
            Choices::Accent => selected_accent(o),
            Choices::IconPack => Some(if icon_pack(o) == IconPack::Legacy { 1 } else { 0 }),
            Choices::Spacing => Some(o.compact_mode as usize),
        }
    }

    fn select(&mut self, list: Choices, index: usize, cx: &mut Context<Self>) {
        match list {
            Choices::Theme => self.update_theme(cx, |o| set_theme_choice(o, ThemeChoice::ALL[index])),
            Choices::Accent => self.update_theme(cx, |o| set_accent_color(o, preset(index))),
            Choices::IconPack => self.update_theme(cx, |o| set_icon_pack(o, if index == 1 { IconPack::Legacy } else { IconPack::Modern })),
            Choices::Spacing => self.update_theme(cx, |o| set_compact(o, index == 1)),
        }
    }

    fn count(list: Choices) -> usize {
        match list {
            Choices::Theme => ThemeChoice::ALL.len(),
            Choices::Accent => ACCENT_PRESETS.len(),
            Choices::IconPack | Choices::Spacing => 2,
        }
    }

    /// `ListBox` keys: the arrow keys move the selection, Home and End go to the ends.
    fn list_key(&mut self, list: Choices, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let n = Self::count(list);
        let current = self.selected(list, cx);
        let next = match e.keystroke.key.as_str() {
            "left" | "up" => Some(current.map_or(0, |i| i.saturating_sub(1))),
            "right" | "down" => Some(current.map_or(0, |i| (i + 1).min(n - 1))),
            "home" => Some(0),
            "end" => Some(n - 1),
            _ => None,
        };
        if let Some(i) = next {
            cx.stop_propagation();
            if Some(i) != current {
                self.select(list, i, cx);
                // `ListBox` moves the focus to the next item with the arrow keys, without the focus adorner (`Focus()`).
                sharex_ui::focus::moved_without_adorner(window, cx);
            }
        }
    }

    fn logo(&mut self, window: &mut Window) -> Option<Arc<RenderImage>> {
        // From the 256px logo.
        let size = ((LOGO * window.scale_factor()).round() as u32).clamp(1, 256);
        if self.logo.as_ref().is_none_or(|(s, _)| *s != size) {
            if let Some((_, old)) = self.logo.take() {
                let _ = window.drop_image(old);
            }
            self.logo = crate::about_window::logo(size).map(|image| (size, image));
        }
        self.logo.as_ref().map(|(_, image)| image.clone())
    }

    fn mini(&mut self, choice: ThemeChoice, p: &Palette, window: &mut Window) -> Option<Arc<RenderImage>> {
        let scale = window.scale_factor();
        let key = ((scale * 100.0).round() as u32, p.accent_start.to_u32_rgba(), p.accent_end.to_u32_rgba());
        if let Some((k, image)) = self.minis.get(&(choice as u8))
            && *k == key
        {
            return Some(image.clone());
        }
        let image = svg_image(mini_window_svg(choice, p.accent_start, p.accent_end).as_bytes(), MINI_W, MINI_H, scale)?;
        if let Some((_, old)) = self.minis.insert(choice as u8, (key, image.clone())) {
            let _ = window.drop_image(old);
        }
        Some(image)
    }


    /// Fluent's `ComboBox` `DropDownGlyph`: a 12px wide chevron path in `ComboBoxDropDownGlyphForeground`
    /// (`TextFillColorSecondary`: white at 77% on dark, black at 62% on light).
    fn drop_down_glyph(&mut self, p: &Palette, window: &mut Window) -> Option<Arc<RenderImage>> {
        let scale = window.scale_factor();
        let dark = p.is_dark();
        if let Some((s, d, image)) = &self.glyph
            && *s == scale
            && *d == dark
        {
            return Some(image.clone());
        }
        let (fill, opacity) = if dark { ("#FFFFFF", 0xC5) } else { ("#000000", 0x9E) };
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="19 486 2010 1095"><path fill="{fill}" fill-opacity="{:.3}" d="M1939 486L2029 576L1024 1581L19 576L109 486L1024 1401L1939 486Z"/></svg>"#,
            opacity as f32 / 255.0
        );
        let image = svg_image(svg.as_bytes(), 12.0, GLYPH_H, scale)?;
        if let Some((_, _, old)) = self.glyph.replace((scale, dark, image.clone())) {
            let _ = window.drop_image(old);
        }
        Some(image)
    }

    /// `TextBlock.section`: 14px SemiBold, margin 2,16,0,8 (2,22,0,10 in the C# window).
    fn section(text: &str, lh: f32, p: &Palette) -> gpui::Div {
        text_block(14.0, lh).mt(px(16.0)).mb(px(8.0)).ml(px(2.0)).text_color(hsla(p.text_secondary)).child(SharedString::from(text.to_string()))
    }

    /// A `ListBox.choices` of tiles or swatches: focusable, with the arrow keys moving the selection. Each item is
    /// drawn by `item(index, selected)`.
    #[allow(clippy::too_many_arguments)]
    fn choices(&self, list: Choices, id: &'static str, items: Vec<AnyElement>, enabled: bool, p: &Palette, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let focus = self.list_focus(list);
        let focused = sharex_ui::focus::keyboard_focused(&focus, window, cx);
        let selected = self.selected(list, cx);
        // A `ListBox` named after its section title, whose selected item claims the focus while the list has it.
        let list_focused = enabled && focus.is_focused(window);
        let mut el = sharex_ui::a11y::name(sharex_ui::a11y::list_box(div().id(id), items.len()), choices_name(list))
            .flex()
            .when(enabled, |d| sharex_ui::focus::list_area(d, &focus).on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| this.list_key(list, e, window, cx))));
        for (index, item) in items.into_iter().enumerate() {
            let ring = focused && selected == Some(index);
            el = el.child(
                choice_a11y(list, index, selected == Some(index), list_focused)
                    .apply(div().id((id, index)))
                    .map(sharex_ui::focus::list_item)
                    .relative()
                    .when(matches!(list, Choices::Theme | Choices::IconPack | Choices::Spacing), |d| d.flex_1().min_w_0())
                    .when(enabled, |d| {
                        d.cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            // Another item takes the focus from the pointer, without the focus rectangle.
                            if this.selected(list, cx) != Some(index) {
                                sharex_ui::focus::moved_without_adorner(window, cx);
                            }
                            window.focus(&this.list_focus(list), cx);
                            this.select(list, index, cx);
                        }))
                    })
                    .child(item)
                    .when(ring, |d| d.child(combo::focus_ring(p))),
            );
        }
        el.when(!enabled, |d| d.opacity(0.4))
    }

    /// `Border.tile`: the panel color, a 1px border and radius 10; the selected tile has a 2px `Accent.Border` border
    /// that grows outward (`Margin="-1"`), and the hovered one `Control.Background.Hover`.
    fn tile(group: SharedString, selected: bool, p: &Palette) -> gpui::Div {
        let hover = hsla(p.control_background_hover);
        div()
            .bg(hsla(p.background_panel))
            .rounded(px(10.0))
            .when(!selected, |d| d.scaled_border(1.0).border_color(hsla(p.border)))
            .when(selected, |d| d.scaled_border(2.0).border_color(hsla(p.accent_border)).m(px(-sharex_ui::layout_round::round(1.0, sharex_ui::border::scale()))))
            .group_hover(group, move |s| s.bg(hover))
    }

    fn theme_tiles(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let lh = Theme::get(cx).line_height;
        let selected = self.selected(Choices::Theme, cx);
        let items = ThemeChoice::ALL
            .iter()
            .enumerate()
            .map(|(index, choice)| {
                let image = self.mini(*choice, p, window);
                let group = SharedString::from(format!("theme-tile-{index}"));
                div()
                    .group(group.clone())
                    .child(
                        // `Padding="6,6,6,8"` and 6 apart (8,8,8,10 and 8 in the C# window).
                        Self::tile(group, selected == Some(index), p)
                            .pt(px(6.0))
                            .px(px(6.0))
                            .pb(px(8.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.0))
                            .children(image.map(|image| img(ImageSource::Render(image)).w(px(MINI_W)).h(px(MINI_H))))
                            .child(text_block(13.0, lh).w_full().text_align(TextAlign::Center).text_color(hsla(p.text_secondary)).child(choice.label())),
                    )
                    .into_any_element()
            })
            .collect();
        // `UniformGrid Rows="1" ColumnSpacing="12"`.
        self.choices(Choices::Theme, "start-theme", items, true, p, window, cx).gap(px(12.0)).into_any_element()
    }

    fn accent_row(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let options = &AppState::get(cx).config.theme_options;
        let can_edit = !options.use_system_accent_color;
        let follow = options.use_system_accent_color;
        let color = accent_color(options);
        let selected = selected_accent(options);
        let control_border = hsla(p.control_border);
        let items = (0..ACCENT_PRESETS.len())
            .map(|index| {
                let is_selected = selected == Some(index);
                let group = SharedString::from(format!("accent-{index}"));
                // `Border.swatch`: 34x34, radius 17, a 2px border (`Text` when selected, `Control.Border` on hover)
                // around a 24px circle.
                div()
                    .group(group.clone())
                    .size(px(34.0))
                    .rounded(px(17.0))
                    .scaled_border(2.0)
                    .border_color(if is_selected { hsla(p.text) } else { gpui::transparent_black() })
                    .when(!is_selected && can_edit, |d| d.group_hover(group, move |s| s.border_color(control_border)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(24.0)).rounded_full().bg(hsla(preset(index))))
                    .into_any_element()
            })
            .collect();
        let swatches = self.choices(Choices::Accent, "start-accent-swatches", items, can_edit, p, window, cx).gap(px(2.0));

        let picker_open = self.picker.is_some();
        let dropdown = sharex_ui::controls::DropdownButton::new("start-accent-color", div().mr(px(6.0)).child(sharex_ui::controls::color_swatch(color, 24.0, 4.0, false, p)))
            .name(remove_trailing_colon(tr(m::ApplicationSettingsWindow_AccentColorLabel)).to_string())
            .min_width(64.0)
            .open(picker_open)
            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| this.toggle_picker(e, window, cx)));
        let mut picker = div().relative().flex_none().w(px(64.0)).when(!can_edit, |d| d.opacity(0.35)).child(dropdown);
        if !can_edit {
            // A disabled control takes no clicks: an empty layer over it eats them.
            picker = picker.child(div().id("start-accent-color-disabled").absolute().inset_0().occlude());
        }
        let space = self.accent_space.clone();
        picker = picker.child(
            gpui::canvas(move |bounds, window, _| {
                let height = f32::from(window.viewport_size().height);
                space.set((f32::from(bounds.top()), height - f32::from(bounds.bottom()), height))
            }, |_, _, _, _| {})
                .absolute()
                .inset_0(),
        );
        if let Some((view, _)) = &self.picker {
            // `Popup Placement="Bottom" VerticalOffset="4"`: `Background.Panel`, radius 8, padding 4. A `Popup` can leave
            // the window; here it opens above the button when there is more room there (a window capped to a short
            // screen).
            let (above, below, height) = self.accent_space.get();
            let down = below >= ACCENT_POPUP_HEIGHT || below >= above;
            let beside = accent_popup_beside(above, below, height);
            let anchor = div().absolute();
            let anchor = if let Some(top) = beside {
                anchor.left(px(68.0)).top(px(top))
            } else if down {
                anchor.left_0().top(px(44.0))
            } else {
                anchor.left_0().bottom(px(44.0))
            };
            // Where no side has room, it scrolls within the room it has.
            let room = if beside.is_some() { ACCENT_POPUP_HEIGHT } else { (if down { below } else { above } - 8.0).max(120.0) };
            let accent_scroll = sharex_ui::focus::keyed_scroll("start-accent-popup", window, cx);
            picker = picker.child(
                sharex_ui::dismiss::popup(
                    anchor.child(
                        div()
                            .id("start-accent-popup")
                            .occlude()
                            .bg(hsla(p.background_panel))
                            .scaled_border(1.0)
                            .border_color(hsla(p.border))
                            .rounded(px(8.0))
                            .p(px(4.0))
                            // Only then: a scrolling popup clips the picker's knobs at its edges.
                            .when(room < ACCENT_POPUP_HEIGHT, |d| d.max_h(px(room)).overflow_y_scroll())
                            .track_scroll(&accent_scroll)
                            .child(view.clone())
                            .vertical_scroll_bar_inside_border(&accent_scroll, 1.0, cx),
                    ),
                )
                .with_priority(3),
            );
        }
        let lh = Theme::get(cx).line_height;
        let check = check_box(tr(m::ApplicationSettingsWindow_FollowSystemAccentColor), follow, lh, p).on_click(cx.listener(move |_, _, _, cx| {
            AppState::get_mut(cx).config.theme_options.use_system_accent_color = !follow;
            crate::apply_theme(cx);
            cx.notify();
        }))
        .map(|d| sharex_ui::focus::tab_stop(d, true, p));
        // `ColumnDefinitions="Auto,Auto,*" ColumnSpacing="8"`, the check box on the right.
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(swatches)
            .child(picker)
            .child(div().flex_1().min_w_0().flex().justify_end().child(check))
            .into_any_element()
    }

    /// Closes the accent picker; a color changed in it is added to the temporary recent-colors list shown while the
    /// start screen is open (`ColorPickerPanel.OnHostPopupClosed`). Saved `ApplicationConfig.RecentColors` is only
    /// bound in `start()` once the start screen closes (`ApplicationSettingsRuntime.InitializeAsync`), so these
    /// picks are not persisted. Returns whether the picker was open.
    fn close_picker(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((picker, _)) = self.picker.take() else { return false };
        let (color, original) = {
            let p = picker.read(cx);
            (p.color(), p.original())
        };
        if color != original {
            sharex_ui::color_picker::add_recent_color(color, cx);
        }
        cx.notify();
        true
    }

    fn toggle_picker(&mut self, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if sharex_ui::dismiss::just_closed(ACCENT_POPUP, e) {
            return;
        }
        self.language_open = false;
        if self.close_picker(cx) {
            return;
        }
        let color = accent_color(&AppState::get(cx).config.theme_options);
        let picker = cx.new(|cx| ColorPicker::new(color, window, cx));
        let subscription = cx.subscribe_in(&picker, window, |this: &mut Self, _, e: &ColorPickerEvent, _, cx| match *e {
            ColorPickerEvent::Changed(c) => this.update_theme(cx, |o| set_accent_color(o, c)),
            // The picker's eyedropper: the popup closes and the picked color becomes the accent (and a temporary
            // recent color, `ColorPickerPanel.OnScreenColorPickerClick`).
            ColorPickerEvent::PickFromScreen => {
                this.close_picker(cx);
                let view = cx.entity().downgrade();
                sharex_ui::color_picker::pick_screen_color(cx, move |color, cx| {
                    if let Some(c) = color {
                        let _ = view.update(cx, |this, cx| {
                            sharex_ui::color_picker::add_recent_color(c, cx);
                            this.update_theme(cx, |o| set_accent_color(o, c));
                        });
                    }
                });
            }
        });
        self.picker = Some((picker, subscription));
        cx.notify();
    }

    fn icon_pack_tiles(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let lh = Theme::get(cx).line_height;
        let selected = self.selected(Choices::IconPack, cx);
        let items = [(IconPack::Modern, m::ApplicationSettingsWindow_IconPackModern), (IconPack::Legacy, m::ApplicationSettingsWindow_IconPackLegacy)]
            .into_iter()
            .enumerate()
            .map(|(index, (pack, label))| {
                let group = SharedString::from(format!("pack-tile-{index}"));
                let icons = [i::CAMERA, i::SCREEN_RECORDING, i::IMAGE_EDITOR, i::CLOUD_UPLOAD, i::HISTORY].map(|key| icon(key, 20.0, p.text).pack(pack));
                div()
                    .group(group.clone())
                    .child(
                        Self::tile(group, selected == Some(index), p)
                            .px(px(14.0))
                            .py(px(10.0))
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(div().flex_1().min_w_0().flex().items_center().gap(px(12.0)).children(icons))
                            .child(text_block(13.0, lh).text_color(hsla(p.text_secondary)).child(tr(label))),
                    )
                    .into_any_element()
            })
            .collect();
        self.choices(Choices::IconPack, "start-icon-pack", items, true, p, window, cx).gap(px(12.0)).into_any_element()
    }

    fn spacing_tiles(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let lh = Theme::get(cx).line_height;
        let selected = self.selected(Choices::Spacing, cx);
        let items = [(false, m::StartScreen_Spacious), (true, m::ApplicationSettingsWindow_SpacingCompact)]
            .into_iter()
            .enumerate()
            .map(|(index, (compact, label))| {
                let group = SharedString::from(format!("spacing-tile-{index}"));
                // Three list rows, spaced as the option spaces them (`StackPanel.spacing-preview`).
                let bar = |w: f32| div().w(px(w)).h(px(4.0)).rounded(px(2.0)).bg(hsla(p.text_secondary)).opacity(0.6);
                let preview = div().flex().flex_col().gap(px(if compact { 2.0 } else { 6.0 })).child(bar(72.0)).child(bar(56.0)).child(bar(64.0));
                div()
                    .group(group.clone())
                    .child(
                        Self::tile(group, selected == Some(index), p)
                            .px(px(14.0))
                            .py(px(10.0))
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(div().flex_1().min_h(px(22.0)).flex().items_center().child(preview))
                            .child(text_block(13.0, lh).text_color(hsla(p.text_secondary)).child(tr(label))),
                    )
                    .into_any_element()
            })
            .collect();
        self.choices(Choices::Spacing, "start-spacing", items, true, p, window, cx).gap(px(12.0)).into_any_element()
    }

    fn language_mark(&mut self, language: SupportedLanguage, p: &Palette, window: &mut Window) -> AnyElement {
        language_mark(language, p, window)
    }

    fn language_row(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let names = crate::app_settings::language_names();
        let selected = AppState::get(cx).config.language.index();
        let select = Rc::new(sharex_ui::fields::by_value(cx, |this: &mut Self, index: usize, window, cx| {
            this.language_open = false;
            if let Some(language) = SupportedLanguage::ALL.get(index).copied()
                && AppState::get(cx).config.language != language
            {
                AppState::get_mut(cx).config.language = language;
                crate::apply_language(cx);
                // `Title="{Binding WindowTitle}"` follows the language too.
                window.set_window_title(tr(m::StartScreen_Welcome));
            }
            cx.notify();
        }));
        let set_open = sharex_ui::fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            if open {
                this.close_picker(cx);
            }
            this.language_open = open;
            cx.notify();
        });
        let nav = combo::state("start-language", window, cx);
        let keys = ComboKeys::new(self.language_open, names.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let mark = self.language_mark(SupportedLanguage::ALL[selected], p, window);
        let lh = Theme::get(cx).line_height;
        let glyph = self.drop_down_glyph(p, window);
        let hover = hsla(p.control_background_hover);
        // `ComboBox Width="200" MinHeight="34"` (the ShareX `ComboBox`: `Control.Background`, a 1px border, radius 4),
        // the selection drawn with the item template, and Fluent's 12px drop-down glyph 10px from the right.
        let trigger = div()
            .id("start-language")
            .relative()
            .w(px(200.0))
            .h(px(34.0))
            .rounded(px(4.0))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .bg(hsla(p.control_background))
            .when(!self.language_open, |d| d.hover(move |s| s.bg(hover)))
            .child(
                div()
                    .absolute()
                    .left(px(7.0))
                    .top_0()
                    .bottom_0()
                    .right(px(30.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(mark)
                    .child(text_block(13.0, lh).min_w_0().overflow_hidden().whitespace_nowrap().text_color(hsla(p.text_secondary)).child(names[selected].clone())),
            )
            .children(glyph.map(|g| div().absolute().right(px(10.0)).top_0().bottom_0().flex().items_center().child(img(ImageSource::Render(g)).w(px(12.0)).h(px(GLYPH_H)))))
            .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                if sharex_ui::dismiss::just_closed(LANGUAGE_POPUP, e) {
                    return;
                }
                this.close_picker(cx);
                this.language_open = !this.language_open;
                cx.notify();
            }));
        // Named after the title in front of it (D034).
        let trigger = sharex_ui::a11y::name(combo::keyboard(trigger, &nav, keys, p, window, cx), remove_trailing_colon(tr(m::ApplicationSettingsWindow_LanguageLabel)).to_string());
        let space = self.language_space.clone();
        let mut el = div()
            .relative()
            .flex_none()
            .child(trigger)
            .child(
                gpui::canvas(move |bounds, window, _| space.set((f32::from(bounds.top()), f32::from(window.viewport_size().height - bounds.bottom()))), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            );
        if self.language_open {
            // A `Popup` can leave the window; here the list opens upward when it does not fit below, and is no taller
            // than the room on that side.
            let (above, below_space) = self.language_space.get();
            let below = below_space >= 404.0 || below_space >= above;
            let max_height = (if below { below_space } else { above } - 42.0).clamp(80.0, 400.0);
            let list = self.language_list(names, selected, nav.read(cx).list(), max_height, p, select, window, cx);
            let anchor = div().absolute().left_0().w(px(200.0));
            let anchor = if below { anchor.top(px(38.0)) } else { anchor.bottom(px(38.0)) };
            el = el.child(sharex_ui::dismiss::popup(anchor.child(list)).with_priority(3));
        }
        el.into_any_element()
    }

    /// The open language list: `form::combo_list` with the flag of each language before its name.
    #[allow(clippy::too_many_arguments)]
    fn language_list(
        &mut self,
        names: Vec<SharedString>,
        selected: usize,
        keys: ListKeys,
        max_height: f32,
        p: &Palette,
        select: combo::OnSelect,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover = hsla(p.control_background_hover);
        // A `ListBox` of options, as `form::combo_list` is.
        let mut list = sharex_ui::a11y::list_box(div().id("start-language-list"), names.len()).occlude().track_scroll(&keys.scroll).flex().flex_col();
        for (index, name) in names.into_iter().enumerate() {
            let f = select.clone();
            let is_selected = index == selected;
            let ring = keys.ring && keys.highlight == Some(index);
            let mark = self.language_mark(SupportedLanguage::ALL[index], p, window);
            list = list.child(
                sharex_ui::a11y::OptionA11y::new(name.clone(), index, is_selected, keys.highlight == Some(index))
                    .apply(div().id(index))
                    .relative()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(8.0))
                    .mx(px(4.0))
                    .my(px(1.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .whitespace_nowrap()
                    // The item template's `TextBlock`: SemiBold in `Text.Secondary`, `Accent.Foreground` when selected.
                    .text_color(hsla(if is_selected { p.accent_foreground } else { p.text_secondary }))
                    .when(is_selected, |d| d.bg(accent_gradient(p)))
                    .when(!is_selected, |d| d.hover(move |s| s.bg(hover)))
                    .child(mark)
                    .child(name)
                    .when(ring, |d| d.child(combo::focus_ring(p)))
                    .on_click(move |_, w, cx| f(index, w, cx)),
            );
        }
        list.vertical_scroll_bar_inside_border(&keys.scroll, 1.0, _cx)
            .w_full()
            .text_font(Theme::get(_cx).font_family)
            .text_size(px(13.0))
            .line_height(px((13.0 * Theme::get(_cx).line_height).ceil()))
            .font_weight(FontWeight::SEMIBOLD)
            .max_h(px(max_height))
            .overflow_y_scroll()
            .py(px(4.0))
            .bg(hsla(p.background_menu))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(6.0))
            // No shadow: C#'s language `ComboBox` popup sets no `BoxShadow`, as `form::combo_list` (#1751).
            .into_any_element()
    }

    /// `Grid.setting-row`: min height 48 (56 in the C# window), margin 16,0, the 22px icon (18px, `Accent.Icon`), the 14px title and the
    /// control, 12 apart.
    fn setting_row(icon_key: &'static str, title: SharedString, control: AnyElement, lh: f32, p: &Palette) -> gpui::Div {
        div()
            .min_h(px(SETTING_ROW_HEIGHT))
            .mx(px(16.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(div().w(px(22.0)).flex_none().flex().justify_center().child(icon(icon_key, 18.0, p.accent_icon)))
            .child(text_block(14.0, lh).flex_1().min_w_0().text_color(hsla(p.text_secondary)).child(title))
            .child(control)
    }

    fn general(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let lh = Theme::get(cx).line_height;
        let language = self.language_row(p, window, cx);
        // `StartWithWindows`: the switch takes clicks only while ShareX owns the state, and the title says who turned
        // it off or on otherwise (`StartWithWindowsText`).
        // The Fluent `ToggleSwitch` keeps 12px after the switch even without its On and Off text (measured).
        let option = crate::startup::get(cx);
        let checked = option.checked;
        // A toggle switch named after the title beside it.
        let startup = form::switch(
            "start-with-system",
            option.text.clone(),
            checked,
            option.enabled,
            p,
            cx.listener(move |_, _: &ClickEvent, _, cx| {
                crate::startup::set(!checked, cx);
                cx.notify();
            }),
        );
        div()
            .mt(px(20.0))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(10.0))
            .flex()
            .flex_col()
            .child(Self::setting_row(i::LANGUAGE, remove_trailing_colon(tr(m::ApplicationSettingsWindow_LanguageLabel)).to_string().into(), language, lh, p))
            .child(div().h(px(1.0)).bg(hsla(p.border)))
            .child(Self::setting_row(i::ROCKET, option.text.into(), startup.into_any_element(), lh, p))
            .into_any_element()
    }
}

impl Render for StartScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let logo = self.logo(window);
        let lh = theme.line_height;

        let content = div()
            .relative()
            .w(px(CONTENT_WIDTH))
            .mx(px(32.0))
            .pt(px(24.0))
            .flex()
            .flex_col()
            .child(measure(self.content_height.clone()))
            // The logo beside the title, centred together; a long translation wraps beside the logo.
            .child(
                div()
                    .flex()
                    .justify_center()
                    .items_center()
                    .gap(px(12.0))
                    .children(logo.map(|logo| img(ImageSource::Render(logo)).flex_none().size(px(LOGO))))
                    .child(
                        text_block(20.0, lh)
                            .min_w_0()
                            .font_weight(FontWeight::BOLD)
                            .text_align(TextAlign::Center)
                            .text_color(hsla(p.text_secondary))
                            .child(sharex_ui::line_text::wrapping(tr(m::StartScreen_ThankYou))),
                    ),
            )
            .child(Self::section(remove_trailing_colon(tr(m::ApplicationSettingsWindow_ThemeLabel)), lh, &p))
            .child(self.theme_tiles(&p, window, cx))
            .child(Self::section(remove_trailing_colon(tr(m::ApplicationSettingsWindow_AccentColorLabel)), lh, &p))
            .child(self.accent_row(&p, window, cx))
            .child(Self::section(remove_trailing_colon(tr(m::ApplicationSettingsWindow_IconPackLabel)), lh, &p))
            .child(self.icon_pack_tiles(&p, window, cx))
            .child(Self::section(tr(m::ApplicationSettingsWindow_Spacing), lh, &p))
            .child(self.spacing_tiles(&p, window, cx))
            .child(self.general(&p, window, cx));

        // The footer stays visible and the rest scrolls when the screen is too short for the whole window.
        let footer_height = self.footer_height.clone();
        let content_height = self.content_height.clone();
        let fit = self.fit.clone();
        let footer = div()
            .relative()
            .flex_none()
            .mx(px(32.0))
            .mt(px(16.0))
            .mb(px(20.0))
            .flex()
            .items_center()
            .gap(px(16.0))
            .child(gpui::canvas(
                move |bounds, window, cx| {
                    // The footer's margins are outside its bounds: 16 above and 20 below.
                    footer_height.set(f32::from(bounds.size.height) + 36.0);
                    let height = content_height.get() + footer_height.get();
                    if fit.borrow().needs(height, window) {
                        window.on_next_frame(move |window, cx| fit_window(&fit, height, Placement::CenterScreen, window, cx));
                    }
                    let _ = cx;
                },
                |_, _, _, _| {},
            ).absolute().inset_0())
            .child(text_block(12.0, lh).flex_1().min_w_0().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(tr(m::StartScreen_SettingsNote))))
            .child(
                primary_button("start-get-started", tr(m::StartScreen_GetStarted), 8.0, GET_STARTED_HEIGHT, 24.0, 8.0, &p)
                    .on_click(cx.listener(|this, _, window, cx| this.get_started(window, cx)))
                    // The footer is the `DockPanel`'s first child, so Get started is the first tab stop.
                    .tab_index(-1),
            );

        let start_scroll = sharex_ui::focus::keyed_scroll("start-scroll", window, cx);
        div()
            .id("start-screen")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .flex()
            .flex_col()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            // `IsDefault="True"`: Enter presses Get started.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "enter" && !this.language_open && this.picker.is_none() {
                    cx.stop_propagation();
                    this.get_started(window, cx);
                }
            }))
            .child(sharex_ui::focus::scroll_viewer(div(), &start_scroll).id("start-scroll").flex_1().min_h_0().overflow_y_scroll().track_scroll(&start_scroll).child(content).vertical_scroll_bar(&start_scroll, cx))
            .child(footer)
            .when(self.language_open || self.picker.is_some(), |d| {
                let e = cx.entity().downgrade();
                d.child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |w, cx| {
                    let _ = e.update(cx, |v, cx| {
                        let key = if v.language_open { LANGUAGE_POPUP } else { ACCENT_POPUP };
                        sharex_ui::dismiss::closed_by_press(key, w.mouse_position());
                        v.language_open = false;
                        v.close_picker(cx);
                        cx.notify();
                    });
                }))
            })
    }
}

/// The start screen is shorter than the C# one, so neither side of the accent button may have room for the whole
/// picker (`above` and `below` the button, in a window `height` tall): then it opens to the right of the button,
/// centred on it and moved up or down to stay 4px inside the window. Returns its top relative to the button's, or none
/// to open above or below (a window shorter than the picker scrolls it there).
fn accent_popup_beside(above: f32, below: f32, height: f32) -> Option<f32> {
    if above >= ACCENT_POPUP_HEIGHT || below >= ACCENT_POPUP_HEIGHT || height < ACCENT_POPUP_HEIGHT + 8.0 {
        return None;
    }
    let button = height - above - below;
    let top = (above + (button - ACCENT_POPUP_HEIGHT) / 2.0).clamp(4.0, height - 4.0 - ACCENT_POPUP_HEIGHT);
    Some(top - above)
}

/// A `CheckBox` whose content is a `TextBlock` (SemiBold, `Text.Secondary`, wrapping): the 20px box of
/// `form::check_box` and an 8px gap.
fn check_box(label: &'static str, checked: bool, lh: f32, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let hover = hsla(p.control_background_hover);
    let mut boxed = div().size(px(20.0)).flex_none().rounded(px(4.0)).scaled_border(1.0).flex().items_center().justify_center();
    boxed = if checked {
        boxed.bg(accent_gradient(p)).border_color(hsla(p.accent_border)).child(icon(i::CHECK, 14.0, p.accent_foreground))
    } else {
        boxed.bg(hsla(p.control_background)).border_color(hsla(p.border)).group_hover("start-check", move |s| s.bg(hover))
    };
    sharex_ui::a11y::check_box(div().id("start-follow-accent"), label, checked)
        .group("start-check")
        .min_h(px(32.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .child(boxed)
        .child(text_block(13.0, lh).min_w_0().text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(label)))
}

/// What a choice list is named for screen readers: its section title (the C# lists have no name, D034).
fn choices_name(list: Choices) -> SharedString {
    match list {
        Choices::Theme => remove_trailing_colon(tr(m::ApplicationSettingsWindow_ThemeLabel)).to_string().into(),
        Choices::Accent => remove_trailing_colon(tr(m::ApplicationSettingsWindow_AccentColorLabel)).to_string().into(),
        Choices::IconPack => remove_trailing_colon(tr(m::ApplicationSettingsWindow_IconPackLabel)).to_string().into(),
        Choices::Spacing => tr(m::ApplicationSettingsWindow_Spacing).into(),
    }
}

/// What a choice reports to screen readers: an option named after the text on its tile, or a swatch after its color,
/// where the C# items read out their .NET type (D032). The selected choice is the one the arrow keys move, so it
/// claims the focus while the list has it.
fn choice_a11y(list: Choices, index: usize, selected: bool, list_focused: bool) -> sharex_ui::a11y::OptionA11y {
    let name: SharedString = match list {
        Choices::Theme => ThemeChoice::ALL[index].label().into(),
        Choices::Accent => ACCENT_PRESETS[index].into(),
        Choices::IconPack => tr(if index == 1 { m::ApplicationSettingsWindow_IconPackLegacy } else { m::ApplicationSettingsWindow_IconPackModern }).into(),
        Choices::Spacing => tr(if index == 1 { m::ApplicationSettingsWindow_SpacingCompact } else { m::StartScreen_Spacious }).into(),
    };
    sharex_ui::a11y::OptionA11y::new(name, index, selected, selected && list_focused)
}

/// A `Button.primary` with its own corner radius, min height, padding and SemiBold text (the start screen's Get
/// started and the icon pack prompt's Continue).
pub(crate) fn primary_button(id: &'static str, label: &'static str, radius: f32, min_height: f32, pad_x: f32, pad_y: f32, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(sharex_ui::dialog::primary_button(id, p), label)
        .flex_none()
        .rounded(px(radius))
        .min_h(px(min_height))
        .px(px(pad_x))
        .py(px(pad_y))
        // `FontWeight="SemiBold"` on the button's own text, its string content: Inter SemiBold, laid out as Avalonia
        // does (#575; measured on the reference, Get started is 122 wide: 72 of text, 24 padding a side and the border).
        .font_weight(FontWeight::SEMIBOLD)
        .child(sharex_ui::rounded_text::rounded_text(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> ApplicationConfig {
        ApplicationConfig::default()
    }

    #[test]
    fn shows_on_the_first_run_and_never_in_the_sandbox() {
        let mut c = config();
        assert!(c.show_start_screen && c.show_icon_pack_prompt, "a new settings file asks both");
        assert!(should_show(&c, false));
        assert!(!should_show(&c, true));
        finish(&mut c);
        assert!(!c.show_start_screen && !c.show_icon_pack_prompt);
        assert!(!should_show(&c, false));
    }

    #[test]
    fn a_settings_file_without_the_flags_shows_it() {
        // An older settings file has neither field: both default to on, as the C# field initializers do.
        let c: ApplicationConfig = serde_json::from_str(r#"{"Language":"English"}"#).unwrap();
        assert!(c.show_start_screen && c.show_icon_pack_prompt);
        let c: ApplicationConfig = serde_json::from_str(r#"{"ShowStartScreen":false,"ShowIconPackPrompt":true}"#).unwrap();
        assert!(!should_show(&c, false));
        // Saved under the C# names.
        let mut c = config();
        finish(&mut c);
        let json = serde_json::to_value(&c).unwrap();
        assert_eq!(json["ShowStartScreen"], false);
        assert_eq!(json["ShowIconPackPrompt"], false);
    }

    #[test]
    fn theme_choice_covers_both_settings() {
        let mut o = ThemeOptions::default();
        assert_eq!(theme_choice(&o), ThemeChoice::Dark);
        assert!(set_theme_choice(&mut o, ThemeChoice::Light));
        assert_eq!((o.theme.as_str(), o.use_system_theme), ("Light", false));
        // System keeps the theme it had.
        assert!(set_theme_choice(&mut o, ThemeChoice::System));
        assert_eq!((o.theme.as_str(), o.use_system_theme), ("Light", true));
        assert_eq!(theme_choice(&o), ThemeChoice::System);
        assert!(!set_theme_choice(&mut o, ThemeChoice::System));
        assert!(set_theme_choice(&mut o, ThemeChoice::Dark));
        assert_eq!((o.theme.as_str(), o.use_system_theme), ("Dark", false));
        // Anything but Light is Dark.
        o.theme = "Midnight".into();
        assert_eq!(theme_choice(&o), ThemeChoice::Dark);
        o.theme = "light".into();
        assert_eq!(theme_choice(&o), ThemeChoice::Light);
    }

    #[test]
    fn accent_presets_and_custom_colors() {
        let mut o = ThemeOptions::default();
        assert_eq!(selected_accent(&o), Some(0), "the default accent is the first swatch");
        assert!(set_accent_color(&mut o, preset(3)));
        assert_eq!(o.accent_color_hex, "#FFEC4899");
        assert_eq!(selected_accent(&o), Some(3));
        assert!(!set_accent_color(&mut o, preset(3)));
        // A color from the picker selects no swatch.
        assert!(set_accent_color(&mut o, Rgba8::rgb(0x123456)));
        assert_eq!(o.accent_color_hex, "#FF123456");
        assert_eq!(selected_accent(&o), None);
        // A stored color that does not parse or is transparent reads as the default.
        o.accent_color_hex = "nonsense".into();
        assert_eq!(accent_color(&o), preset(0));
        o.accent_color_hex = "#00EC4899".into();
        assert_eq!(selected_accent(&o), Some(0));
        o.accent_color_hex = "#8b5cf6".into();
        assert_eq!(selected_accent(&o), Some(2));
    }

    #[test]
    fn icon_pack_and_spacing() {
        let mut o = ThemeOptions::default();
        assert_eq!(icon_pack(&o), IconPack::Modern);
        assert!(set_icon_pack(&mut o, IconPack::Legacy));
        assert_eq!(o.icon_pack, "Legacy");
        assert!(!set_icon_pack(&mut o, IconPack::Legacy));
        assert!(set_icon_pack(&mut o, IconPack::Modern));
        assert_eq!(o.icon_pack, "Modern");

        o.menu_spacing = Some(4);
        o.settings_spacing = Some(9);
        assert!(!set_compact(&mut o, false), "no change keeps the per-area spacing");
        assert_eq!(o.menu_spacing, Some(4));
        assert!(set_compact(&mut o, true));
        assert!(o.compact_mode);
        assert_eq!((o.sidebar_spacing, o.menu_spacing, o.tool_menu_spacing, o.settings_spacing), (None, None, None, None));
    }

    #[test]
    fn every_language_but_automatic_has_a_flag() {
        for language in SupportedLanguage::ALL {
            match flag_country(*language) {
                None => assert_eq!(*language, SupportedLanguage::Automatic),
                Some(country) => assert!(sharex_icons::flag(country).is_some(), "no flag for {language:?}"),
            }
        }
    }

    #[test]
    fn labels_lose_their_colon() {
        assert_eq!(remove_trailing_colon("Theme:"), "Theme");
        assert_eq!(remove_trailing_colon("Accent color: "), "Accent color");
        assert_eq!(remove_trailing_colon("テーマ："), "テーマ");
        assert_eq!(remove_trailing_colon("Spacing"), "Spacing");
    }

    #[test]
    fn a_choice_is_named_after_its_tile_and_claims_the_focus_only_while_its_list_has_it() {
        assert_eq!(choices_name(Choices::Theme).as_ref(), remove_trailing_colon(tr(m::ApplicationSettingsWindow_ThemeLabel)));
        assert_eq!(choices_name(Choices::Spacing).as_ref(), tr(m::ApplicationSettingsWindow_Spacing));
        let dark = choice_a11y(Choices::Theme, 2, true, true);
        assert_eq!((dark.name.as_ref(), dark.index, dark.selected, dark.focused), (tr(m::ApplicationSettingsWindow_Dark), 2, true, true));
        assert_eq!(choice_a11y(Choices::Accent, 0, false, true).name.as_ref(), DEFAULT_ACCENT);
        assert_eq!(choice_a11y(Choices::IconPack, 1, false, true).name.as_ref(), tr(m::ApplicationSettingsWindow_IconPackLegacy));
        assert_eq!(choice_a11y(Choices::Spacing, 0, false, true).name.as_ref(), tr(m::StartScreen_Spacious));
        // Only the selected choice claims the focus, and only while its list has the keyboard.
        assert!(!choice_a11y(Choices::Theme, 1, false, true).focused);
        let unfocused = choice_a11y(Choices::Theme, 2, true, false);
        assert!(unfocused.selected && !unfocused.focused);
    }

    #[test]
    fn the_accent_picker_opens_beside_its_button_when_neither_side_fits() {
        // The start screen at 100%: the button is 252..292 in a 658px window.
        let top = accent_popup_beside(252.0, 366.0, 658.0).expect("beside");
        assert!(252.0 + top >= 4.0 && 252.0 + top + ACCENT_POPUP_HEIGHT <= 654.0, "{top}");
        // Room below or above: it opens there, as before.
        assert_eq!(accent_popup_beside(252.0, 420.0, 712.0), None);
        assert_eq!(accent_popup_beside(400.0, 100.0, 540.0), None);
        // A window shorter than the picker: it scrolls above or below.
        assert_eq!(accent_popup_beside(150.0, 200.0, 390.0), None);
    }

    #[test]
    fn mini_windows_draw() {
        for choice in ThemeChoice::ALL {
            let svg = mini_window_svg(choice, Rgba8::rgb(0x09AAFF), Rgba8::rgb(0x0899E6));
            let bmp = sharex_icons::rasterize_svg(svg.as_bytes(), 186, 84).unwrap();
            let at = |x: usize, y: usize| &bmp.rgba[(y * 186 + x) * 4..(y * 186 + x) * 4 + 4];
            // The content column's background: light on the left, and on the right too unless it is System or Dark.
            let left = at(150, 70);
            let right = at(180, 70);
            match choice {
                ThemeChoice::Light => assert_eq!((left, right), (&[0xF5, 0xF5, 0xF7, 0xFF][..], &[0xF5, 0xF5, 0xF7, 0xFF][..])),
                ThemeChoice::Dark => assert_eq!((left, right), (&[0x27, 0x27, 0x27, 0xFF][..], &[0x27, 0x27, 0x27, 0xFF][..])),
                ThemeChoice::System => {
                    assert_eq!(at(60, 70), &[0xF5, 0xF5, 0xF7, 0xFF][..]);
                    assert_eq!(right, &[0x27, 0x27, 0x27, 0xFF][..]);
                }
            }
            // The accent button.
            let button = at(60, 55);
            assert!(button[2] > 0xD0 && button[0] < 0x20, "{choice:?} button {button:?}");
        }
    }

    #[test]
    fn start_screen_fits_1080p_at_125_percent() {
        // Deliberate sizing from #324 (D109): 700px wide, 680px initial height (fits to 658px on layout),
        // 40px logo, 140px theme previews (keeping 186:84 aspect), 48px rows, and 36px Get started button.
        assert_eq!((WIDTH, INITIAL_HEIGHT, LOGO, MINI_W, SETTING_ROW_HEIGHT, GET_STARTED_HEIGHT), (700.0, 680.0, 40.0, 140.0, 48.0, 36.0));
        assert!((MINI_H - MINI_W * 84.0 / 186.0).abs() < 0.01);
        const {
            assert!(LOGO < 72.0 && MINI_W < 186.0 && GET_STARTED_HEIGHT < 40.0);
            assert!(INITIAL_HEIGHT < 851.0, "must stay shorter than C#'s 851px height");
        }
        let scale = 1.25f32;
        let work_height_px = 1080.0 - 48.0;
        let window_frame_px = 39.0;
        assert!(INITIAL_HEIGHT * scale + window_frame_px <= work_height_px, "initial height {INITIAL_HEIGHT} overflows 1080p at 125%");
        assert!(851.0 * scale + window_frame_px > work_height_px, "C#'s 851px window exceeds 1080p at 125%");
    }
}
