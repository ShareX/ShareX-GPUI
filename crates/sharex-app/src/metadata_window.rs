//! The Metadata window (`ShareX.Tools/Tools/Metadata/MetadataWindow.axaml` and `MetadataViewModel`): the file with
//! Open..., Copy all and Strip metadata... above the metadata, grouped into cards and filtered by the search box, and
//! the confirmation that strips the file. Reading and stripping are `sharex_tools::metadata`, run off the UI thread.

use crate::tool_style::{path_text, section_heading, tool_panel};
use sharex_core::files::file_name;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use gpui::component::input::{InputEvent, InputState};
use gpui::component::progress::Progress;
use gpui::{
    div, prelude::FluentBuilder, px, relative, size, App, AppContext, ClickEvent, ClipboardItem, Context, Entity,
    ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_icons::app as i;
use sharex_l10n::{tools as s, tr};
use sharex_theme::Palette;
use sharex_tools::metadata::{self, MetadataError, MetadataValue};
use sharex_ui::controls::button_frame;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::size_to_content::text_block_line;
use sharex_ui::{fields, hsla, icon, Theme};
use std::path::{Path, PathBuf};
use sharex_ui::text_undo::SetText as _;

/// `ToolsIntegration.ShowMetadataWindow(filePath)`: opens a new window on `file`, or asks for one.
pub fn show(file: Option<PathBuf>, cx: &mut App) {
    // Width 900, Height 650, MinWidth 700, MinHeight 500, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(900.0), px(650.0)), cx);
    let state = MetadataState::new(file);
    let title = SharedString::from(state.window_title());
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(700.0), px(500.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| MetadataWindow::new(state, window, cx))
    });
    sharex_ui::open_detached(opened, "Metadata window", cx);
}

/// `MetadataEntry`: a value with the first `http://` or `https://` link in it, which the window shows as a link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetadataEntry {
    pub value: MetadataValue,
    pub url: Option<String>,
}

impl MetadataEntry {
    fn new(value: MetadataValue) -> Self {
        let url = find_url(&value.value).map(str::to_string);
        Self { value, url }
    }
}

impl AsRef<MetadataValue> for MetadataEntry {
    fn as_ref(&self) -> &MetadataValue {
        &self.value
    }
}

/// `MetadataGroup`: a group's name (its first spelling) and its entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetadataGroup {
    pub name: String,
    pub entries: Vec<MetadataEntry>,
}

/// `UrlRegex`: `https?://[^\s]+`, ignoring case.
pub fn find_url(text: &str) -> Option<&str> {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while from < text.len() {
        let start = from + [lower[from..].find("http://"), lower[from..].find("https://")].into_iter().flatten().min()?;
        let rest = &text[start..];
        let scheme = if lower[start..].starts_with("https://") { 8 } else { 7 };
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        // `[^\s]+` needs at least one character after the scheme; a bare scheme is not a match.
        if end > scheme {
            return Some(&rest[..end]);
        }
        from = start + scheme;
    }
    None
}

/// What the empty area says (`EmptyMessage`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmptyMessage {
    OpenOrDrop,
    Reading,
    NoSearchMatches,
    NoMetadata,
    UnableRead(String),
    UnableStrip(String),
}

impl EmptyMessage {
    pub fn text(&self) -> String {
        match self {
            EmptyMessage::OpenOrDrop => tr(s::MetadataViewModel_Open_or_drop).into(),
            EmptyMessage::Reading => tr(s::MetadataViewModel_Reading_metadata).into(),
            EmptyMessage::NoSearchMatches => tr(s::MetadataViewModel_No_search_matches).into(),
            EmptyMessage::NoMetadata => tr(s::MetadataViewModel_No_metadata).into(),
            EmptyMessage::UnableRead(e) => tr(s::MetadataViewModel_Unable_read).replace("{0}", e),
            EmptyMessage::UnableStrip(e) => tr(s::MetadataViewModel_Unable_strip).replace("{0}", e),
        }
    }
}

/// The text of a failure, as legacy's `ex.Message`: a file that is gone gets its localized message.
pub fn error_text(e: &MetadataError) -> String {
    match e {
        MetadataError::FileNotFound => tr(s::MetadataService_Selected_file_not_found).into(),
        MetadataError::Other(m) => m.clone(),
    }
}

/// `MetadataViewModel` without the window: the file, the entries read from it, the search, and what can be done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetadataState {
    /// The file as the picker, the drop or the hotkey gave it (text only for display, so a name that is not Unicode
    /// still opens the same file).
    pub file_path: PathBuf,
    pub entries: Vec<MetadataEntry>,
    /// `Groups`: the entries matching the search, as `ApplyFilter` last grouped them.
    pub groups: Vec<MetadataGroup>,
    pub search: String,
    pub busy: bool,
    pub confirming_strip: bool,
    pub empty_message: EmptyMessage,
    /// `MetadataService.CanStripMetadata(FilePath)`, worked out when the file is read (it opens the file).
    pub strippable: bool,
}

impl MetadataState {
    pub fn new(file: Option<PathBuf>) -> Self {
        Self {
            file_path: file.unwrap_or_default(),
            entries: Vec::new(),
            groups: Vec::new(),
            search: String::new(),
            busy: false,
            confirming_strip: false,
            empty_message: EmptyMessage::OpenOrDrop,
            strippable: false,
        }
    }

    fn file_exists(&self) -> bool {
        !self.file_path.as_os_str().is_empty() && self.file_path.is_file()
    }

    /// `FileName`.
    pub fn file_name(&self) -> String {
        if self.file_exists() {
            file_name(&self.file_path)
        } else {
            tr(s::MetadataViewModel_No_file_selected).into()
        }
    }

    /// `FileDescription`.
    pub fn file_description(&self) -> String {
        if self.file_exists() { self.file_path.to_string_lossy().into_owned() } else { tr(s::MetadataViewModel_Open_or_drop_supported).into() }
    }

    /// `WindowTitle`.
    pub fn window_title(&self) -> String {
        if self.file_exists() {
            tr(s::MetadataViewModel_Window_title_file).replace("{0}", &self.file_name())
        } else {
            tr(s::MetadataViewModel_Window_title).into()
        }
    }

    /// `MetadataCountText`: "1 tag", or "{0:N0} tags".
    pub fn count_text(&self) -> String {
        tag_count_text(self.entries.len())
    }

    /// `CanOpen`.
    pub fn can_open(&self) -> bool {
        !self.busy
    }

    /// `CanCopy` (also whether the search box is enabled).
    pub fn can_copy(&self) -> bool {
        !self.busy && !self.entries.is_empty()
    }

    /// `CanStrip`.
    pub fn can_strip(&self) -> bool {
        !self.busy && self.strippable && self.file_exists()
    }

    /// `ApplyFilter`: the entries whose group, tag or value holds the trimmed search, ignoring case, grouped by group
    /// name ignoring case.
    pub fn apply_filter(&mut self) {
        let matching = metadata::filter(&self.entries, &self.search);
        self.groups = metadata::group(matching)
            .into_iter()
            .map(|(name, entries)| MetadataGroup { name, entries: entries.into_iter().cloned().collect() })
            .collect();
    }

    /// `SearchText` changed.
    pub fn set_search(&mut self, search: String) {
        self.search = search;
        self.apply_filter();
    }

    /// `BuildMetadataText` over every entry (the search does not narrow what is copied).
    pub fn copy_text(&self) -> String {
        metadata::build_text(&self.entries)
    }

    /// The start of `LoadMetadataAsync`.
    pub fn begin_load(&mut self) {
        self.busy = true;
        self.confirming_strip = false;
        self.empty_message = EmptyMessage::Reading;
        self.entries.clear();
        self.groups.clear();
    }

    /// The end of `LoadMetadataAsync`, with what was read and whether the file can be stripped.
    pub fn finish_load(&mut self, result: Result<Vec<MetadataValue>, MetadataError>, strippable: bool) {
        match result {
            Ok(values) => {
                self.entries = values.into_iter().map(MetadataEntry::new).collect();
                self.empty_message = if self.entries.is_empty() { EmptyMessage::NoMetadata } else { EmptyMessage::NoSearchMatches };
                self.apply_filter();
            }
            Err(e) => {
                log::warn!("failed to read file metadata: {e}");
                self.empty_message = EmptyMessage::UnableRead(error_text(&e));
            }
        }
        self.strippable = strippable;
        self.busy = false;
    }

    /// `OpenFileAsync`: a file that exists becomes the file, and the search is cleared. Returns whether to read it.
    pub fn open_file(&mut self, file: &Path) -> bool {
        if self.busy || !file.is_file() {
            return false;
        }
        self.file_path = file.to_path_buf();
        self.search.clear();
        true
    }

    /// `RequestStrip`.
    pub fn request_strip(&mut self) {
        if self.can_strip() {
            self.confirming_strip = true;
        }
    }

    /// The start of `ConfirmStripAsync`; false when the file cannot be stripped.
    pub fn begin_strip(&mut self) -> bool {
        if !self.can_strip() {
            return false;
        }
        self.confirming_strip = false;
        self.busy = true;
        true
    }

    /// The end of `ConfirmStripAsync`. Returns whether to read the file again: after a strip that worked. A failure
    /// only changes the message, which shows when there are no groups.
    pub fn finish_strip(&mut self, result: Result<(), MetadataError>) -> bool {
        self.busy = false;
        match result {
            Ok(()) => true,
            Err(e) => {
                log::warn!("failed to strip file metadata: {e}");
                self.empty_message = EmptyMessage::UnableStrip(error_text(&e));
                false
            }
        }
    }
}

pub struct MetadataWindow {
    state: MetadataState,
    search_input: Entity<InputState>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    started: bool,
    _subscriptions: Vec<Subscription>,
}

impl MetadataWindow {
    fn new(state: MetadataState, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![cx.subscribe_in(&search_input, window, |this: &mut Self, input, e: &InputEvent, _, cx| {
            if let InputEvent::Change = e {
                this.state.set_search(input.read(cx).value().to_string());
                cx.notify();
            }
        })];
        Self { state, search_input, scroll: ScrollHandle::new(), focus: cx.focus_handle(), started: false, _subscriptions: subscriptions }
    }

    /// `StartAsync` (on `Opened`): read the file given, or ask for one.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.started = true;
        if self.state.file_exists() {
            self.load(window, cx);
        } else {
            self.browse(window, cx);
        }
    }

    /// `BrowseAsync`: a file picker (`MetadataWindow_Open_file_dialog`).
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.can_open() {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().start_folder_opt(sharex_ui::open_dialog::folder_of(&self.state.file_path)).title(tr(s::MetadataWindow_Open_file_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(file) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| this.open_file(&file, window, cx));
            }
        })
        .detach();
    }

    /// `OpenFileAsync`.
    fn open_file(&mut self, file: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.open_file(file) {
            // `SearchText = string.Empty`: `set_value` sends no Change, so the state was cleared first.
            self.search_input.set_text("", window, cx);
            self.load(window, cx);
        }
    }

    /// `LoadMetadataAsync`, off the UI thread.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.begin_load();
        window.set_window_title(&self.state.window_title());
        cx.notify();
        let path = self.state.file_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (result, strippable) = sharex_ui::large_stack::spawn("metadata-read", move || (metadata::read(&path), metadata::can_strip(&path)))
                .await
                .unwrap_or_else(|e| (Err(metadata::MetadataError::from(std::io::Error::from(e))), false));
            let _ = this.update_in(cx, |this, window, cx| {
                this.state.finish_load(result, strippable);
                window.set_window_title(&this.state.window_title());
                cx.notify();
            });
        })
        .detach();
    }

    /// `CopyAllAsync`.
    fn copy_all(&mut self, cx: &mut Context<Self>) {
        if self.state.can_copy() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.state.copy_text()));
        }
    }

    /// `ConfirmStripAsync`: strips off the UI thread, then reads the file again.
    fn confirm_strip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.begin_strip() {
            return;
        }
        cx.notify();
        let path = self.state.file_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = sharex_ui::large_stack::spawn("metadata-strip", move || {
                // After any hotkey or command line strip of the same file (#586).
                let _lock = crate::jobs::StripLock::acquire(&path);
                metadata::strip(&path)
            })
            .await
            .map_err(|e| metadata::MetadataError::from(std::io::Error::from(e)))
            .and_then(|r| r);
            let _ = this.update_in(cx, |this, window, cx| {
                if this.state.finish_strip(result) {
                    // A strip that worked (`StripMetadataAsync`, then the ActionCompleted sound).
                    crate::sound::play_default(sharex_core::NotificationSound::ActionCompleted, cx);
                    this.load(window, cx);
                } else if !this.state.groups.is_empty() {
                    // The message of the empty area is covered by the metadata still listed.
                    let error = crate::message_box::MessageBox::error(this.state.empty_message.text());
                    crate::message_box::show(error, Some(&mut *window), |_, _, _| {}, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The first row: the file icon, the name and path, and the three buttons; the busy bar under them.
    fn file_panel(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (can_open, can_copy, can_strip) = (self.state.can_open(), self.state.can_copy(), self.state.can_strip());
        tool_panel(p)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                // `ColumnDefinitions="Auto,*,Auto,Auto,Auto"`, `ColumnSpacing="10"`.
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon(i::FILE_SEARCH, 28.0, p.text_secondary))
                    .child({
                        // `StackPanel Spacing="2"`: each line rounded up and the path's origin from the unrounded sum,
                        // as Avalonia does (#1436): the path starts 64 device pixels down at 125%, where a flex gap of
                        // 2.5 after GPUI's line put it at 63.
                        let (scale, lh) = (sharex_ui::border::scale(), Theme::get(cx).line_height);
                        let (heading, path) = (text_block_line(15.0, lh), text_block_line(13.0, lh));
                        let (gaps, height) = sharex_ui::layout_round::stack(&[heading, path], 2.0, scale);
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h(px(height))
                            .flex()
                            .flex_col()
                            .child(section_heading(self.state.file_name(), p).line_height(px(heading)).overflow_hidden().whitespace_nowrap().text_ellipsis())
                            .child(path_text(self.state.file_description(), p).mt(px(gaps[0])).line_height(px(path)))
                    })
                    .child(
                        icon_button("meta-open", i::FOLDER_OPEN, tr(s::MetadataWindow_Open), can_open, p, cx)
                            .when(can_open, |d| d.on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.browse(window, cx)))),
                    )
                    .child(
                        icon_button("meta-copy", i::COPY, tr(s::MetadataWindow_Copy_all), can_copy, p, cx)
                            .when(can_copy, |d| d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.copy_all(cx)))),
                    )
                    .child(icon_button("meta-strip", i::ERASER, tr(s::MetadataWindow_Strip_metadata), can_strip, p, cx).when(can_strip, |d| {
                        d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.state.request_strip();
                            cx.notify();
                        }))
                    })),
            )
            // `ProgressBar Height="5" IsIndeterminate="True" IsVisible="{Binding IsBusy}"`. Its row keeps the grid's 8px
            // `RowSpacing` when the bar is hidden, so an empty row stands in for it.
            .child(if self.state.busy {
                Progress::new("meta-busy").loading(true).color(hsla(p.accent_text)).h(px(5.0)).into_any_element()
            } else {
                div().into_any_element()
            })
    }

    /// The metadata panel: the heading with the count and the search box, then the groups or the empty state.
    fn metadata_panel(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = &self.state.groups;
        let search_enabled = self.state.can_copy();
        sharex_ui::focus::skip_input(&self.search_input, !search_enabled, cx);
        let header = div()
            .m(px(12.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(section_heading(tr(s::MetadataWindow_Metadata).to_string(), p))
                    .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(self.state.count_text())),
            )
            .child(
                // The search `TextBox` (260 wide) with the search icon drawn over its right end. The icon's `Auto` column
                // collapses to nothing but keeps its 10px `ColumnSpacing`, so the box ends 10px before the panel's margin.
                fields::text_box(p)
                    .w(px(260.0))
                    .mr(px(10.0))
                    .flex_none()
                    .relative()
                    .when(!search_enabled, |d| d.bg(hsla(p.control_background_disabled)))
                    .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(&self.search_input, cx), search_enabled, p))
                    .child(div().flex_1().min_w_0().mr(px(26.0)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&self.search_input), tr(s::MetadataWindow_Search_metadata)).disabled(!search_enabled), &self.search_input)))
                    .children(fields::watermark(&self.search_input, tr(s::MetadataWindow_Search_metadata), 8.0, cx))
                    .child(div().absolute().right(px(7.0)).top_0().bottom_0().flex().items_center().child(icon(i::SEARCH, 14.0, p.text_secondary))),
            );

        let body = if groups.is_empty() {
            // `StackPanel Spacing="10" MaxWidth="420"`, centered.
            div().size_full().flex().items_center().justify_center().child(
                div()
                    .max_w(px(420.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon(i::TAG, 48.0, p.text_secondary))
                    .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).text_center().child(sharex_ui::line_text::wrapping(self.state.empty_message.text()))),
            )
        } else {
            let mut list = div().mr(px(10.0)).flex().flex_col().gap(px(7.0));
            for (gi, g) in groups.iter().enumerate() {
                list = list.child(group_card(gi, g, p, window, cx));
            }
            div()
                .size_full()
                .relative()
                .child(div().id("meta-groups").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(list).vertical_scroll_bar(&self.scroll, cx))
        };

        tool_panel(p).p_0().flex_1().min_h_0().flex().flex_col().overflow_hidden().child(header).child(div().flex_1().min_h_0().mx(px(12.0)).mb(px(12.0)).child(body))
    }

    /// The confirmation over the window (`IsConfirmingStrip`).
    fn confirm_overlay(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::focus::modal_scope(div().id("meta-confirm"))
            .absolute()
            .inset_0()
            .occlude()
            .bg(hsla(p.overlay_modal))
            .flex()
            .items_center()
            .justify_center()
            .child(
                tool_panel(p)
                    .w(px(470.0))
                    .p(px(18.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(icon(i::WARNING, 24.0, p.task_cancel_border))
                            .child(section_heading(tr(s::MetadataWindow_Strip_all_metadata).to_string(), p)),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .child(sharex_ui::line_text::wrapping(tr(s::MetadataWindow_This_permanently_removes_all_non_essential_metadata_from_the_selected_file_This_action_cannot_be_undone))),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                icon_button("meta-confirm-strip", i::ERASER, tr(s::MetadataWindow_Strip_metadata_2), true, p, cx)
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.confirm_strip(window, cx))),
                            )
                            .child(fields::text_button("meta-confirm-cancel", tr(s::MetadataWindow_Cancel), true, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.state.confirming_strip = false;
                                cx.notify();
                            }))),
                    ),
            )
    }
}

/// A group's card: the name and its tag count on the control background, then a row per entry.
fn group_card(index: usize, group: &MetadataGroup, p: &Palette, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let entries = &group.entries;
    let header = div()
        .bg(hsla(p.control_background))
        .px(px(10.0))
        .py(px(7.0))
        .flex()
        .items_center()
        .child(section_heading(group.name.clone(), p).flex_1().min_w_0())
        // `StringFormat={}{0} tags` in C#, translated here, and "1 tag" for one.
        .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tag_count_text(entries.len())));
    let mut card = div().flex().flex_col().scaled_border(1.0).border_color(hsla(p.border)).rounded(px(4.0)).overflow_hidden().child(header);
    for (ei, e) in entries.iter().enumerate() {
        card = card.child(entry_row(index, ei, e, p, window, cx));
    }
    card
}

/// An entry: the tag in a 190px column, then the value, a `SelectableTextBlock` that can be selected and copied, its
/// wrapped lines the font's unrounded line height apart as in the reference (#1086). A value with a link is drawn as one and opens it on a plain click (D041: the C# window's `OnUrlPointerPressed` never
/// runs, as the `SelectableTextBlock` handles the press first).
fn entry_row(group: usize, index: usize, e: &MetadataEntry, p: &Palette, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let id = format!("meta-value-{group}-{index}");
    let value = match &e.url {
        Some(url) => {
            let url = url.clone();
            sharex_ui::selectable_text::selectable_link(id, e.value.value.clone(), move |_, _| sharex_core::shell::open_url(&url), window, cx)
                .text_color(hsla(p.accent_text))
                .underline()
                .cursor_pointer()
        }
        None => sharex_ui::selectable_text::selectable_text_exact_lines(id, e.value.value.clone(), window, cx).text_color(hsla(p.text)),
    };
    let value = value.flex_1().min_w_0().font_weight(FontWeight::NORMAL);
    // `Margin="10,2"` and the fixed `190` column round to the nearest device pixel on their own (#1436): at 125% the
    // margin is 12 and the column 238 (237.5 to even), so the value starts at 302 where GPUI's 12.5 + 237.5 lands on 301.
    let scale = window.scale_factor();
    let round = |v: f32| sharex_ui::layout_round::round(v, scale);
    div()
        .min_h(px(32.0))
        .mx(px(round(10.0)))
        .my(px(round(2.0)))
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(div().w(px(round(190.0))).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(e.value.tag.clone()))
        .child(value)
}

/// A `Button` holding an icon and a `TextBlock` (`StackPanel Spacing="8"`): the TextBlock font at the button's normal
/// weight (measured on the reference).
fn icon_button(id: &'static str, icon_key: &'static str, label: &'static str, enabled: bool, p: &Palette, cx: &App) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(button_frame(id, p, false, !enabled), label)
        .min_h(px(40.0))
        .px(px(10.0))
        .py(px(6.0))
        .flex()
        .items_center()
        .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, enabled, p).rest))
        .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(icon_key, size, false, enabled, p), sharex_ui::fields::button_text_block(label, cx)))
}

impl Render for MetadataWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        if !self.started {
            self.start(window, cx);
        }
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        div()
            .id("metadata")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .relative()
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            // `DragDrop.AllowDrop`: the first dropped file is opened, unless the window is busy.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if let Some(file) = crate::drag_drop_upload::dropped_file(paths.paths()) {
                    let file = file.to_path_buf();
                    this.open_file(&file, window, cx);
                }
            }))
            .child(div().size_full().p(px(16.0)).flex().flex_col().gap(px(12.0)).child(self.file_panel(&p, cx)).child(self.metadata_panel(&p, window, cx)))
            .when(self.state.confirming_strip, |d| d.child(self.confirm_overlay(&p, cx)))
            .children(crate::message_box::owner_blocker(window.window_handle(), cx))
    }
}

/// "1 tag", or "{0:N0} tags", in the current language.
fn tag_count_text(n: usize) -> String {
    match n {
        1 => tr(s::MetadataViewModel_One_tag).into(),
        n => tr(s::MetadataViewModel_Tag_count).replace("{0:N0}", &sharex_core::locale::number(n as i64)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(group: &str, tag: &str, value: &str) -> MetadataValue {
        MetadataValue { group: group.into(), tag: tag.into(), value: value.into() }
    }

    use crate::test_support::temp_dir;

    fn loaded(values: Vec<MetadataValue>) -> MetadataState {
        let mut state = MetadataState::new(None);
        state.begin_load();
        state.finish_load(Ok(values), false);
        state
    }

    #[test]
    fn links_are_found_like_the_url_regex() {
        assert_eq!(find_url("see https://getsharex.com/docs now"), Some("https://getsharex.com/docs"));
        assert_eq!(find_url("HTTP://EXAMPLE.COM"), Some("HTTP://EXAMPLE.COM"));
        assert_eq!(find_url("a http://a.b and https://c.d"), Some("http://a.b"));
        assert_eq!(find_url("ftp://example.com"), None);
        assert_eq!(find_url("http:/broken"), None);
        assert_eq!(find_url("http://"), None);
        assert_eq!(find_url("use http:// or https://example.com"), Some("https://example.com"));
        assert_eq!(find_url(""), None);
    }

    #[test]
    fn nothing_open_shows_the_prompt() {
        let state = MetadataState::new(None);
        assert_eq!(state.file_name(), "No file selected");
        assert_eq!(state.file_description(), "Open or drop any supported file");
        assert_eq!(state.window_title(), "ShareX - Metadata");
        assert_eq!(state.count_text(), "0 tags");
        assert_eq!(state.empty_message.text(), "Open or drop a file to inspect its metadata");
        assert!(state.can_open());
        assert!(!state.can_copy());
        assert!(!state.can_strip());
        assert!(state.groups.is_empty());
    }

    #[test]
    fn an_open_file_names_the_window_and_the_header() {
        let dir = temp_dir("open");
        let file = dir.join("photo.jpg");
        std::fs::write(&file, b"x").unwrap();
        let mut state = MetadataState::new(None);
        assert!(!state.open_file(&dir.join("missing.jpg")));
        assert!(!state.open_file(&dir), "a folder is not a file");
        state.search = "gps".into();
        assert!(state.open_file(&file));
        assert_eq!(state.search, "", "opening a file clears the search");
        assert_eq!(state.file_name(), "photo.jpg");
        assert_eq!(state.file_description(), file.to_string_lossy());
        assert_eq!(state.window_title(), "ShareX - Metadata - photo.jpg");
        state.busy = true;
        assert!(!state.open_file(&file), "nothing opens while busy");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn loading_counts_tags_and_picks_the_empty_message() {
        let mut state = MetadataState::new(None);
        state.begin_load();
        assert!(state.busy && !state.can_open() && !state.can_copy());
        assert_eq!(state.empty_message, EmptyMessage::Reading);
        assert_eq!(state.empty_message.text(), "Reading metadata...");
        state.finish_load(Ok(vec![value("File", "File Name", "a.png")]), true);
        assert!(!state.busy);
        assert_eq!(state.count_text(), "1 tag");
        assert_eq!(state.empty_message, EmptyMessage::NoSearchMatches);
        assert!(state.can_copy());

        state.begin_load();
        state.finish_load(Ok((0..1234).map(|i| value("File", &format!("T{i}"), "v")).collect()), false);
        assert_eq!(state.count_text(), format!("{} tags", sharex_core::locale::number(1234)));

        state.begin_load();
        state.finish_load(Ok(Vec::new()), false);
        assert_eq!(state.empty_message.text(), "No metadata was found in this file");

        state.begin_load();
        state.finish_load(Err(MetadataError::FileNotFound), false);
        assert_eq!(state.empty_message.text(), "Unable to read metadata\nThe selected file could not be found.");
        assert!(state.entries.is_empty());
    }

    #[test]
    fn the_search_filters_and_groups_ignore_case() {
        let mut state = loaded(vec![
            value("File", "File Name", "a.jpg"),
            value("EXIF", "Make", "Canon"),
            value("GPS", "GPS Latitude", "51 deg"),
            value("exif", "Model", "R5"),
        ]);
        let names = |state: &MetadataState| state.groups.iter().map(|g| (g.name.clone(), g.entries.len())).collect::<Vec<_>>();
        assert_eq!(names(&state), [("File".to_string(), 1), ("EXIF".to_string(), 2), ("GPS".to_string(), 1)]);
        assert_eq!(state.groups[1].entries[1].value.tag, "Model");
        state.set_search("  CANON ".into());
        assert_eq!(names(&state), [("EXIF".to_string(), 1)]);
        state.set_search("exif".into());
        assert_eq!(names(&state), [("EXIF".to_string(), 2)]);
        state.set_search("nothing".into());
        assert!(state.groups.is_empty());
        assert_eq!(state.empty_message.text(), "No metadata matches the current search");
        // Copy all copies everything, whatever the search.
        assert!(state.copy_text().contains("File Name: a.jpg"));
        assert!(state.copy_text().contains("Model: R5"));
    }

    #[test]
    fn entries_keep_their_links() {
        let state = loaded(vec![value("XMP", "Source", "from https://example.com/a b"), value("XMP", "Label", "plain")]);
        assert_eq!(state.entries[0].url.as_deref(), Some("https://example.com/a"));
        assert_eq!(state.entries[1].url, None);
    }

    #[test]
    fn stripping_asks_first_and_reads_again_after() {
        let dir = temp_dir("strip");
        let file = dir.join("a.jpg");
        std::fs::write(&file, b"x").unwrap();
        let mut state = MetadataState::new(Some(file.clone()));
        state.begin_load();
        state.finish_load(Ok(vec![value("File", "File Name", "a.jpg")]), false);
        state.request_strip();
        assert!(!state.confirming_strip, "a file that cannot be stripped is not offered");

        state.begin_load();
        state.finish_load(Ok(vec![value("File", "File Name", "a.jpg")]), true);
        assert!(state.can_strip());
        state.request_strip();
        assert!(state.confirming_strip);
        assert!(state.begin_strip());
        assert!(!state.confirming_strip && state.busy && !state.can_strip());
        assert!(state.finish_strip(Ok(())), "a strip that worked reads the file again");

        assert!(state.begin_strip());
        assert!(!state.finish_strip(Err(MetadataError::Other("locked".into()))));
        assert!(!state.busy);
        assert_eq!(state.empty_message.text(), "Unable to strip metadata\nlocked");

        std::fs::remove_file(&file).unwrap();
        assert!(!state.can_strip(), "a file that is gone cannot be stripped");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
