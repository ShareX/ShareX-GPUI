//! Applies the theme settings (`ThemeManager.ApplyConfiguredSettings`): dark or light, the system's preference
//! when "Follow system theme" is on, the accent color or the system's when "Follow system accent color" is on, the
//! icon pack and the spacing (`ThemeManager.ApplySpacing`). Changes apply at once, as in the reference, and so do the
//! system's while either option is on.

use crate::state::AppState;
use crate::sys;
use gpui::{App, Global, WindowAppearance};
use sharex_core::settings::ThemeOptions;
use sharex_icons::IconPack;
use sharex_theme::density::clamp_spacing;
use sharex_theme::{Density, Palette, Spacing, SpacingArea, ThemeChoice, ThemeKind};

/// The light or dark preference GPUI reads from the system.
fn system_kind(appearance: WindowAppearance) -> ThemeKind {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeKind::Dark,
        WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeKind::Light,
    }
}

/// Whether the system's colors matter (`ThemeManager.SetPlatformSettings` subscribes only then).
fn follows_system(o: &ThemeOptions) -> bool {
    o.use_system_theme || o.use_system_accent_color
}

/// The palette and icon pack the settings ask for, with the system's colors as reported now.
fn resolve(o: &ThemeOptions, appearance: impl FnOnce() -> WindowAppearance, accent: impl FnOnce() -> Option<sharex_theme::Rgba8>) -> (Palette, IconPack) {
    let choice = ThemeChoice {
        theme: &o.theme,
        use_system_theme: o.use_system_theme,
        accent_hex: &o.accent_color_hex,
        use_system_accent_color: o.use_system_accent_color,
        system_kind: o.use_system_theme.then(|| system_kind(appearance())),
        system_accent: if o.use_system_accent_color { accent() } else { None },
    };
    let icon_pack = if o.icon_pack.eq_ignore_ascii_case("Legacy") { IconPack::Legacy } else { IconPack::Modern };
    (choice.palette(), icon_pack)
}

/// The light or dark appearance the system's own parts of ShareX's windows take (the macOS title bars, a save panel's
/// sheet), as Avalonia's `SetFrameThemeVariant` gives them the app's theme: the chosen one, or `None` to follow the
/// system's while the theme does (#1545). GPUI sets it on macOS only.
fn frame_appearance(o: &ThemeOptions, palette: &Palette) -> Option<WindowAppearance> {
    (!o.use_system_theme).then(|| if palette.is_dark() { WindowAppearance::Dark } else { WindowAppearance::Light })
}

/// The appearance last given to the system's parts of the windows; `None` while they follow the system's.
#[derive(Default)]
struct FrameAppearance(Option<WindowAppearance>);
impl Global for FrameAppearance {}

/// The palette and icon pack for `o` ([`resolve`]), with the system's parts of the windows given the theme's appearance
/// ([`frame_appearance`]). Following the system again first drops the chosen appearance, so that GPUI reads the
/// system's own and not the one ShareX set. Set only when it changes: each change is reported to the windows'
/// appearance observers, which apply the theme again.
fn resolve_and_set_frame(o: &ThemeOptions, cx: &mut App) -> (Palette, IconPack) {
    if o.use_system_theme {
        set_frame(None, cx);
    }
    let resolved = resolve(o, || cx.window_appearance(), sys::system_accent_color);
    if let Some(appearance) = frame_appearance(o, &resolved.0) {
        set_frame(Some(appearance), cx);
    }
    resolved
}

fn set_frame(appearance: Option<WindowAppearance>, cx: &mut App) {
    let current = cx.default_global::<FrameAppearance>();
    if current.0 != appearance {
        current.0 = appearance;
        cx.set_window_appearance(appearance);
    }
}

/// `ApplicationThemeOptions.SetSpacing`: stores an area's spacing, clamped to 0..200, or none to follow compact mode.
pub fn set_spacing(o: &mut ThemeOptions, area: SpacingArea, spacing: Option<i32>) {
    let spacing = clamp_spacing(spacing);
    match area {
        SpacingArea::Sidebar => o.sidebar_spacing = spacing,
        SpacingArea::Menus => o.menu_spacing = spacing,
        SpacingArea::ToolMenus => o.tool_menu_spacing = spacing,
        SpacingArea::SettingsWindows => o.settings_spacing = spacing,
    }
}

/// `ApplicationThemeOptions.ResetSpacing`: every area follows compact mode again.
pub fn reset_spacing(o: &mut ThemeOptions) {
    for area in SpacingArea::ALL {
        set_spacing(o, area, None);
    }
}

/// Each area's spacing (`ApplicationThemeOptions.GetSpacing`).
pub fn spacing(o: &ThemeOptions) -> Spacing {
    Spacing::resolve(o.sidebar_spacing, o.menu_spacing, o.tool_menu_spacing, o.settings_spacing, o.compact_mode)
}

/// Applies the theme settings to every window. Redraws only when a color, the icon pack, the spacing or the scroll bar setting
/// changed.
pub fn apply(cx: &mut App) {
    let options = AppState::get(cx).config.theme_options.clone();
    let density = Density::for_spacing(spacing(&options));
    let always_expand_scroll_bars = options.always_expand_scroll_bars;
    let (palette, icon_pack) = resolve_and_set_frame(&options, cx);
    if let Some(theme) = cx.try_global::<sharex_ui::Theme>()
        && theme.palette == palette
        && theme.icon_pack == icon_pack
        && theme.density == density
        && theme.always_expand_scroll_bars == always_expand_scroll_bars
    {
        return;
    }
    if !cx.has_global::<sharex_ui::Theme>() {
        sharex_ui::Theme::init(cx, palette.kind);
    }
    let theme = cx.global_mut::<sharex_ui::Theme>();
    theme.palette = palette;
    theme.icon_pack = icon_pack;
    theme.always_expand_scroll_bars = always_expand_scroll_bars;
    let spacing_changed = theme.density != density;
    let old = std::mem::replace(&mut theme.density, density);
    cx.refresh_windows();
    if spacing_changed {
        // `ThemeManager.SpacingChanged`: windows sized from the spacing follow it. Deferred, because the change
        // usually comes from a settings window's own event, and a window cannot be updated through its handle then.
        cx.defer(move |cx| {
            crate::main_window::spacing_changed(&old, cx);
            for window in cx.windows() {
                if let Some(settings) = window.downcast::<sharex_ui::settings::SettingsView>() {
                    sharex_ui::settings::follow_window_width(settings, &old, cx);
                }
            }
        });
    }
}

/// Sets the theme up from the saved options alone, for a process that only shows a message box (no [`AppState`]).
pub fn init_for_message_box(options: &ThemeOptions, cx: &mut App) {
    let (palette, icon_pack) = resolve_and_set_frame(options, cx);
    sharex_ui::Theme::init(cx, palette.kind);
    let theme = cx.global_mut::<sharex_ui::Theme>();
    theme.palette = palette;
    theme.icon_pack = icon_pack;
    theme.density = Density::for_spacing(spacing(options));
    theme.always_expand_scroll_bars = options.always_expand_scroll_bars;
}

/// Reapplies the theme after the system's colors changed (`OnPlatformColorValuesChanged`), if it follows them.
pub fn system_colors_changed(cx: &mut App) {
    crate::tray::system_mode_changed(cx);
    if follows_system(&AppState::get(cx).config.theme_options) {
        apply(cx);
    }
}

struct SystemColorWatch(#[allow(dead_code)] Option<sys::ColorWatch>);
impl Global for SystemColorWatch {}

/// Starts following the system's color changes where the system reports them outside a window (Windows'
/// `UISettings.ColorValuesChanged`, which also reports accent changes, AppKit's `NSSystemColorsDidChangeNotification`
/// on macOS, and the XDG desktop portal's accent color on Linux). Light and dark changes also arrive through the main
/// window's appearance observer, on every system.
pub fn watch_system(cx: &mut App) {
    if cx.has_global::<SystemColorWatch>() {
        return;
    }
    // The settings windows and the start screen can open before the main window (a silent start, the first run),
    // so they observe the system's light or dark preference too.
    cx.observe_new(|_: &mut sharex_ui::settings::SettingsView, window, cx| observe_appearance(window, cx)).detach();
    cx.observe_new(|_: &mut crate::start_screen::StartScreen, window, cx| observe_appearance(window, cx)).detach();
    let (sender, receiver) = async_channel::unbounded::<()>();
    let watch = sys::watch_system_colors(move || {
        let _ = sender.try_send(());
    });
    if watch.is_some() {
        cx.spawn(async move |cx| {
            while receiver.recv().await.is_ok() {
                // Several changes in a row (Windows sends one per color) apply once.
                while receiver.try_recv().is_ok() {}
                cx.update(system_colors_changed);
            }
        })
        .detach();
    }
    cx.set_global(SystemColorWatch(watch));
}

/// Reapplies the theme when the system's colors change while `window` is open, and once now, as they may have
/// changed while no window observed them.
fn observe_appearance<V: 'static>(window: Option<&mut gpui::Window>, cx: &mut gpui::Context<V>) {
    if let Some(window) = window {
        cx.observe_window_appearance(window, |_, _, cx| system_colors_changed(cx)).detach();
    }
    cx.defer(system_colors_changed);
}

/// The main window's theme button (`OnThemeToggleClick`): switches to the other theme and stops following the
/// system's.
pub fn toggle(cx: &mut App) {
    let dark = sharex_ui::Theme::get(cx).palette.is_dark();
    let state = AppState::get_mut(cx);
    state.config.theme_options.theme = if dark { "Light".into() } else { "Dark".into() };
    state.config.theme_options.use_system_theme = false;
    state.save();
    apply(cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_theme::{Rgba8, DEFAULT_ACCENT};

    fn options() -> ThemeOptions {
        ThemeOptions::default()
    }

    #[test]
    fn defaults_are_dark_with_the_default_accent() {
        let (p, pack) = resolve(&options(), || panic!("not following the system"), || panic!("not following the system"));
        assert_eq!(p, Palette::dark());
        assert_eq!(pack, IconPack::Modern);
    }

    #[test]
    fn configured_light_theme_and_accent() {
        let o = ThemeOptions { theme: "Light".into(), accent_color_hex: "#FFE81123".into(), icon_pack: "Legacy".into(), ..options() };
        let (p, pack) = resolve(&o, || WindowAppearance::Dark, || None);
        assert_eq!(p.kind, ThemeKind::Light);
        assert_eq!(p.accent_icon, Rgba8::rgb(0xE81123));
        assert_eq!(pack, IconPack::Legacy);
    }

    #[test]
    fn follows_the_system_theme_and_accent() {
        let o = ThemeOptions { use_system_theme: true, use_system_accent_color: true, ..options() };
        assert!(follows_system(&o));
        let (p, _) = resolve(&o, || WindowAppearance::VibrantLight, || Some(Rgba8::rgb(0x0078D4)));
        assert_eq!(p.kind, ThemeKind::Light);
        assert_eq!(p.accent_icon, Rgba8::rgb(0x0078D4));
        // No system accent (a Windows without `UISettings`): the configured one.
        let (p, _) = resolve(&o, || WindowAppearance::Dark, || None);
        assert_eq!(p.kind, ThemeKind::Dark);
        assert_eq!(p.accent_icon, DEFAULT_ACCENT);
    }

    /// #1545: the title bars take the chosen theme, and follow the system's while the theme does.
    #[test]
    fn the_title_bars_take_the_chosen_theme() {
        let light = ThemeOptions { theme: "Light".into(), ..options() };
        assert_eq!(frame_appearance(&light, &Palette::light()), Some(WindowAppearance::Light));
        assert_eq!(frame_appearance(&options(), &Palette::dark()), Some(WindowAppearance::Dark));
        let system = ThemeOptions { use_system_theme: true, ..options() };
        assert_eq!(frame_appearance(&system, &Palette::light()), None);
    }

    #[test]
    fn spacing_follows_compact_mode_until_set() {
        let mut o = options();
        assert_eq!(spacing(&o), Spacing::uniform(100));
        o.compact_mode = true;
        assert_eq!(spacing(&o), Spacing::uniform(0));
        set_spacing(&mut o, SpacingArea::Menus, Some(250));
        assert_eq!(o.menu_spacing, Some(200));
        assert_eq!(spacing(&o), Spacing { menus: 200, ..Spacing::uniform(0) });
        reset_spacing(&mut o);
        assert_eq!((o.sidebar_spacing, o.menu_spacing, o.tool_menu_spacing, o.settings_spacing), (None, None, None, None));
    }

    #[test]
    fn spacing_fields_round_trip_in_the_csharp_format() {
        // `ApplicationThemeOptions`: nullable ints, written as `null` when they follow compact mode.
        let o: ThemeOptions = serde_json::from_str(r#"{"CompactMode":true,"SidebarSpacing":35,"MenuSpacing":null,"ToolMenuSpacing":200}"#).unwrap();
        assert_eq!(spacing(&o), Spacing { sidebar: 35, menus: 0, tool_menus: 200, settings: 0 });
        let json = serde_json::to_value(&o).unwrap();
        assert_eq!(json["SidebarSpacing"], 35);
        assert!(json["MenuSpacing"].is_null() && json["SettingsSpacing"].is_null());
        assert_eq!(json["ToolMenuSpacing"], 200);
        assert_eq!(json["CompactMode"], true);
    }

    #[test]
    fn system_changes_matter_only_when_followed() {
        assert!(!follows_system(&options()));
        assert!(follows_system(&ThemeOptions { use_system_accent_color: true, ..options() }));
    }
}
