//! The Destination settings window, as the C# app has it
//! (`legacy/ShareX.UploadersLib/Presentation/DestinationSettings/DestinationSettingsWindow.axaml`): the uploaders in a
//! list on the left, grouped as image, text, file uploaders and URL shorteners, and the selected uploader's settings.
//!
//! The window edits `AppState::uploaders` (`UploadersConfig`) as it is typed into, and saves `UploadersConfig.json` when
//! it closes (`TaskHelpers.OpenUploadersConfigWindow`). It never reads or writes destination instances or routes; their
//! screens (R008) are in `destination_routes`, built only with the `routes-ui` feature.
//!
//! The pages come from [`crate::destination_pages`] and the account cards from [`crate::destination_accounts`]; this
//! file turns them into the rows of a settings window ([`sharex_ui::settings`]).

#[path = "destination_providers.rs"]
mod providers;

use sharex_ui::border::ScaledBorder;
use crate::destination_accounts::{self as accounts, Pending};
use crate::destination_pages::{self as pages, Accounts, Editor, Kind, Section, Step};
use crate::state::AppState;
use gpui::{
    App, AppContext, Entity, FontWeight, Global, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WindowHandle, div, prelude::FluentBuilder, px,
};
use serde_json::Value;
use sharex_l10n::{tr, uploaders as s};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::settings::{Card, Page, Row, SettingsView};
use sharex_ui::{Theme, hsla};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use sharex_ui::text_undo::SetText as _;

/// The label column of a row (`Grid ColumnDefinitions="210,*"`).
pub(crate) const LABEL_WIDTH: f32 = 210.0;
/// The page's `MaxWidth`.
const PAGE_MAX_WIDTH: f32 = 780.0;

/// Fixed C# metrics for Destination settings, independent of the Theme spacing slider.
pub(crate) fn window_density() -> sharex_theme::Density {
    sharex_theme::Density::default()
}

/// Whether an open custom dropdown should consume Escape before `SettingsView::key_down` closes the window.
fn should_close_combo_on_escape(key: &str, blocked: bool, combo_open: bool) -> bool {
    key == "escape" && !blocked && combo_open
}

fn provider_request_key(page: &str) -> Option<&'static str> {
    match page {
        "imgur" => Some("imgur-albums"),
        "onedrive" => Some("onedrive-folders"),
        "box" => Some("box-folders"),
        "mega" => Some("mega-folders"),
        _ => None,
    }
}

pub(crate) const AWS_IAM_CREDENTIALS_URL: &str = "https://console.aws.amazon.com/iam/home?#security_credential";
pub(crate) const AWS_S3_CONSOLE_URL: &str = "https://console.aws.amazon.com/s3/home";
pub(crate) const AWS_S3_STORAGE_CLASSES_URL: &str = "https://aws.amazon.com/s3/storage-classes/";

type RemoteStorageCallback = Rc<dyn Fn(&'static str, &mut gpui::Window, &mut App)>;
pub(crate) type ListIndexCallback = Rc<dyn Fn(usize, &mut App)>;

/// What the window keeps besides the settings.
#[derive(Default)]
pub(crate) struct DestinationUiState {
    /// The selected account of each account list, by the list's property. Absent: the first one, as a list opens.
    selected: HashMap<&'static str, Option<usize>>,
    /// The boxes whose text no setting keeps (a code, a user name, a password), by page and name.
    fields: HashMap<(&'static str, &'static str), String>,
    /// Text inputs managed by custom Amazon S3 rows that include a trailing link button.
    s3_inputs: HashMap<&'static str, (Entity<gpui::component::input::InputState>, gpui::Subscription)>,
    /// Last stored values shown by [`DestinationUiState::s3_inputs`] for external sync.
    s3_synced: HashMap<&'static str, String>,
    /// Initialized-once `Endpoints:` preset index (`DestinationSettingsPageBuilder.cs:232-241`), retained across manual `Endpoint:` edits.
    s3_endpoint_choice: Option<Option<usize>>,
    /// Which custom combo (`Endpoints`, `StorageClass`, `ImgurAlbum`) is currently dropped down.
    pub(crate) open_combo: Option<&'static str>,
    /// Transient Imgur album refresh/guard status line.
    pub(crate) imgur_status: Option<String>,
    /// Transient folder browser state for `onedrive` and `box`.
    pub(crate) remote_folders: HashMap<&'static str, providers::RemoteFolderState>,
    /// Transient lazy tree state for `mega`.
    pub(crate) mega_tree: providers::MegaTreeState,
    /// Optional remote storage browser opener callback (disabled when `None`).
    open_remote_storage_browser: Option<RemoteStorageCallback>,
    /// What each page's account card reports instead of whether it is connected.
    status: HashMap<&'static str, (String, Option<bool>)>,
    /// The sign-ins waiting for their code.
    pending: HashMap<&'static str, Pending>,
    /// Each page's latest request, and the flag that cancels it.
    pub(crate) requests: HashMap<&'static str, (u64, Arc<AtomicBool>)>,
    closed: bool,
}

impl DestinationUiState {
    pub(crate) fn field(&self, page: &'static str, name: &'static str) -> String {
        self.fields.get(&(page, name)).cloned().unwrap_or_default()
    }

    pub(crate) fn set_field(&mut self, page: &'static str, name: &'static str, value: String) {
        self.fields.insert((page, name), value);
    }

    pub(crate) fn set_status(&mut self, page: &'static str, text: String, connected: Option<bool>) {
        self.status.insert(page, (text, connected));
    }

    pub(crate) fn pending(&self, page: &'static str) -> Option<Pending> {
        self.pending.get(page).cloned()
    }

    pub(crate) fn set_pending(&mut self, page: &'static str, pending: Pending) {
        self.pending.insert(page, pending);
    }

    /// Starts a new request on `page`: the one before is cancelled and its result will be dropped.
    pub(crate) fn restart(&mut self, page: &'static str) -> u64 {
        let entry = self.requests.entry(page).or_default();
        entry.1.store(true, Ordering::Relaxed);
        *entry = (entry.0 + 1, Arc::default());
        entry.0
    }

    pub(crate) fn cancel_flag(&self, page: &'static str) -> Arc<AtomicBool> {
        self.requests.get(page).map(|r| r.1.clone()).unwrap_or_default()
    }

    pub(crate) fn is_current(&self, page: &'static str, generation: u64) -> bool {
        self.requests.get(page).is_some_and(|r| r.0 == generation)
    }

    /// Cancels any in-flight provider control request and clears transient provider UI state for `page`.
    pub(crate) fn reset_provider_state(&mut self, page: &'static str) {
        if let Some(provider_key) = provider_request_key(page) {
            self.restart(provider_key);
        }
        match page {
            "imgur" => {
                self.imgur_status = None;
                if self.open_combo == Some("ImgurAlbum") {
                    self.open_combo = None;
                }
            }
            "onedrive" | "box" => {
                self.remote_folders.remove(page);
            }
            "mega" => {
                self.mega_tree = providers::MegaTreeState::default();
            }
            _ => {}
        }
    }

    /// Disconnect: drops the page's request, waiting sign-in, typed code, status line, and provider controls state.
    pub(crate) fn forget(&mut self, page: &'static str) {
        self.restart(page);
        self.pending.remove(page);
        self.status.remove(page);
        self.fields.remove(&(page, "code"));
        self.reset_provider_state(page);
    }

    pub(crate) fn closed(&self) -> bool {
        self.closed
    }

    /// The window closed: every in-flight sign-in, login, or provider request is cancelled and transient fields cleared.
    pub(crate) fn close(&mut self) {
        self.closed = true;
        for (_, cancel) in self.requests.values() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.fields.clear();
        self.s3_inputs.clear();
        self.s3_synced.clear();
        self.s3_endpoint_choice = None;
        self.open_combo = None;
        self.imgur_status = None;
        self.remote_folders.clear();
        self.mega_tree = providers::MegaTreeState::default();
        self.pending.clear();
    }

    pub(crate) fn s3_endpoint_selected(&mut self, endpoint: &str) -> Option<usize> {
        *self.s3_endpoint_choice.get_or_insert_with(|| {
            let matched = sharex_uploaders::s3::s3_endpoint_for(endpoint)?;
            sharex_uploaders::s3::S3_ENDPOINTS.iter().position(|e| e == matched)
        })
    }

    pub(crate) fn set_s3_endpoint_selected(&mut self, index: Option<usize>) {
        self.s3_endpoint_choice = Some(index);
    }

    /// The selected account of a list of `len` accounts.
    fn selected(&self, accounts: Accounts, len: usize) -> Option<usize> {
        match self.selected.get(accounts.property()) {
            Some(selected) => selected.filter(|i| *i < len),
            None => (len > 0).then_some(0),
        }
    }

    fn select(&mut self, accounts: Accounts, index: Option<usize>) {
        self.selected.insert(accounts.property(), index);
    }
}

/// A status line under `label` (`TextBlock.hint`, green when connected and red when not): the page's own report while it
/// has one, else what `computed` reads from the settings.
pub(crate) fn status_row(
    ui: &Entity<DestinationUiState>,
    page: &'static str,
    label: sharex_l10n::Key,
    computed: impl Fn(&App) -> (String, Option<bool>) + 'static,
) -> Row {
    let ui = ui.clone();
    Row::labeled(tr(label), move |_, cx| {
        let (text, connected) = ui.read(cx).status.get(page).cloned().unwrap_or_else(|| computed(cx));
        let p = Theme::get(cx).palette.clone();
        let color = match connected {
            Some(true) => p.status_success,
            Some(false) => p.status_error,
            None => p.text_secondary,
        };
        div().flex_1().min_w_0().text_size(px(12.0)).text_color(hsla(color)).child(SharedString::from(text)).into_any_element()
    })
}

fn write(path: &[Step], value: Value, cx: &mut App) {
    if let Err(e) = pages::set(&mut AppState::get_mut(cx).uploaders, path, value) {
        log::warn!("destination settings: {e}");
    }
}

/// Where an editor's value is now. An account's editor follows the account the list has selected, because the box it
/// edits through stays when the selection changes.
fn path_of(editor_path: &[Step], account: Option<(Entity<DestinationUiState>, Accounts)>) -> impl Fn(&App) -> Option<Vec<Step>> + Clone + 'static {
    let path = editor_path.to_vec();
    move |cx| {
        let mut path = path.clone();
        if let Some((ui, accounts)) = &account {
            let selected = ui.read(cx).selected(*accounts, accounts.len(&AppState::get(cx).uploaders))?;
            if let Some(Step::Index(index)) = path.get_mut(1) {
                *index = selected;
            }
        }
        Some(path)
    }
}

/// The row of one editor (`EditorRow`): a check box with the label, or the label and a colon beside the editor, with the
/// property's description as its tooltip.
fn editor_row(ui: &Entity<DestinationUiState>, editor: &Editor, account: Option<Accounts>, config: &sharex_uploaders::UploadersConfig) -> Option<Row> {
    let label = format!("{}:", editor.label);
    let account_ctx = account.map(|a| (ui.clone(), a));
    let (get_path, set_path) = (path_of(&editor.path, account_ctx.clone()), path_of(&editor.path, account_ctx.clone()));
    let text = move |cx: &App| get_path(cx).map(|p| pages::get_text(&AppState::get(cx).uploaders, &p)).unwrap_or_default();
    let (get_path, kind) = (path_of(&editor.path, account_ctx), editor.member.kind);
    let row = match kind {
        Kind::Bool => {
            let get = get_path.clone();
            Row::check(
                editor.label.clone(),
                move |cx| get(cx).is_some_and(|p| pages::get_bool(&AppState::get(cx).uploaders, &p)),
                move |value, cx| {
                    if let Some(path) = set_path(cx) {
                        write(&path, Value::Bool(value), cx);
                    }
                },
            )
        }
        Kind::Text => {
            let row = Row::text(label, text, move |value, cx| {
                if let Some(path) = set_path(cx) {
                    write(&path, Value::String(value), cx);
                }
            });
            if pages::is_secret(editor.member) { row.password() } else { row }
        }
        Kind::Int { min, max } => number_row(label, min as f64, max as f64, kind, get_path, set_path),
        Kind::Float => number_row(label, -1_000_000_000.0, 1_000_000_000.0, kind, get_path, set_path),
        Kind::Choice(choices) => {
            let get = get_path.clone();
            Row::combo(
                label,
                choices.labels().into_iter().map(SharedString::from).collect(),
                move |cx| {
                    let value = get(cx).map(|p| pages::get(&AppState::get(cx).uploaders, &p)).unwrap_or(Value::Null);
                    // A shared folder from before `RemoteProtocol` was kept uploads over http.
                    choices.index_of(value.as_str().unwrap_or("http"))
                },
                move |index, cx| {
                    if let (Some(path), Some((value, _))) = (set_path(cx), choices.values.get(index)) {
                        write(&path, Value::String((*value).into()), cx);
                    }
                },
            )
        }
        Kind::Selection(list) => {
            let get = get_path.clone();
            Row::combo(
                label,
                list.titles(config).into_iter().map(SharedString::from).collect(),
                move |cx| {
                    let cfg = &AppState::get(cx).uploaders;
                    get(cx).and_then(|p| pages::selected_index(cfg, list, &p)).unwrap_or(0)
                },
                move |index, cx| {
                    if let Some(path) = set_path(cx) {
                        write(&path, Value::from(index), cx);
                    }
                },
            )
        }
        Kind::Object(_) | Kind::List(_) | Kind::UserInfo | Kind::Hidden => return None,
    };
    Some(match editor.member.description {
        Some(description) => row.tooltip(sharex_l10n::tr(description)),
        None => row,
    })
}

fn number_row(
    label: String,
    min: f64,
    max: f64,
    kind: Kind,
    get_path: impl Fn(&App) -> Option<Vec<Step>> + 'static,
    set_path: impl Fn(&App) -> Option<Vec<Step>> + 'static,
) -> Row {
    Row::number(
        label,
        min,
        max,
        move |cx| get_path(cx).map(|p| pages::get_number(&AppState::get(cx).uploaders, &p)).unwrap_or(0.0),
        move |value, cx| {
            let Some(path) = set_path(cx) else { return };
            if let Err(e) = pages::set_number(&mut AppState::get_mut(cx).uploaders, kind, &path, value) {
                log::warn!("destination settings: {e}");
            }
        },
    )
    .default_increment()
}

/// Shared Fluent `ListBox.settings-list` used by account lists and OneDrive/Box remote folder browsers.
#[allow(clippy::too_many_arguments)]
pub(crate) fn settings_list_box(
    id: &'static str,
    title: String,
    titles: Vec<String>,
    selected: Option<usize>,
    min_h: f32,
    max_h: f32,
    pick: ListIndexCallback,
    window: &mut gpui::Window,
    cx: &mut App,
) -> gpui::AnyElement {
    let scroll = sharex_ui::focus::keyed_scroll(id, window, cx);
    let focus = sharex_ui::focus::list_focus(id, window, cx);
    let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
    let p = Theme::get(cx).palette.clone();
    let hover = hsla(p.control_background_hover);
    let list_focused = focus.is_focused(window);

    let key_pick = {
        let pick = pick.clone();
        let scroll = scroll.clone();
        move |index: usize, _: &mut gpui::Window, cx: &mut App| {
            scroll.scroll_to_item(index);
            pick(index, cx);
        }
    };
    let list = sharex_ui::a11y::list_box(div().id(id), titles.len())
        .aria_label(SharedString::from(title))
        .min_h(px(min_h))
        .max_h(px(max_h))
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .bg(hsla(p.background_main))
        .flex()
        .flex_col();
    let mut list = sharex_ui::focus::list_keys(list, &focus, titles.len(), selected, sharex_ui::focus::ListKind::Vertical, key_pick);
    for (index, title) in titles.into_iter().enumerate() {
        let is_selected = selected == Some(index);
        let a11y = sharex_ui::a11y::OptionA11y::new(title.clone(), index, is_selected, is_selected && list_focused);
        let pick = pick.clone();
        let item = a11y
            .apply(div().id((id, index)))
            .relative()
            .flex_none()
            // Fluent's `ListBoxItem` padding, 12,9,12,12.
            .px(px(12.0))
            .pt(px(9.0))
            .pb(px(12.0))
            // The item's default `TextBlock`: ShareX's SemiBold in `Text.Secondary`, `Accent.Foreground` when selected.
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(if is_selected { p.accent_foreground } else { p.text_secondary }))
            .when(is_selected, |d| d.bg(sharex_ui::accent_gradient(&p)))
            .when(!is_selected, |d| d.hover(move |s| s.bg(hover)))
            .child(SharedString::from(title))
            .when(is_selected && ring, |d| d.child(sharex_ui::combo::focus_ring(&p)));
        list = list.child(sharex_ui::focus::select_on_press(sharex_ui::focus::list_item(item), &focus, index, selected, move |_, cx| {
            pick(index, cx)
        }));
    }
    list.vertical_scroll_bar_inside_border(&scroll, 1.0, cx).into_any_element()
}

/// The list of accounts (`ListBox.settings-list`, 150 to 230 high).
fn account_list(ui: &Entity<DestinationUiState>, accounts: Accounts, title: String) -> Row {
    let ui = ui.clone();
    Row::Custom(Rc::new(move |window, cx| {
        let id = accounts.property();
        let titles = accounts.titles(&AppState::get(cx).uploaders);
        let selected = ui.read(cx).selected(accounts, titles.len());
        let pick_ui = ui.clone();
        let pick: ListIndexCallback = Rc::new(move |index: usize, cx: &mut App| {
            pick_ui.update(cx, |ui, cx| {
                ui.select(accounts, Some(index));
                cx.notify();
            });
            cx.refresh_windows();
        });
        settings_list_box(id, title.clone(), titles, selected, 150.0, 230.0, pick, window, cx)
    }))
}

/// Add, Duplicate and Remove under an account list.
fn account_buttons(ui: &Entity<DestinationUiState>, list: Accounts) -> Row {
    let (add, duplicate, remove) = (ui.clone(), ui.clone(), ui.clone());
    Row::buttons(vec![
        (
            tr(s::DestinationSettings_Add).into(),
            Rc::new(move |_: &mut gpui::Window, cx: &mut App| {
                list.add(&mut AppState::get_mut(cx).uploaders);
                let last = list.len(&AppState::get(cx).uploaders).checked_sub(1);
                add.update(cx, |ui, _| ui.select(list, last));
                cx.refresh_windows();
            }),
        ),
        (
            tr(s::DestinationSettings_Duplicate).into(),
            Rc::new(move |_: &mut gpui::Window, cx: &mut App| {
                let len = list.len(&AppState::get(cx).uploaders);
                let Some(selected) = duplicate.read(cx).selected(list, len) else { return };
                list.duplicate(&mut AppState::get_mut(cx).uploaders, selected);
                duplicate.update(cx, |ui, _| ui.select(list, Some(len)));
                cx.refresh_windows();
            }),
        ),
        (
            tr(s::DestinationSettings_Remove).into(),
            Rc::new(move |_: &mut gpui::Window, cx: &mut App| {
                let len = list.len(&AppState::get(cx).uploaders);
                let Some(selected) = remove.read(cx).selected(list, len) else { return };
                list.remove(&mut AppState::get_mut(cx).uploaders, selected);
                // C# leaves nothing selected after a removal.
                remove.update(cx, |ui, _| ui.select(list, None));
                cx.refresh_windows();
            }),
        ),
    ])
}

pub(crate) fn hint_line(text: String, cx: &App) -> gpui::Div {
    let p = Theme::get(cx).palette.clone();
    sharex_ui::form::hint(SharedString::from(text), &p)
        .flex_1()
        .min_w_0()
        .whitespace_normal()
        .font_weight(FontWeight::NORMAL)
}

fn preview_hint(text: String, cx: &App) -> gpui::AnyElement {
    hint_line(text, cx).my(px(6.0)).into_any_element()
}

/// The FTP account's "URL preview:" line (`FTPAccount.PreviewHttpPath`).
fn ftp_preview(ui: &Entity<DestinationUiState>) -> Row {
    let ui = ui.clone();
    Row::labeled(format!("{}:", crate::destination_form::format_label("URLPreview")), move |_, cx| {
        let config = &AppState::get(cx).uploaders;
        let text = ui
            .read(cx)
            .selected(Accounts::Ftp, config.ftp_account_list.len())
            .and_then(|i| config.ftp_account_list.get(i))
            .and_then(|a| a.uri_path("example.png", None).ok())
            .unwrap_or_default();
        preview_hint(text, cx)
    })
}

/// A gap of `gap` between two rows of a card whose rows are `spacing` apart.
fn gap_row(gap: f32, spacing: f32) -> Row {
    Row::Custom(Rc::new(move |_, _| div().h(px(0.0)).mt(px(gap - 2.0 * spacing)).into_any_element()))
}

/// The card of an account list (`BuildListEditor`): the list, its buttons and the selected account's rows. The list, the
/// buttons and the rows are 6 apart (`StackPanel Spacing = 6`), the rows 4 (`details`, `Spacing = 4`).
fn account_card(ui: &Entity<DestinationUiState>, title: String, list: Accounts, config: &sharex_uploaders::UploadersConfig, selected: Option<usize>) -> Card {
    const SPACING: f32 = 4.0;
    // The details panel is there, empty, when nothing is selected: the card still ends 6 below the buttons.
    let after_buttons = if selected.is_some() { 6.0 } else { 6.0 + SPACING };
    let mut rows = vec![account_list(ui, list, title.clone()), gap_row(6.0, SPACING), account_buttons(ui, list), gap_row(after_buttons, SPACING)];
    if let Some(selected) = selected {
        for editor in pages::account_editors(list, selected) {
            rows.extend(editor_row(ui, &editor, Some(list), config));
            if list == Accounts::Ftp && editor.member.name == pages::PREVIEW_AFTER {
                rows.push(ftp_preview(ui));
            }
        }
    }
    // The titles are searched too.
    Card::new(title, rows).search_terms(list.titles(config).into_iter().map(SharedString::from).collect()).spacing(SPACING)
}

fn s3_path(key: &'static str) -> Vec<Step> {
    vec![Step::Key("AmazonS3Settings"), Step::Key(key)]
}

fn s3_label(key: &'static str) -> String {
    format!("{}:", crate::destination_form::format_label(key))
}

fn s3_read_text(key: &'static str, cx: &App) -> String {
    pages::get_text(&AppState::get(cx).uploaders, &s3_path(key))
}

fn s3_text_row(key: &'static str, secret: bool) -> Row {
    let row = Row::text(
        s3_label(key),
        move |cx| s3_read_text(key, cx),
        move |value, cx| write(&s3_path(key), Value::String(value), cx),
    );
    if secret { row.password() } else { row }
}

fn s3_check_row(key: &'static str) -> Row {
    Row::check(
        crate::destination_form::format_label(key),
        move |cx| pages::get_bool(&AppState::get(cx).uploaders, &s3_path(key)),
        move |value, cx| write(&s3_path(key), Value::Bool(value), cx),
    )
}

fn ensure_s3_input(
    ui: &Entity<DestinationUiState>,
    key: &'static str,
    window: &mut gpui::Window,
    cx: &mut App,
) -> Entity<gpui::component::input::InputState> {
    if let Some((state, _)) = ui.read(cx).s3_inputs.get(key) {
        return state.clone();
    }
    let initial = s3_read_text(key, cx);
    let state = cx.new(|cx| gpui::component::input::InputState::new(window, cx).default_value(initial.clone()));
    let ui_cb = ui.clone();
    let sub = cx.subscribe(&state, move |state, event: &gpui::component::input::InputEvent, cx| {
        if matches!(event, gpui::component::input::InputEvent::Change) {
            let value = state.read(cx).value().to_string();
            write(&s3_path(key), Value::String(value), cx);
            let stored = s3_read_text(key, cx);
            ui_cb.update(cx, |ui, _| {
                ui.s3_synced.insert(key, stored);
            });
            crate::main_window::refresh(cx);
            cx.refresh_windows();
        }
    });
    ui.update(cx, |ui, _| {
        ui.s3_synced.insert(key, initial);
        ui.s3_inputs.insert(key, (state.clone(), sub));
    });
    state
}

fn s3_text_with_button_row(ui: &Entity<DestinationUiState>, key: &'static str, button_label: &'static str, url: &'static str) -> Row {
    let ui = ui.clone();
    let label = s3_label(key);
    let row_label = label.clone();
    Row::labeled(label, move |window, cx| {
        let p = Theme::get(cx).palette.clone();
        let d = window_density();
        let state = ensure_s3_input(&ui, key, window, cx);
        let current = s3_read_text(key, cx);
        let editing = window.is_window_active() && gpui::Focusable::focus_handle(&state, cx).is_focused(window);
        let changed = ui.update(cx, |ui, _| {
            let shown = ui.s3_synced.entry(key).or_insert_with(|| current.clone());
            if *shown == current || editing {
                false
            } else {
                *shown = current.clone();
                true
            }
        });
        if changed && state.read(cx).value().as_ref() != current.as_str() {
            state.set_text(current, window, cx);
        }
        let focus = gpui::Focusable::focus_handle(&state, cx);
        let input = sharex_ui::text_menu::input(
            sharex_ui::a11y::text_input(sharex_ui::form::frame_input(&state), row_label.clone()),
            &state,
        );
        let text_box = sharex_ui::form::settings_text_box_for(&focus, true, &p, &d)
            .min_w(px(300.0))
            .flex_1()
            .child(input)
            .child(sharex_ui::focus::reveal(&focus));
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(text_box)
            .child(sharex_ui::settings::settings_button(
                SharedString::from(format!("s3-link-{key}")),
                button_label,
                &p,
                &d,
                move |_, _| sharex_core::shell::open_url(url),
            ))
            .into_any_element()
    })
    .search_text([button_label])
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn custom_combo_row(
    ui: &Entity<DestinationUiState>,
    combo_key: &'static str,
    label: String,
    get_options: impl Fn(&App) -> Vec<SharedString> + 'static,
    get_selected: impl Fn(&mut App) -> Option<usize> + 'static,
    on_select: impl Fn(usize, &mut App) + 'static,
    trailing_link: Option<(&'static str, &'static str)>,
    mut search: Vec<SharedString>,
) -> Row {
    let ui = ui.clone();
    let get_options = Rc::new(get_options);
    let get_selected = Rc::new(get_selected);
    let on_select = Rc::new(on_select);
    if let Some((btn, _)) = trailing_link {
        search.push(SharedString::from(btn));
    }
    let a11y_label = label.clone();
    Row::labeled(label, move |window, cx| {
        let p = Theme::get(cx).palette.clone();
        let d = window_density();
        let labels = get_options(cx);
        let selected = get_selected(cx).filter(|&i| i < labels.len());
        let is_open = ui.read(cx).open_combo == Some(combo_key);
        let current_text = selected.and_then(|i| labels.get(i)).cloned().unwrap_or_default();
        let dismiss_key = format!("dest-{combo_key}");

        let ui_open = ui.clone();
        let set_open = move |open: bool, _: &mut gpui::Window, cx: &mut App| {
            ui_open.update(cx, |ui, cx| {
                if open {
                    ui.open_combo = Some(combo_key);
                } else if ui.open_combo == Some(combo_key) {
                    ui.open_combo = None;
                }
                cx.notify();
            });
            cx.refresh_windows();
        };

        let ui_select = ui.clone();
        let on_select_cb = on_select.clone();
        let select = Rc::new(move |idx: usize, _: &mut gpui::Window, cx: &mut App| {
            on_select_cb(idx, cx);
            ui_select.update(cx, |ui, cx| {
                if ui.open_combo == Some(combo_key) {
                    ui.open_combo = None;
                }
                cx.notify();
            });
            crate::main_window::refresh(cx);
            cx.refresh_windows();
        });

        let nav = sharex_ui::combo::state(SharedString::from(format!("dest-{combo_key}-box")), window, cx);
        let keys = sharex_ui::combo::ComboKeys::new(is_open, labels.clone(), selected, set_open, {
            let select = select.clone();
            move |idx, w, cx| select(idx, w, cx)
        })
        .enabled(true);

        let ui_click = ui.clone();
        let dismiss_click = dismiss_key.clone();
        let trigger = sharex_ui::form::fluent_combo_box_with(
            SharedString::from(format!("dest-{combo_key}-box")),
            None,
            current_text,
            250.0,
            true,
            is_open,
            &p,
        )
        .map(|el| sharex_ui::a11y::name(el, a11y_label.clone()))
        .h(px(d.settings_control_min_height))
        .pl(px(d.settings_control_padding.left - sharex_ui::form::combo_border()))
        .pr(px(d.settings_control_padding.right - sharex_ui::form::combo_border()))
        .on_click(move |e, _, cx| {
            if sharex_ui::dismiss::just_closed(&dismiss_click, e) {
                return;
            }
            ui_click.update(cx, |ui, cx| {
                ui.open_combo = if ui.open_combo == Some(combo_key) { None } else { Some(combo_key) };
                cx.notify();
            });
            cx.refresh_windows();
        });

        let mut wrapper = div()
            .relative()
            .child(sharex_ui::combo::keyboard(trigger, &nav, keys, &p, window, cx));

        if is_open {
            let ui_out = ui.clone();
            let list = sharex_ui::form::combo_list(
                SharedString::from(format!("dest-{combo_key}-list")),
                labels,
                selected.unwrap_or(usize::MAX),
                250.0,
                nav.read(cx).list(),
                &p,
                move |idx, w, cx| select(idx, w, cx),
            );
            let popup = sharex_ui::combo::shrinkable(div())
                .id(SharedString::from(format!("dest-{combo_key}-popup")))
                .on_mouse_down_out(move |e, _, cx| {
                    sharex_ui::dismiss::closed_by_press(dismiss_key.clone(), e.position);
                    ui_out.update(cx, |ui, cx| {
                        if ui.open_combo == Some(combo_key) {
                            ui.open_combo = None;
                            cx.notify();
                        }
                    });
                    cx.refresh_windows();
                })
                .child(list);
            wrapper = sharex_ui::combo::with_drop_down(wrapper, popup, 2);
        }

        match trailing_link {
            Some((btn_label, url)) => div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(wrapper)
                .child(sharex_ui::settings::settings_button(
                    SharedString::from(format!("s3-link-{combo_key}")),
                    btn_label,
                    &p,
                    &d,
                    move |_, _| sharex_core::shell::open_url(url),
                ))
                .into_any_element(),
            None => wrapper.into_any_element(),
        }
    })
    .search_text(search)
}

fn s3_endpoints_row(ui: &Entity<DestinationUiState>) -> Row {
    let options: Vec<SharedString> = sharex_uploaders::s3::S3_ENDPOINTS
        .iter()
        .map(|ep| SharedString::from(ep.name))
        .collect();
    let search = options.clone();
    let (get_ui, set_ui) = (ui.clone(), ui.clone());
    custom_combo_row(
        ui,
        "Endpoints",
        s3_label("Endpoints"),
        move |_| options.clone(),
        move |cx| {
            let current = AppState::get(cx).uploaders.amazon_s3_settings.endpoint.clone().unwrap_or_default();
            get_ui.update(cx, |ui, _| ui.s3_endpoint_selected(&current))
        },
        move |idx, cx| {
            if let Err(e) = pages::apply_s3_endpoint(&mut AppState::get_mut(cx).uploaders, idx) {
                log::warn!("destination settings: {e}");
            } else {
                set_ui.update(cx, |ui, _| ui.set_s3_endpoint_selected(Some(idx)));
            }
        },
        None,
        search,
    )
}

fn s3_storage_class_row(ui: &Entity<DestinationUiState>) -> Row {
    let options: Vec<SharedString> = pages::S3_STORAGE_CLASS
        .labels()
        .into_iter()
        .map(SharedString::from)
        .collect();
    let search = options.clone();
    custom_combo_row(
        ui,
        "StorageClass",
        s3_label("StorageClass"),
        move |_| options.clone(),
        |cx| Some(pages::S3_STORAGE_CLASS.index_of(AppState::get(cx).uploaders.amazon_s3_settings.storage_class.name())),
        move |idx, cx| {
            if let Some((value, _)) = pages::S3_STORAGE_CLASS.values.get(idx) {
                write(&s3_path("StorageClass"), Value::String((*value).into()), cx);
            }
        },
        Some(("?", AWS_S3_STORAGE_CLASSES_URL)),
        search,
    )
}

fn s3_preview_row() -> Row {
    Row::labeled(s3_label("URLPreview"), move |_, cx| {
        let text = sharex_uploaders::s3::s3_preview_url(&AppState::get(cx).uploaders.amazon_s3_settings);
        preview_hint(text, cx)
    })
}

fn s3_remove_extensions_row() -> Row {
    const EXTENSIONS: [(&str, &str); 3] = [
        ("RemoveExtensionImage", "Image"),
        ("RemoveExtensionVideo", "Video"),
        ("RemoveExtensionText", "Text"),
    ];
    let labels: Vec<String> = EXTENSIONS.iter().map(|(_, l)| crate::destination_form::format_label(l)).collect();
    Row::labeled(s3_label("RemoveFileExtensionOn"), move |_, cx| {
        let p = Theme::get(cx).palette.clone();
        let d = window_density();
        let mut boxes = div().flex().items_center().gap(px(12.0));
        for (i, (key, _)) in EXTENSIONS.iter().enumerate() {
            let checked = pages::get_bool(&AppState::get(cx).uploaders, &s3_path(key));
            boxes = boxes.child(
                sharex_ui::form::check_box(
                    SharedString::from(format!("s3-{key}")),
                    labels[i].clone(),
                    checked,
                    true,
                    &p,
                    move |value, window, cx| {
                        write(&s3_path(key), Value::Bool(value), cx);
                        crate::main_window::refresh(cx);
                        window.refresh();
                    },
                )
                .min_h(px(d.settings_check_box_min_height)),
            );
        }
        boxes.into_any_element()
    })
    .search_text(EXTENSIONS.iter().map(|(_, l)| crate::destination_form::format_label(l)))
}

fn s3_custom_domain_enabled(settings: &sharex_uploaders::config::AmazonS3Settings) -> bool {
    settings.use_custom_cname
}

fn s3_multipart_concurrency_enabled(settings: &sharex_uploaders::config::AmazonS3Settings) -> bool {
    settings.use_multipart_upload
}

fn s3_cards(ui: &Entity<DestinationUiState>) -> Vec<Card> {
    let settings = Card::new(
        tr(s::DestinationSettings_Settings),
        vec![
            s3_text_with_button_row(ui, "AccessKeyID", "...", AWS_IAM_CREDENTIALS_URL),
            s3_text_row("SecretAccessKey", true),
            s3_endpoints_row(ui),
            s3_text_row("Endpoint", false),
            s3_text_row("Region", false),
            s3_text_with_button_row(ui, "Bucket", "...", AWS_S3_CONSOLE_URL),
            s3_text_row("ObjectPrefix", false),
            s3_check_row("UseCustomCNAME"),
            s3_text_row("CustomDomain", false)
                .enabled_when(|cx| s3_custom_domain_enabled(&AppState::get(cx).uploaders.amazon_s3_settings)),
            s3_preview_row(),
        ],
    );
    let advanced = Card::new(
        crate::destination_form::format_label("Advanced"),
        vec![
            s3_storage_class_row(ui),
            s3_check_row("SignedPayload"),
            s3_check_row("UseMultipartUpload"),
            Row::number(
                s3_label("MultipartConcurrency"),
                1.0,
                16.0,
                |cx| pages::get_number(&AppState::get(cx).uploaders, &s3_path("MultipartConcurrency")),
                move |value, cx| {
                    if let Err(e) = pages::set_number(
                        &mut AppState::get_mut(cx).uploaders,
                        Kind::Int { min: 1, max: 16 },
                        &s3_path("MultipartConcurrency"),
                        value,
                    ) {
                        log::warn!("destination settings: {e}");
                    }
                },
            )
            .default_increment()
            .enabled_when(|cx| s3_multipart_concurrency_enabled(&AppState::get(cx).uploaders.amazon_s3_settings)),
            s3_check_row("SetPublicACL"),
            s3_check_row("UsePathStyle"),
            s3_remove_extensions_row(),
        ],
    );
    vec![settings, advanced]
}

fn remote_storage_browser_card(ui: &Entity<DestinationUiState>, page_id: &'static str) -> Card {
    let ui = ui.clone();
    Card::bare(vec![Row::Custom(Rc::new(move |_, cx| {
        let p = Theme::get(cx).palette.clone();
        let d = window_density();
        let config = &AppState::get(cx).uploaders;
        let callback = ui.read(cx).open_remote_storage_browser.clone();
        let enabled = pages::remote_storage_browser_enabled(config, page_id, callback.is_some());
        div()
            .mt(px(4.0))
            .flex()
            .child(sharex_ui::settings::settings_button_with(
                "remote-storage-browser",
                tr(s::DestinationSettings_Remote_storage_browser),
                enabled,
                &p,
                &d,
                move |window, cx| {
                    if let Some(open) = &callback {
                        open(page_id, window, cx);
                    }
                },
            ))
            .into_any_element()
    }))])
}

/// The cards of page `def`: the account card, then the cards of its settings.
fn page_cards(def: &pages::PageDef, ui: &Entity<DestinationUiState>, cx: &App) -> Vec<Card> {
    let config = &AppState::get(cx).uploaders;
    let mut cards: Vec<Card> = accounts::card(def.id, ui, config).into_iter().collect();
    if def.id == "amazon-s3" {
        cards.extend(s3_cards(ui));
    } else {
        if let Some(card) = providers::provider_card(def.id, ui) {
            cards.push(card);
        }
        for section in pages::sections(def) {
            cards.push(match section {
                Section::List { title, accounts } => {
                    let selected = ui.read(cx).selected(accounts, accounts.len(config));
                    account_card(ui, title, accounts, config, selected)
                }
                Section::Card { title, editors } => Card::new(title, editors.iter().filter_map(|e| editor_row(ui, e, None, config)).collect()),
            });
        }
    }
    if matches!(def.id, "ftp" | "amazon-s3") {
        cards.push(remote_storage_browser_card(ui, def.id));
    }
    if cards.is_empty() {
        cards.push(Card::new(tr(s::DestinationSettings_Settings), vec![Row::hint(tr(s::DestinationSettings_No_additional_configuration_required))]));
    }
    cards.into_iter().map(|c| c.label_width(LABEL_WIDTH)).collect()
}

/// The window's pages: each group, then its uploaders under it.
pub(crate) fn settings_pages(ui: &Entity<DestinationUiState>, cx: &App) -> Vec<Page> {
    let mut all = Vec::new();
    for category in pages::CATEGORIES {
        all.push(Page { id: category.id, level: 0, icon: category.icon, title: tr(category.title).into(), cards: Vec::new() });
        for def in category.pages {
            all.push(Page { id: def.id, level: 1, icon: category.icon, title: def.title.text().into(), cards: page_cards(def, ui, cx) });
        }
    }
    all
}

/// Selecting a group shows its first uploader (`DestinationSettingsViewModel.SelectedNavigationItem`).
fn first_page_of(id: &'static str) -> &'static str {
    pages::CATEGORIES.iter().find(|c| c.id == id).and_then(|c| c.pages.first()).map_or(id, |p| p.id)
}

struct DestinationSettingsRoot {
    view: Entity<SettingsView>,
    ui: Entity<DestinationUiState>,
}

impl gpui::Focusable for DestinationSettingsRoot {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        gpui::Focusable::focus_handle(&self.view, cx)
    }
}

impl gpui::Render for DestinationSettingsRoot {
    fn render(&mut self, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        div()
            .size_full()
            .capture_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                let open = this.ui.read(cx).open_combo.is_some();
                if should_close_combo_on_escape(&e.keystroke.key, sharex_ui::escape::blocked(window, cx), open) {
                    this.ui.update(cx, |ui, cx| {
                        ui.open_combo = None;
                        cx.notify();
                    });
                    cx.stop_propagation();
                    cx.refresh_windows();
                }
            }))
            .child(self.view.clone())
    }
}

#[derive(Default)]
struct OpenWindow(Option<WindowHandle<DestinationSettingsRoot>>);
impl Global for OpenWindow {}

/// Closing saves the uploader settings (`TaskHelpers.OpenUploadersConfigWindow`'s closed callback).
fn closing(ui: &Entity<DestinationUiState>, cx: &mut App) -> bool {
    ui.update(cx, |ui, _| ui.close());
    AppState::get_mut(cx).save_uploaders();
    cx.default_global::<OpenWindow>().0 = None;
    crate::main_window::refresh(cx);
    cx.refresh_windows();
    true
}

/// Opens the Destination settings window, or activates it if it is open.
pub fn open(cx: &mut App) {
    if !crate::upload::uploader_settings_enabled(cx) {
        return;
    }
    cx.default_global::<OpenWindow>();
    if let Some(handle) = cx.global::<OpenWindow>().0
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let Some(opening) = sharex_ui::single_window::begin("destination settings", cx) else { return };
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(1100.0), px(760.0)), cx);
    let title = SharedString::from(tr(s::DestinationSettingsWindow_ShareX_Destination_settings));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(880.0), px(620.0))),
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    pages::clamp_selections(&mut AppState::get_mut(cx).uploaders);
    // `DestinationSettingsIntegration.Show(..., OpenRemoteStorageBrowser)`.
    let ui = cx.new(|_| DestinationUiState { open_remote_storage_browser: Some(Rc::new(|_, _, cx| crate::remote_storage_browser::open(cx))), ..Default::default() });
    let result = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so a second request after it finds it open.
        cx.global_mut::<OpenWindow>().0 = window.window_handle().downcast();
        let view = cx.new(|cx| {
            let (for_pages, for_select, for_close) = (ui.clone(), ui.clone(), ui.clone());
            let mut view = SettingsView::new(move |cx| settings_pages(&for_pages, cx), crate::main_window::refresh, window, cx);
            view.section_title_top = 1.0;
            view.button_spacing = 6.0;
            view.density = Some(window_density());
            view.max_page_width = Some(PAGE_MAX_WIDTH);
            view.nav_icons = false;
            view.redirect = Some(Rc::new(first_page_of));
            view.on_select = Some(Rc::new(move |id, cx| {
                for_select.update(cx, |ui, _| ui.open_combo = None);
                pages::clamp_page_selections(id, &mut AppState::get_mut(cx).uploaders);
            }));
            view.on_close(window, cx, move |_, cx| closing(&for_close, cx));
            view
        });
        cx.new(|_| DestinationSettingsRoot { view, ui })
    });
    opening.detached(result, "destination settings window", cx);
}

#[cfg(test)]
#[path = "destination_settings_tests.rs"]
mod tests;
