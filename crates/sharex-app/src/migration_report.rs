//! The Migration report window (issue #134, R008 §3.7), built with the `routes-ui` feature: only the Migration tab of the
//! routes window ([`crate::destination_routes`]) opens it.

use crate::dialog_style::{card, close, dialog_button, line_box};
use sharex_ui::fonts::TextFont as _;
use gpui::{
    div, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, Context, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_icons::app as i;
use sharex_l10n::{helpers as h, main as m, tr, Key};
use sharex_theme::Palette;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{content_text, hsla, icon, Theme};
use sharex_uploaders::MigrationReport;

/// One section of [`MigrationReportView`]: a heading, its plain rows, and whether it needs attention. `attention`
/// is set only for the unmapped items, which `MigrationReport::format_summary` marks with a `!`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationReportSection {
    pub title: String,
    pub rows: Vec<String>,
    pub attention: bool,
}

/// The plain data the Migration report window renders, built only from a [`MigrationReport`]: every string it
/// shows is a `sharex_l10n` string or one of the report's own strings.
///
/// Empty state: when all four report lists are empty the view holds no sections and `empty_message` is set to
/// "Nothing was migrated." instead, so the window shows one line rather than four empty headings. Otherwise the
/// instance and route sections are always present, with their count in the title even at zero (mirroring
/// `format_summary`, which always prints both headers), while the hotkey override and unmapped sections appear
/// only when non-empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationReportView {
    /// The heading, plain: "Migration report".
    pub title: String,
    pub sections: Vec<MigrationReportSection>,
    /// `Some("Nothing was migrated.")` for an all-empty report, `None` otherwise.
    pub empty_message: Option<String>,
}

impl MigrationReportView {
    /// Builds the view from `report`, in `format_summary`'s order: "Instances created", "Routes created",
    /// "Hotkey route overrides" (only when non-empty) and the unmapped items as "Needs attention" (only when
    /// non-empty, with `attention` set). Each title carries its row count. No data is invented: the rows are the
    /// report's own strings.
    pub fn from_report(report: &MigrationReport) -> Self {
        let section = |title: Key, rows: &[String], attention: bool| MigrationReportSection {
            title: tr(title).replace("{0}", &rows.len().to_string()),
            rows: rows.to_vec(),
            attention,
        };
        let is_empty = report.created_instances.is_empty()
            && report.created_routes.is_empty()
            && report.hotkey_overrides.is_empty()
            && report.unmapped.is_empty();
        let sections = if is_empty {
            Vec::new()
        } else {
            let mut sections = vec![
                section(m::MigrationReportWindow_InstancesCreated, &report.created_instances, false),
                section(m::MigrationReportWindow_RoutesCreated, &report.created_routes, false),
            ];
            if !report.hotkey_overrides.is_empty() {
                sections.push(section(m::MigrationReportWindow_HotkeyRouteOverrides, &report.hotkey_overrides, false));
            }
            if !report.unmapped.is_empty() {
                sections.push(section(m::MigrationReportWindow_NeedsAttention, &report.unmapped, true));
            }
            sections
        };
        Self {
            title: tr(m::MigrationReportWindow_Title).to_string(),
            sections,
            empty_message: is_empty.then(|| tr(m::MigrationReportWindow_Empty).to_string()),
        }
    }
}

/// Opens the Migration report window for `report`: the created instances, routes, hotkey route overrides and
/// unmapped items of a finished `migrate_from_legacy` run. One window per call, centered and resizable, sized to
/// its content with the list scrolling when it is long.
pub fn show_migration_report(report: &MigrationReport, cx: &mut App) {
    let view = MigrationReportView::from_report(report);
    // The window grows with its headings and rows up to a cap, like the picker's option list; past that it scrolls.
    let lines = view.sections.iter().map(|s| 1 + s.rows.len()).sum::<usize>() + usize::from(view.empty_message.is_some());
    let height = (210.0 + lines.min(14) as f32 * 30.0).clamp(320.0, 620.0);
    let bounds = sharex_ui::window_place::centered(None, size(px(640.0), px(height)), cx);
    let title = SharedString::from(format!("ShareX - {}", view.title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(420.0), px(240.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        let view = cx.new(|cx| MigrationReportWindow::new(view, window, cx));
        window.activate_window();
        view
    });
    sharex_ui::open_detached(opened, "migration report window", cx);
}

/// The Migration report window: the view as a read-only, scrollable list with one Close button. Nothing is
/// selectable and Enter is not a default action; only Close or Escape closes the window.
struct MigrationReportWindow {
    view: MigrationReportView,
    focus: FocusHandle,
}

impl MigrationReportWindow {
    fn new(view: MigrationReportView, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { view, focus: sharex_ui::focus::initial_focus(window, cx) }
    }

    /// The toolbar-colored heading with the icon tile, like the prompt dialogs' header.
    fn header(&self, p: &Palette, cx: &App) -> impl IntoElement {
        let line_height = Theme::get(cx).line_height;
        div()
            .flex_none()
            .bg(hsla(p.background_toolbar))
            .px(px(18.0))
            .py(px(12.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .size(px(36.0))
                    .flex_none()
                    .rounded(px(6.0))
                    .bg(hsla(p.background_panel))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(i::DATABASE_BACKUP, 18.0, p.accent_icon)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(line_box(17.0, line_height))
                    .text_size(px(17.0))
                    .text_color(hsla(p.accent_text))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(self.view.title.clone()),
            )
    }

    /// One scrollable card: a section heading, then its rows, all plain text. The attention heading uses the
    /// error color so the unmapped items stand out, and its rows wrap instead of being cut off by an ellipsis,
    /// because the part that needs attention is at the end of the line.
    fn body(&self, p: &Palette, scroll: &gpui::ScrollHandle, cx: &gpui::App) -> AnyElement {
        let mut list = div().id("migration-report-list").size_full().overflow_y_scroll().track_scroll(scroll).p(px(12.0)).flex().flex_col().gap(px(6.0));
        if let Some(message) = &self.view.empty_message {
            list = list.child(
                content_text(div()).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(message.clone()),
            );
        }
        for section in &self.view.sections {
            let heading = if section.attention { p.status_error } else { p.text };
            list = list
                .child(content_text(div()).font_weight(FontWeight::SEMIBOLD).text_color(hsla(heading)).child(section.title.clone()))
                .children(section.rows.iter().map(|row| {
                    let line = content_text(div())
                        .pl(px(12.0))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hsla(p.text))
                        .overflow_hidden();
                    if section.attention {
                        line.whitespace_normal().child(row.clone())
                    } else {
                        line.whitespace_nowrap().text_ellipsis().child(row.clone())
                    }
                }));
        }
        card(p).flex_1().min_h_0().child(list.vertical_scroll_bar(scroll, cx)).into_any_element()
    }

    /// The single Close button, primary like the other dialogs' action buttons; it only closes the window.
    fn footer(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_none()
            .px(px(18.0))
            .pb(px(18.0))
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(div().flex_1())
            .child(content_text(dialog_button("close", tr(h::OutputBoxWindow_Close), 96.0, true, true, p)).on_click(cx.listener(|_, _, window, cx| close(window, cx))))
    }
}

impl Render for MigrationReportWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let scroll = sharex_ui::focus::keyed_scroll("migration-report-list", window, cx);
        let theme = Theme::get(cx);
        let (p, font_family, line_height) = (theme.palette.clone(), theme.font_family, theme.line_height);
        div()
            .id("migration-report-dialog")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            // Enter is not a default action: this report window only ever closes.
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key.as_str() == "escape" {
                    close(window, cx);
                }
            }))
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.header(&p, cx))
                    .child(self.body(&p, &scroll, cx))
                    .child(self.footer(&p, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_report_empty_report_shows_the_empty_message_and_no_sections() {
        let view = MigrationReportView::from_report(&MigrationReport::default());
        assert_eq!(view.title, "Migration report");
        assert!(view.sections.is_empty());
        assert_eq!(view.empty_message.as_deref(), Some("Nothing was migrated."));
    }

    #[test]
    fn migration_report_all_four_lists_build_four_sections_in_order() {
        let report = MigrationReport {
            created_instances: vec!["Imgur [Imgur] (f81d4fae)".into(), "Backup [AmazonS3] (0f2a1b3c)".into()],
            created_routes: vec!["Images -> Imgur".into(), "Text files -> Pastebin".into()],
            hotkey_overrides: vec!["Hotkey #2 (RectangleRegion): 1 override(s)".into()],
            unmapped: vec!["Hotkey #3: unknown destination 'Nope'; routed to Other files.".into()],
        };
        let view = MigrationReportView::from_report(&report);
        assert_eq!(view.empty_message, None);
        let titles: Vec<&str> = view.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            vec![
                "Instances created (2)",
                "Routes created (2)",
                "Hotkey route overrides (1)",
                "Needs attention (1)",
            ]
        );
        assert_eq!(view.sections[0].rows, report.created_instances);
        assert_eq!(view.sections[1].rows, report.created_routes);
        assert_eq!(view.sections[2].rows, report.hotkey_overrides);
        assert_eq!(view.sections[3].rows, report.unmapped);
        // Only the unmapped section needs attention.
        assert_eq!(view.sections.iter().map(|s| s.attention).collect::<Vec<_>>(), vec![false, false, false, true]);
    }

    #[test]
    fn migration_report_only_instances_leaves_the_optional_sections_out() {
        let report = MigrationReport { created_instances: vec!["Imgur [Imgur] (f81d4fae)".into()], ..Default::default() };
        let view = MigrationReportView::from_report(&report);
        let titles: Vec<&str> = view.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, vec!["Instances created (1)", "Routes created (0)"]);
        assert_eq!(view.sections[0].rows, vec!["Imgur [Imgur] (f81d4fae)".to_string()]);
        assert!(view.sections.iter().all(|s| !s.attention));
        assert_eq!(view.empty_message, None);
    }

    #[test]
    fn migration_report_five_hundred_instances_keep_every_row_in_order() {
        let instances: Vec<String> = (0..500).map(|n| format!("Instance {n:03}")).collect();
        let report = MigrationReport { created_instances: instances.clone(), ..Default::default() };
        let view = MigrationReportView::from_report(&report);
        assert_eq!(view.sections[0].title, "Instances created (500)");
        assert_eq!(view.sections[0].rows, instances);
        assert_eq!(view.sections[0].rows.first().map(String::as_str), Some("Instance 000"));
        assert_eq!(view.sections[0].rows.last().map(String::as_str), Some("Instance 499"));
    }

    #[test]
    fn migration_report_view_is_exactly_the_report_and_nothing_else() {
        let report = MigrationReport {
            created_instances: vec!["Imgur [Imgur] (f81d4fae)".into()],
            created_routes: vec!["Text files -> Pastebin".into()],
            hotkey_overrides: Vec::new(),
            unmapped: vec!["Hotkey #3: unknown destination 'Nope'; routed to Other files.".into()],
        };
        let expected = MigrationReportView {
            title: "Migration report".to_string(),
            sections: vec![
                MigrationReportSection {
                    title: "Instances created (1)".into(),
                    rows: vec!["Imgur [Imgur] (f81d4fae)".into()],
                    attention: false,
                },
                MigrationReportSection { title: "Routes created (1)".into(), rows: vec!["Text files -> Pastebin".into()], attention: false },
                MigrationReportSection {
                    title: "Needs attention (1)".into(),
                    rows: vec!["Hotkey #3: unknown destination 'Nope'; routed to Other files.".into()],
                    attention: true,
                },
            ],
            empty_message: None,
        };
        assert_eq!(MigrationReportView::from_report(&report), expected);
    }
}
