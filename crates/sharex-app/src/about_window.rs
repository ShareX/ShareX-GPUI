//! The About window (`ShareX/Presentation/About/AboutWindow.axaml`): the ShareX logo, the product name and copyright in
//! a side panel, and the Team, Core Contributor and Links sections with clickable links. One
//! window at a time (`AboutWindowIntegration.Show`); Esc closes it.
//!
//! Not ported: the ShareX Clicker easter egg (SW-05, dropped). The update status under the product name (AS-11, #37)
//! is checked when the window opens: "Checking for updates...", then "ShareX is up to date.", "Update check failed." or
//! a button that opens the update window (`update_check`). With update checks off (`DisableUpdateCheck`, or
//! "Automatically check for updates" unticked) no check runs and the status is hidden.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use gpui::{
    div, img, prelude::FluentBuilder, px, size, App, AppContext, Context, FocusHandle, FontWeight, Global,
    ImageSource, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, RenderImage, SharedString,
    StatefulInteractiveElement, Styled, TextAlign, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions,
};
use sharex_l10n::{main as m, tr};
use crate::update_check::UpdateStatus;
use sharex_ui::{hsla, Theme};
use std::sync::Arc;
use std::time::Instant;

/// `HelpersLib/Links.cs`.
mod links {
    pub const WEBSITE: &str = "https://getsharex.com";
    pub const CHANGELOG: &str = "https://getsharex.com/changelog";
    pub const DONATE: &str = "https://getsharex.com/donate";
    pub const PRIVACY_POLICY: &str = "https://getsharex.com/privacy-policy";
    pub const GITHUB: &str = "https://github.com/ShareX/ShareX";
    pub const JAEX: &str = "https://github.com/Jaex";
    pub const MCORED: &str = "https://github.com/McoreD";
    pub const MICHAEL_BURR: &str = "https://github.com/CubityFirst";
    pub const DISCORD: &str = "https://discord.gg/ShareX";
    pub const X: &str = "https://x.com/ShareX";
    pub const REDDIT: &str = "https://www.reddit.com/r/sharex";
    pub const STEAM: &str = "https://store.steampowered.com/app/400040/ShareX/";
    pub const MICROSOFT_STORE: &str = "https://apps.microsoft.com/detail/9nblggh4z1sp";
}

/// `AboutSection`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AboutSection {
    pub title: &'static str,
    pub items: Vec<AboutLink>,
}

/// `AboutLinkItem`: the label on the left, the URL shown and opened on the right.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AboutLink {
    pub label: &'static str,
    pub url: &'static str,
}

fn link(label: &'static str, url: &'static str) -> AboutLink {
    AboutLink { label, url }
}

/// `AboutWindow.CreateSections`, with the Rust port's own Core Contributor section.
pub fn sections() -> Vec<AboutSection> {
    vec![
        AboutSection { title: tr(m::AboutWindow_Team), items: vec![link("Jaex", links::JAEX), link("McoreD", links::MCORED)] },
        AboutSection { title: tr(m::AboutWindow_CoreContributor), items: vec![link("Michael Burr", links::MICHAEL_BURR)] },
        AboutSection {
            title: tr(m::AboutWindow_Links),
            items: vec![
                link(tr(m::AboutWindow_Website), links::WEBSITE),
                link(tr(m::AboutWindow_ProjectPage), links::GITHUB),
                link(tr(m::AboutWindow_Changelog), links::CHANGELOG),
                link(tr(m::AboutWindow_PrivacyPolicy), links::PRIVACY_POLICY),
                link(tr(m::AboutWindow_Donate), links::DONATE),
                link("X", links::X),
                link("Discord", links::DISCORD),
                link("Reddit", links::REDDIT),
                link("Steam", links::STEAM),
                link("Microsoft Store", links::MICROSOFT_STORE),
            ],
        },
    ]
}

/// The open About window (`AboutWindowIntegration._window`).
#[derive(Default)]
struct OpenAboutWindow(Option<WindowHandle<AboutWindow>>);
impl Global for OpenAboutWindow {}

/// `AboutWindowIntegration.Show`: activates the open About window, or opens one.
pub fn show(cx: &mut App) {
    cx.default_global::<OpenAboutWindow>();
    if let Some(handle) = cx.global::<OpenAboutWindow>().0
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    cx.global_mut::<OpenAboutWindow>().0 = None;
    let Some(opening) = sharex_ui::single_window::begin("about", cx) else { return };

    let bounds = sharex_ui::window_place::centered(None, size(px(920.0), px(540.0)), cx);
    let title = SharedString::from(tr(m::AboutWindow_Title));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(650.0), px(500.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let product_name = crate::main_window::title(cx);
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so a second request after it finds it open.
        cx.global_mut::<OpenAboutWindow>().0 = window.window_handle().downcast::<AboutWindow>();
        window.on_window_should_close(cx, |_, cx| {
            cx.global_mut::<OpenAboutWindow>().0 = None;
            true
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let update_disabled = !crate::update_check::should_auto_check(&crate::state::AppState::get(cx).config);
        let entity = cx.new(|_| AboutWindow { product_name, logo: None, focus, update: UpdateStatus::Checking, update_disabled, opened: Instant::now() });
        if !update_disabled {
            entity.update(cx, |this, cx| this.check_updates(cx));
        }
        entity
    });
    opening.detached(opened, "About window", cx);
}

/// `LogoImage`: 160x160.
const LOGO_SIZE: u32 = 160;

/// `ShareXResources.Logo`, the Rust port's own ShareX logo (256x256) in place of the C# one, embedded once for the About window,
/// the start screen, the tray's test upload and the custom uploader test.
pub(crate) static LOGO_PNG: &[u8] = include_bytes!("../assets/ShareX_Logo.png");

/// [`LOGO_PNG`] scaled to `size` device pixels.
pub(crate) fn logo(size: u32) -> Option<Arc<RenderImage>> {
    let image = image::load_from_memory_with_format(LOGO_PNG, image::ImageFormat::Png).ok()?.into_rgba8();
    let resized = if image.dimensions() == (size, size) {
        image
    } else {
        sharex_imaging::resize_filtered(&image, size, size, image::imageops::FilterType::Lanczos3)
    };
    Some(sharex_editor::surface::render_image(&resized, 0, 0, size, size))
}

pub struct AboutWindow {
    product_name: String,
    /// The logo and its size in device pixels, decoded again when the window's scale changes.
    logo: Option<(u32, Arc<RenderImage>)>,
    focus: FocusHandle,
    update: UpdateStatus,
    /// `SystemOptions.DisableUpdateCheck` or "Automatically check for updates" off: the update panel is hidden and no
    /// check runs.
    update_disabled: bool,
    /// When the window was made: `UpdateProgress`'s animation runs from then.
    opened: Instant,
}

impl AboutWindow {
    /// The logo at 160px for the window's scale; Avalonia scales the 256px source straight to the screen, so it is
    /// sharp at any scaling and never enlarged past the source.
    fn logo(&mut self, window: &mut Window) -> Option<Arc<RenderImage>> {
        let size = ((LOGO_SIZE as f32 * window.scale_factor()).round() as u32).clamp(1, 256);
        if self.logo.as_ref().is_none_or(|(s, _)| *s != size) {
            // Free the old size's texture when the window moves to a screen with another scale.
            if let Some((_, old)) = self.logo.take() {
                let _ = window.drop_image(old);
            }
            self.logo = logo(size).map(|image| (size, image));
        }
        self.logo.as_ref().map(|(_, image)| image.clone())
    }

    fn check_updates(&self, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        crate::update_check::check_in_background(cx, move |status, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.update = status;
                cx.notify();
            });
        });
    }

    fn retry_update_check(&mut self, cx: &mut Context<Self>) {
        crate::update_check::forget_rate_limit();
        self.update = UpdateStatus::Checking;
        self.opened = Instant::now();
        cx.notify();
        self.check_updates(cx);
    }

    /// `UpdatePanel` (`StackPanel Spacing="6"`): while checking, `UpdateProgress` (an indeterminate bar declared 180x3,
    /// so Fluent's minimum 200x4) over the status text; then the text, or the "newer version" link that opens the update
    /// window. Failed and rate-limited checks include a Retry link. The text inherits the window's 13, Normal; links
    /// use `about-link` styling like the section links.
    fn update_status(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let text = |t: String| div().w_full().text_align(TextAlign::Center).text_size(px(13.0)).font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(t));
        let p = &theme.palette;
        // The line rounded as the section links' is ([`Self::sections_view`]), and the 1px transparent border scaled.
        let scale = window.scale_factor();
        let about_link = |id: &'static str, label: &'static str| {
            sharex_ui::a11y::button(div().id(id), label)
                .text_font(theme.content_font_family)
                .line_height(px(sharex_ui::layout_round::round_up(LINK_FONT_SIZE * theme.content_line_height, scale)))
                .text_size(px(LINK_FONT_SIZE))
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(p.link))
                .scaled_border(1.0)
                .border_color(gpui::transparent_black())
                .underline()
                .cursor_pointer()
                .child(label)
        };
        let failed_with_retry = |message: String, cx: &mut Context<Self>| {
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(text(message))
                .child(
                    about_link("about-update-retry", tr(sharex_l10n::ui::MessageBox_Retry))
                        .debug_selector(|| "about-update-retry".into())
                        .on_click(cx.listener(|this, _, _, cx| this.retry_update_check(cx)))
                        .map(|d| sharex_ui::focus::tab_stop(d, true, &theme.palette)),
                )
                .into_any_element()
        };
        match &self.update {
            UpdateStatus::Checking => div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(sharex_ui::progress::indeterminate_bar(self.opened.elapsed(), 4.0, p, window))
                .child(text(tr(m::AboutWindow_CheckingForUpdates).to_string()))
                .into_any_element(),
            UpdateStatus::UpToDate => text(tr(m::AboutWindow_UpToDate).to_string()).into_any_element(),
            UpdateStatus::Failed => failed_with_retry(tr(m::AboutWindow_UpdateCheckFailed).to_string(), cx),
            UpdateStatus::RateLimited(until) => failed_with_retry(crate::update_check::rate_limit_message(*until), cx),
            UpdateStatus::Available(release) => {
                let release = release.clone();
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        about_link("about-update-available", tr(m::AboutWindow_NewVersionAvailable))
                            .on_click(cx.listener(move |_, _, _, cx| crate::update_check::show(release.clone(), cx)))
                            .map(|d| sharex_ui::focus::tab_stop(d, true, &theme.palette)),
                    )
                    .into_any_element()
            }
        }
    }

    /// The left column (`AboutPanel`): 300px wide, 24px padding.
    fn side_panel(&self, theme: &Theme, logo: Option<Arc<RenderImage>>, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = &theme.palette;
        div()
            .w(px(300.0))
            .flex_none()
            .h_full()
            .bg(hsla(p.background_panel))
            .p(px(24.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.0))
            // The 240x330 logo area: the logo 50px from the top, "ShareX" 225px from the top.
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(240.0))
                    .h(px(330.0))
                    .children(logo.map(|logo| {
                        div()
                            .absolute()
                            .top(px(50.0))
                            .left(px((240.0 - LOGO_SIZE as f32) / 2.0))
                            .size(px(LOGO_SIZE as f32))
                            .child(img(ImageSource::Render(logo)).size(px(LOGO_SIZE as f32)))
                    }))
                    .child(
                        div()
                            .absolute()
                            .top(px(225.0))
                            .left_0()
                            .w_full()
                            .flex()
                            .justify_center()
                            .text_size(px(50.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(hsla(p.text))
                            .child("ShareX"),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .text_align(TextAlign::Center)
                    .text_size(px(21.0))
                    .child(self.product_name.clone()),
            )
            // `AboutDetailsPanel`: the update status.
            .children((!self.update_disabled).then(|| self.update_status(theme, window, cx)))
            .child(div().flex_1())
            .child(
                div()
                    .w_full()
                    .text_align(TextAlign::Center)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::NORMAL)
                    .child(sharex_ui::line_text::wrapping(tr(m::AboutWindow_Copyright))),
            )
    }

    /// `SectionsViewer`: the sections centred in the rest of the window, scrolling when they do not fit. The rows'
    /// margins, link border and line are rounded to device pixels at `scale` as Avalonia rounds each of them, so the
    /// rows are as far apart as the reference's at 125% and 150% (28 and 36 device pixels, #1080).
    fn sections_view(&self, theme: &Theme, scroll: gpui::ScrollHandle, scale: f32) -> impl IntoElement + use<> {
        use sharex_ui::layout_round::{round, round_up};
        let p = &theme.palette;
        // `HyperlinkButton` foreground: `ShareX.Brush.Link`.
        let link_color = hsla(p.link);
        // Built on each render so a language change applies at once.
        let sections = self::sections().into_iter().enumerate().map(|(si, section)| {
            div()
                .flex()
                .flex_col()
                .mr(px(8.0))
                .mb(px(round(14.0, scale)))
                .child(
                    div()
                        .mt(px(8.0))
                        .mb(px(4.0))
                        .text_size(px(17.0))
                        .line_height(px(round_up(17.0 * theme.line_height, scale)))
                        .child(section.title),
                )
                .children(section.items.into_iter().enumerate().map(|(ii, item)| {
                    let url = item.url;
                    div()
                        .flex()
                        .items_center()
                        .my(px(round(2.0, scale)))
                        .child(div().w(px(180.0)).flex_none().font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(item.label)))
                        .child(
                            // Read with the label beside it, which is no node of its own.
                            sharex_ui::a11y::help_text(sharex_ui::a11y::button(div().id(("about-link", si * 100 + ii)), url), item.label)
                                // `ColumnDefinitions="180,*"`: in a narrow window the URL is cut off on the right.
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_font(theme.content_font_family)
                                .line_height(px(round_up(LINK_FONT_SIZE * theme.content_line_height, scale)))
                                .text_size(px(LINK_FONT_SIZE))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(link_color)
                                // The Fluent `HyperlinkButton` keeps its 1px transparent border and underlines its text.
                                .scaled_border(1.0)
                                .border_color(gpui::transparent_black())
                                .underline()
                                .cursor_pointer()
                                .on_click(move |_, _, _| crate::menus::open_url(url))
                                .map(|d| sharex_ui::focus::tab_stop(d, true, &theme.palette))
                                .child(url),
                        )
                }))
        });
        // `Margin="22,14,14,14"`.
        div().flex_1().min_w_0().h_full().pt(px(14.0)).pb(px(14.0)).pl(px(22.0)).pr(px(14.0)).child(
            sharex_ui::scroll_bar::reserve_for(sharex_ui::focus::scroll_viewer(div(), &scroll), &scroll, theme.always_expand_scroll_bars)
                .id("about-sections")
                .size_full()
                .overflow_x_hidden()
                .overflow_y_scroll()
                .track_scroll(&scroll)
                // Centred while the sections fit; when the window is narrower they keep to the left edge and no wider
                // than the view (horizontal scrolling is disabled), as the `ScrollViewer` does.
                .child(
                    div()
                        .min_h_full()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .child(div().mx_auto().max_w_full().flex().flex_col().children(sections)),
                )
                .map(|d| sharex_ui::scroll_bar::page_keys(d, &scroll))
                .child(sharex_ui::scroll_bar::vertical(&scroll)),
        )
    }
}

/// `HyperlinkButton` text: the Fluent `ControlContentThemeFontSize`.
const LINK_FONT_SIZE: f32 = 14.0;

impl Render for AboutWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let logo = self.logo(window);
        let theme = Theme::get(cx).clone();
        let p = &theme.palette;
        div()
            .id("about-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .flex()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.global_mut::<OpenAboutWindow>().0 = None;
                    window.remove_window();
                }
            }))
            .child(self.side_panel(&theme, logo, window, cx))
            .child(self.sections_view(&theme, sharex_ui::focus::keyed_scroll("about-sections", window, cx), window.scale_factor()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_match_sharex() {
        let s = sections();
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].title, "Team");
        assert_eq!(s[0].items, vec![link("Jaex", "https://github.com/Jaex"), link("McoreD", "https://github.com/McoreD")]);
        assert_eq!(s[1].title, "Core Contributor");
        assert_eq!(s[1].items, vec![link("Michael Burr", "https://github.com/CubityFirst")]);
        assert_eq!(s[2].title, "Links");
        let labels: Vec<_> = s[2].items.iter().map(|l| l.label).collect();
        assert_eq!(
            labels,
            ["Website", "Project page", "Changelog", "Privacy policy", "Donate", "X", "Discord", "Reddit", "Steam", "Microsoft Store"]
        );
        assert!(s.iter().flat_map(|s| &s.items).all(|l| l.url.starts_with("https://")));
    }

    #[test]
    fn logo_is_decoded_at_the_requested_size() {
        for size in [160, 240, 256] {
            let image = logo(size).unwrap();
            assert_eq!(image.size(0), gpui::size(gpui::DevicePixels(size as i32), gpui::DevicePixels(size as i32)));
        }
    }

    #[gpui::test]
    fn failed_and_rate_limited_states_show_retry_and_restart_checking(cx: &mut gpui::TestAppContext) {
        let dir = crate::test_support::temp_dir("about-retry");
        cx.update(|cx| {
            gpui::init(cx);
            Theme::init(cx, sharex_theme::ThemeKind::Dark);
            let mut state = crate::state::AppState::load(sharex_core::AppPaths {
                personal_folder: dir.to_path_buf(),
                portable: false,
                sandbox: true,
            });
            // Keep Retry from making a real GitHub request during the test.
            state.config = serde_json::from_str(r#"{"DisableUpdateCheck":true}"#).unwrap();
            cx.set_global(state);
        });

        let until = chrono::DateTime::from_timestamp(1_797_990_000, 0).unwrap();
        let stale = Instant::now() - std::time::Duration::from_secs(30);
        let (view, cx) = cx.add_window_view(|_, cx| AboutWindow {
            product_name: "ShareX".into(),
            logo: None,
            focus: cx.focus_handle(),
            update: UpdateStatus::RateLimited(until),
            update_disabled: false,
            opened: stale,
        });
        cx.simulate_resize(size(px(920.0), px(540.0)));
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let expected = crate::update_check::rate_limit_message(until);
        assert!(expected.contains("GitHub"), "{expected}");
        let retry = cx.debug_bounds("about-update-retry").expect("Retry link should render when rate limited");
        assert!(retry.right() <= px(300.0) && retry.bottom() <= px(540.0), "Retry should stay inside the 300px side panel: {retry:?}");

        cx.simulate_click(retry.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        view.read_with(cx, |this, _| {
            assert_eq!(this.update, UpdateStatus::Checking);
            assert!(this.opened > stale, "Retry should restart the progress animation timer");
        });

        view.update(cx, |this, cx| {
            this.update = UpdateStatus::Failed;
            this.opened = stale;
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let retry = cx.debug_bounds("about-update-retry").expect("Retry link should render when failed");
        assert!(retry.right() <= px(300.0) && retry.bottom() <= px(540.0), "Retry should stay inside the 300px side panel: {retry:?}");
        cx.simulate_click(retry.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        view.read_with(cx, |this, _| {
            assert_eq!(this.update, UpdateStatus::Checking);
            assert!(this.opened > stale);
        });
    }
}
