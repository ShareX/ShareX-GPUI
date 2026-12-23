//! The Hash checker window (`ShareX.Tools/Tools/HashChecker/HashCheckerWindow.axaml`): the CRC-32, MD5, SHA-1,
//! SHA-256, SHA-384 or SHA-512 of a file, compared with a pasted hash or with a second file. A new window each time
//! (`ToolsIntegration.ShowHashCheckerWindow`); a file passed in is checked as soon as it opens. The hashing is
//! `sharex_tools::hash_checker`, run off the UI thread.

use crate::tool_style::{section_heading, tool_panel};
use sharex_ui::fonts::TextFont as _;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, size, App, AppContext, Context, Entity, ExternalPaths, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, Window,
};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::hash_checker::{self as hc, HashType};
use sharex_ui::controls::button_icon;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::{dialog, fields, form, hsla, Theme};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use sharex_ui::text_undo::SetText as _;

/// `HashesMatch` and `HashesDiffer`: the 2px line under the second hash.
const MATCH_COLOR: Rgba8 = Rgba8::rgb(0x36B37E);
const DIFFER_COLOR: Rgba8 = Rgba8::rgb(0xE05252);

/// `TaskHelpers.OpenHashCheck`: opens a Hash checker, which checks `file` right away when there is one. `task` is the
/// job's task settings, whose sound plays after a hash.
pub fn show(file: Option<PathBuf>, task: &sharex_core::settings::TaskSettings, cx: &mut App) {
    let general = task.general();
    // Width 700 (also the minimum), the height of its content, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(700.0), px(420.0)), cx);
    let title = SharedString::from(tr(t::HashCheckerWindow_ShareX_Hash_Checker));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(700.0), px(200.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        let view = cx.new(|cx| HashCheckerWindow::new(file, general, window, cx));
        // `StartAutomaticallyAsync`.
        view.update(cx, |v, cx| v.check(window, cx));
        view
    });
    sharex_ui::open_detached(opened, "hash checker", cx);
}

/// `CanCheck` without the working state: the first file exists, and the second too when comparing two files.
pub fn can_check(first: &str, second: &str, compare: bool) -> bool {
    Path::new(first.trim()).is_file() && (!compare || Path::new(second.trim()).is_file())
}

/// `ResultLabel` and `TargetLabel`.
pub fn labels(compare: bool) -> (&'static str, &'static str) {
    if compare {
        (tr(t::HashCheckerViewModel_First_file_hash), tr(t::HashCheckerViewModel_Second_file_hash))
    } else {
        (tr(t::HashCheckerViewModel_Result), tr(t::HashCheckerViewModel_Target_hash))
    }
}

/// What the hashing thread reports.
enum Report {
    Progress(f64),
    /// The hash of the first (0) or second (1) file.
    Hash(usize, String),
    /// Stopped: `Progress = 0` unless a hash just came back empty.
    Ended { reset_progress: bool },
    /// A file that couldn't be read, with the error to show.
    Failed(String),
    Finished,
}

pub struct HashCheckerWindow {
    first: Entity<InputState>,
    second: Entity<InputState>,
    result: Entity<InputState>,
    target: Entity<InputState>,
    compare: bool,
    algorithm: HashType,
    combo_open: bool,
    working: bool,
    progress: f64,
    stop: Arc<AtomicBool>,
    /// The job's general settings, for the sound after a hash.
    general: sharex_core::settings::task::TaskSettingsGeneral,
    _run: Option<Task<()>>,
    focus: FocusHandle,
    /// The Results card's rows, for the gaps Avalonia's `Grid RowSpacing="10"` leaves between them at 125% and 150%.
    result_rows: sharex_ui::layout_round::Measured,
    _subscriptions: Vec<Subscription>,
}

impl HashCheckerWindow {
    fn new(file: Option<PathBuf>, general: sharex_core::settings::task::TaskSettingsGeneral, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let first_text = file.map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let first = cx.new(|cx| InputState::new(window, cx).default_value(first_text));
        let second = cx.new(|cx| InputState::new(window, cx));
        let result = cx.new(|cx| InputState::new(window, cx));
        let target = cx.new(|cx| InputState::new(window, cx));
        // The Check button and the match line follow what is typed.
        let redraw = |_: &mut Self, _: &Entity<InputState>, e: &InputEvent, _: &mut Window, cx: &mut Context<Self>| {
            if let InputEvent::Change = e {
                cx.notify();
            }
        };
        let subscriptions = vec![
            cx.subscribe_in(&first, window, redraw),
            cx.subscribe_in(&second, window, redraw),
            cx.subscribe_in(&target, window, redraw),
        ];
        Self {
            first,
            second,
            result,
            target,
            compare: false,
            algorithm: HashType::default(),
            combo_open: false,
            working: false,
            progress: 0.0,
            stop: Arc::new(AtomicBool::new(false)),
            general,
            _run: None,
            focus: sharex_ui::focus::initial_focus(window, cx),
            result_rows: Default::default(),
            _subscriptions: subscriptions,
        }
    }

    fn text(state: &Entity<InputState>, cx: &App) -> String {
        state.read(cx).value().to_string()
    }

    fn set_text(state: &Entity<InputState>, text: String, window: &mut Window, cx: &mut Context<Self>) {
        state.set_text(text, window, cx);
    }

    fn can_check(&self, cx: &App) -> bool {
        !self.working && can_check(&Self::text(&self.first, cx), &Self::text(&self.second, cx), self.compare)
    }

    /// `CheckAsync`: hashes the first file, then the second one when comparing, on a background thread.
    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_check(cx) {
            return;
        }
        self.working = true;
        self.combo_open = false;
        self.progress = 0.0;
        Self::set_text(&self.result, String::new(), window, cx);
        let mut files = vec![PathBuf::from(Self::text(&self.first, cx).trim())];
        if self.compare {
            Self::set_text(&self.target, String::new(), window, cx);
            files.push(PathBuf::from(Self::text(&self.second, cx).trim()));
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        let algorithm = self.algorithm;
        let (sender, receiver) = async_channel::unbounded::<Report>();
        let work = sharex_ui::large_stack::spawn("hash-checker", move || {
            for (index, file) in files.iter().enumerate() {
                let progress_sender = sender.clone();
                let mut progress = move |p: f64| {
                    let _ = progress_sender.try_send(Report::Progress(p));
                };
                let cancelled = || stop.load(Ordering::Relaxed);
                match hc::hash_file(file, algorithm, &mut progress, &cancelled) {
                    Ok(Some(hash)) if !hash.is_empty() => {
                        let _ = sender.try_send(Report::Hash(index, hash));
                    }
                    Ok(Some(_)) => return drop(sender.try_send(Report::Ended { reset_progress: false })),
                    Ok(None) => return drop(sender.try_send(Report::Ended { reset_progress: true })),
                    Err(e) => {
                        log::warn!("hashing {} failed: {e:#}", file.display());
                        return drop(sender.try_send(Report::Failed(format!("{}\n{e:#}", file.display()))));
                    }
                }
            }
            let _ = sender.try_send(Report::Finished);
        });
        self._run = Some(cx.spawn_in(window, async move |this, cx| {
            while let Ok(report) = receiver.recv().await {
                if this.update_in(cx, |this, window, cx| this.report(report, window, cx)).is_err() {
                    break;
                }
            }
            if let Err(e) = work.await {
                log::error!("{e}");
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if this.working {
                    this.report(Report::Ended { reset_progress: true }, window, cx);
                }
            });
        }));
        cx.notify();
    }

    fn report(&mut self, report: Report, window: &mut Window, cx: &mut Context<Self>) {
        match report {
            Report::Progress(p) => self.progress = p.clamp(0.0, 100.0),
            Report::Hash(0, hash) => {
                Self::set_text(&self.result, hc::display_hash(&hash), window, cx);
                // The second file starts from an empty bar.
                if self.compare {
                    self.progress = 0.0;
                }
            }
            Report::Hash(_, hash) => Self::set_text(&self.target, hc::display_hash(&hash), window, cx),
            Report::Ended { reset_progress } => {
                if reset_progress {
                    self.progress = 0.0;
                }
                self.working = false;
            }
            Report::Failed(error) => {
                self.progress = 0.0;
                self.working = false;
                crate::message_box::show(crate::message_box::MessageBox::error(error), Some(&mut *window), |_, _, _| {}, cx);
            }
            Report::Finished => {
                self.progress = 100.0;
                self.working = false;
                // A hash that completed (`_playNotificationSound`), with the job's task settings.
                crate::sound::play_general(sharex_core::NotificationSound::ActionCompleted, &self.general);
            }
        }
        cx.notify();
    }

    /// `StopCommand`: the hash stops at the next chunk.
    fn stop(&mut self) {
        if self.working {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    /// `BrowseFirstFileAsync` and `BrowseSecondFileAsync`.
    fn browse(&mut self, second: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(
            sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::every_file_types()).start_folder_opt(sharex_ui::open_dialog::folder_of(Self::text(if second { &self.second } else { &self.first }, cx))).title(tr(if second { t::HashCheckerViewModel_Select_second_file_dialog } else { t::HashCheckerViewModel_Select_file_dialog })),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let path = receiver.await.ok().and_then(|r| r.ok()).flatten().and_then(|paths| paths.into_iter().next());
            if let Some(path) = path {
                let _ = this.update_in(cx, |this, window, cx| {
                    let state = if second { this.second.clone() } else { this.first.clone() };
                    Self::set_text(&state, path.to_string_lossy().into_owned(), window, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// `SetDroppedFile`: the first dropped file, while idle.
    fn drop_file(&mut self, paths: &ExternalPaths, second: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        if let Some(file) = paths.paths().iter().find(|p| p.is_file()) {
            let state = if second { self.second.clone() } else { self.first.clone() };
            Self::set_text(&state, file.to_string_lossy().into_owned(), window, cx);
            cx.notify();
        }
    }

    /// A `100,*,Auto` file row: the label, the path box with its placeholder, and Browse (MinWidth 88).
    fn file_row(&self, second: bool, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let (label, placeholder, state) = if second {
            (tr(t::HashCheckerWindow_Second_file), tr(t::HashCheckerWindow_Choose_a_second_file_or_drop_it_here), &self.second)
        } else {
            (tr(t::HashCheckerWindow_File), tr(t::HashCheckerWindow_Choose_a_file_or_drop_it_here), &self.first)
        };
        let idle = !self.working;
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(row_label(label, p))
            .child(text_box(state, label, placeholder, idle, false, false, p, cx))
            .child(
                sharex_ui::a11y::name(dialog::button_for(if second { "browse-second" } else { "browse-first" }, sharex_ui::controls::ButtonContent::Text, idle, p), tr(t::HashCheckerWindow_Browse))
                    .min_w(px(88.0))
                    .child(tr(t::HashCheckerWindow_Browse))
                    .when(idle, |d| d.on_click(cx.listener(move |this, _, window, cx| this.browse(second, window, cx)))),
            )
    }

    fn algorithm_combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let names: Vec<SharedString> = HashType::ALL.iter().map(|h| SharedString::from(h.display_name())).collect();
        let selected = HashType::ALL.iter().position(|h| *h == self.algorithm).unwrap_or(0);
        let idle = !self.working;
        let select = fields::by_value(cx, |this: &mut Self, index: usize, _, cx| {
            this.combo_open = false;
            if let Some(h) = HashType::ALL.get(index) {
                this.algorithm = *h;
            }
            cx.notify();
        });
        let select = std::rc::Rc::new(select);
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.combo_open = open;
            cx.notify();
        });
        let nav = combo::state("hash-type", window, cx);
        let keys = ComboKeys::new(self.combo_open, names.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        })
        .enabled(idle);
        // In its 180px column the `ComboBox` keeps its content's width, the selected item in SemiBold.
        // Named after the `Hash type` label in front of it (D034).
        let trigger = sharex_ui::a11y::name(fields::combo("hash-type", names.get(selected).cloned(), "", idle, p), tr(t::HashCheckerWindow_Hash_type)).font_weight(FontWeight::SEMIBOLD).when(idle, |d| {
            d.on_click(cx.listener(|this, e, _, cx| {
                if sharex_ui::dismiss::just_closed("hash-type", e) {
                    return;
                }
                this.combo_open = !this.combo_open;
                cx.notify();
            }))
        });
        let mut el = div().relative().w(px(180.0)).flex_none().flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx));
        if self.combo_open {
            let list = form::combo_list("hash-type-list", names, selected, 180.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }
}

/// `TextBlock.row-label` in the 100px label column.
fn row_label(text: &'static str, p: &Palette) -> gpui::Div {
    div().w(px(100.0)).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text)
}

/// A `TextBox` with its placeholder, named `name` (the label in front of it, D034). `hash` boxes are
/// `TextBox.hash-value`: Consolas, which the input centres 2px lower than Avalonia does (measured against the
/// reference), so it is drawn 2px higher.
#[allow(clippy::too_many_arguments)]
fn text_box(state: &Entity<InputState>, name: &'static str, placeholder: &'static str, enabled: bool, readonly: bool, hash: bool, p: &Palette, cx: &App) -> gpui::Div {
    let mut frame = fields::text_box(p).flex_1().min_w_0().relative().child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(state, cx), enabled, p));
    if !enabled {
        frame = frame.bg(hsla(p.control_background_disabled));
    }
    sharex_ui::focus::skip_input(state, !enabled, cx);
    let input = div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0(), name).disabled(!enabled).readonly(readonly), state));
    frame
        .child(if hash { input.text_font(crate::main_window::monospace_font()).relative().top(px(-2.0)) } else { input })
        .children(fields::watermark(state, placeholder, 8.0, cx))
}

impl Drop for HashCheckerWindow {
    /// `Closed += Dispose`: closing the window cancels a hash that is still running, which otherwise reads both files
    /// to the end on its own thread.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Render for HashCheckerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let idle = !self.working;
        let can_check = self.can_check(cx);
        let (result_label, target_label) = labels(self.compare);
        let result_hash = Self::text(&self.result, cx);
        let target_hash = Self::text(&self.target, cx);
        let line = if hc::hashes_match(&result_hash, &target_hash) {
            Some(MATCH_COLOR)
        } else if hc::hashes_differ(&result_hash, &target_hash) {
            Some(DIFFER_COLOR)
        } else {
            None
        };

        let files = tool_panel(&p)
            .flex()
            .flex_col()
            .child(
                div().flex().items_center().child(div().flex_1().child(section_heading(tr(t::HashCheckerWindow_Files), &p))).child(form::check_box(
                    "compare-two-files",
                    tr(t::HashCheckerWindow_Compare_two_files),
                    self.compare,
                    idle,
                    &p,
                    {
                        let view = cx.entity().downgrade();
                        move |on, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.compare = on;
                                cx.notify();
                            });
                        }
                    },
                )
                // Its label is a `TextBlock` (normal weight) and the box has no margin here, so the row is 32 high.
                .my(px(0.0))
                .text_font(theme.font_family)
                .line_height(gpui::relative(theme.line_height))),
            )
            .child(self.file_row(false, &p, cx).mt(px(10.0)))
            .when(self.compare, |d| {
                // `SecondFileDropZone`: a file dropped here is the second file.
                d.child(
                    div()
                        .id("second-file-drop-zone")
                        .mt(px(10.0))
                        .child(self.file_row(true, &p, cx))
                        .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                            this.drop_file(paths, true, window, cx);
                            cx.stop_propagation();
                        })),
                )
            });

        let check_or_stop = if idle {
            sharex_ui::a11y::name(sharex_ui::controls::button_frame("hash-check", &p, false, !can_check), tr(t::HashCheckerWindow_Check))
                .min_h(px(40.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, can_check, &p).rest))
                .child(button_icon(i::SEARCH_CHECK, 13.0, false, can_check, &p))
                .child(tr(t::HashCheckerWindow_Check))
                .when(can_check, |d| d.on_click(cx.listener(|this, _, window, cx| this.check(window, cx))))
        } else {
            // The same element as Check, so a focused Check keeps the focus as it turns into Stop and back.
            sharex_ui::a11y::name(sharex_ui::controls::button_frame("hash-check", &p, false, false), tr(t::HashCheckerWindow_Stop))
                .min_h(px(40.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(p.text))
                .child(button_icon(i::STOP, 13.0, false, true, &p))
                .child(tr(t::HashCheckerWindow_Stop))
                .on_click(cx.listener(|this, _, _, _| this.stop()))
        };
        let progress = (self.progress / 100.0) as f32;
        let check_row = tool_panel(&p)
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(row_label(tr(t::HashCheckerWindow_Hash_type), &p))
            .child(self.algorithm_combo(&p, window, cx))
            .child(
                // `ProgressBar Height="6"` while hashing.
                div().flex_1().min_w_0().when(self.working, |d| {
                    d.child(
                        div()
                            .h(px(6.0))
                            .rounded(px(3.0))
                            .bg(hsla(if p.is_dark() { Rgba8::argb(0x33FFFFFF) } else { Rgba8::argb(0x33000000) }))
                            .overflow_hidden()
                            .child(div().h_full().w(gpui::relative(progress)).rounded(px(3.0)).bg(sharex_ui::accent_gradient(&p))),
                    )
                }),
            )
            .child(check_or_stop);

        // `Grid RowDefinitions="Auto,Auto,Auto" RowSpacing="10"`: at 125% the heading's 25 device pixels and the 12.5
        // pixel spacing put the first row on a half pixel, which Avalonia rounds to even, a pixel lower than GPUI's
        // flex gap puts it (#1123: the window was 467 high where the reference is 468).
        let rows = vec![
            section_heading(tr(t::HashCheckerWindow_Results), &p).into_any_element(),
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(row_label(result_label, &p))
                .child(text_box(&self.result, result_label, tr(t::HashCheckerWindow_Calculated_hash_will_appear_here), true, true, true, &p, cx))
                .into_any_element(),
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(row_label(target_label, &p))
                .child(
                    text_box(&self.target, target_label, tr(t::HashCheckerWindow_Paste_a_hash_to_compare), true, self.compare, true, &p, cx)
                        // The match line: 2px at the bottom, 1px in from the sides and the border.
                        .when_some(line, |d, color| d.child(div().absolute().left(px(1.0)).right(px(1.0)).bottom(px(1.0)).h(px(2.0)).bg(hsla(color)))),
                )
                .into_any_element(),
        ];
        let results = tool_panel(&p).flex().flex_col().children(self.result_rows.column(rows, 10.0, false, window.scale_factor()));

        div()
            .id("hash-checker")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            // `DragDrop.AllowDrop`: a file dropped on the window is the first file.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.drop_file(paths, false, window, cx)))
            .child(
                div()
                    .relative()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(files)
                    .child(check_row)
                    .child(results)
                    .child(dialog::size_to_content()),
            )
            .children(crate::message_box::owner_blocker(window.window_handle(), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_needs_existing_files() {
        let dir = sharex_test_support::temp_dir("hash-window");
        let file = dir.join("a.bin");
        std::fs::write(&file, b"abc").unwrap();
        let file = file.to_string_lossy().into_owned();
        let missing = dir.join("missing.bin").to_string_lossy().into_owned();
        let folder = dir.to_string_lossy().into_owned();

        assert!(can_check(&file, "", false));
        assert!(can_check(&format!("  {file} "), "", false));
        assert!(!can_check(&missing, "", false));
        assert!(!can_check(&folder, "", false));
        assert!(!can_check("", "", false));
        assert!(!can_check(&file, &missing, true));
        assert!(can_check(&file, &file, true));
    }

    #[test]
    fn labels_follow_compare_two_files() {
        assert_eq!(labels(false), (tr(t::HashCheckerViewModel_Result), tr(t::HashCheckerViewModel_Target_hash)));
        assert_eq!(labels(true), (tr(t::HashCheckerViewModel_First_file_hash), tr(t::HashCheckerViewModel_Second_file_hash)));
    }
}
