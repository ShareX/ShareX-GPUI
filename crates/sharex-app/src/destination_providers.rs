//! Custom provider cards for Destination Settings: Imgur albums (`BuildImgurAlbumsCard`),
//! OneDrive and Box remote folder browsers (`BuildOneDriveFolderCard`, `BuildBoxFolderCard`,
//! `BuildRemoteFolderCard`), and MEGA lazy folder tree (`BuildMegaFolderTreeCard`).

use sharex_ui::border::ScaledBorder;
use crate::destination_accounts::{self as accounts, sanitize_status_error};
use crate::destination_settings::{DestinationUiState, ListIndexCallback, custom_combo_row, hint_line, settings_list_box};
use crate::state::AppState;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, px,
};
use sharex_l10n::{tr, uploaders as s};
use sharex_theme::Rgba8;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::settings::{Card, Row};
use sharex_ui::{Theme, hsla};
use sharex_uploaders::config::{BoxFileEntry, ImgurAlbumData, MegaFolderInfo, OneDriveFileInfo, UploadersConfig};
use sharex_uploaders::legacy_secrets as legacy;
use sharex_uploaders::oauth::{OAuth2Info, OAuth2Token};
use sharex_uploaders::{box_storage, imgur, mega, onedrive};
use std::rc::Rc;

const TREE_CHEVRON_EXPANDED: [(f32, f32); 6] = [(0.0, 1.0), (10.0, 10.0), (20.0, 1.0), (19.0, 0.0), (10.0, 8.0), (1.0, 0.0)];
const TREE_CHEVRON_COLLAPSED: [(f32, f32); 6] = [(1.0, 0.0), (10.0, 10.0), (1.0, 20.0), (0.0, 19.0), (8.0, 10.0), (0.0, 1.0)];
const TREE_CHEVRON_SIZE: f32 = 12.0;
const TREE_CHEVRON_MARGIN: f32 = 6.0;
const TREE_CHEVRON_COLUMN: f32 = 22.0;
const TREE_LEVEL_INDENT: f32 = 16.0;
const MEGA_TREE_ROW_MIN_HEIGHT: f32 = 24.0;
const PLACEHOLDER_LABEL: &str = "\u{2026}";

/// Persists a rotated OAuth2 token when the underlying account still holds `initial_token`.
/// Keeps concurrent client edits intact and never resurrects a disconnected or re-logged account.
pub(crate) fn persist_refreshed_oauth(
    stored: &mut Option<OAuth2Info>,
    initial_token: &Option<OAuth2Token>,
    updated_token: Option<OAuth2Token>,
) -> bool {
    sharex_uploaders::oauth::store_refreshed_token(stored, initial_token, updated_token)
}

/// Runs `work` off the UI thread with a request slot key distinct from `accounts::card`.
/// Always runs `persist_token` before checking cancellation/window close, then guards UI updates.
fn run_provider_task<T: Send + 'static>(
    ui: &Entity<DestinationUiState>,
    request_key: &'static str,
    cx: &mut App,
    work: impl FnOnce(sharex_uploaders::Job) -> T + Send + 'static,
    persist_token: impl FnOnce(&T, &mut App) -> bool + 'static,
    apply_ui: impl FnOnce(T, &mut App) + 'static,
) {
    let generation = ui.update(cx, |ui, _| ui.restart(request_key));
    let job = accounts::job(cx, ui, request_key);
    let work = sharex_ui::large_stack::spawn("destination-provider", move || work(job));
    let ui = ui.clone();
    cx.spawn(async move |cx| {
        let outcome = work.await;
        cx.update(|cx| {
            let result = match outcome {
                Ok(result) => result,
                Err(e) => {
                    if ui.read(cx).is_current(request_key, generation) && !ui.read(cx).closed() {
                        ui.update(cx, |ui, cx| {
                            ui.set_status(request_key, e.to_string(), Some(false));
                            cx.notify();
                        });
                        cx.refresh_windows();
                    }
                    return;
                }
            };
            if persist_token(&result, cx) && ui.read(cx).closed() {
                AppState::get_mut(cx).save_uploaders();
            }
            if !ui.read(cx).is_current(request_key, generation) || ui.read(cx).closed() {
                return;
            }
            apply_ui(result, cx);
            ui.update(cx, |_, cx| {
                cx.notify();
            });
            cx.refresh_windows();
        });
    })
    .detach();
}

/// Checks that an OAuth 2.0 credential exists, passes `CheckOAuth`, and holds readable tokens (never `$DPAPIEncrypted$`).
pub(crate) fn oauth_ready_for_request(info: Option<&OAuth2Info>) -> bool {
    let Some(info) = info else { return false };
    if !info.check_oauth() || legacy::is_protected(&info.client_secret) {
        return false;
    }
    let Some(token) = info.token.as_ref() else { return false };
    !legacy::is_protected(&token.access_token) && !legacy::is_protected(&token.refresh_token)
}

/// Checks that MEGA credentials exist and are decrypted (`!legacy::is_protected`).
pub(crate) fn mega_ready_for_request(config: &UploadersConfig) -> bool {
    let session = config.mega_session_id.trim();
    let master = config.mega_master_key.trim();
    !session.is_empty() && !master.is_empty() && !legacy::is_protected(session) && !legacy::is_protected(master)
}

/// Formats an Imgur album label (`title` if non-whitespace, else `id`).
pub(crate) fn imgur_album_label(album: &ImgurAlbumData) -> String {
    match album.title.as_deref() {
        Some(title) if !title.trim().is_empty() => title.to_string(),
        _ => album.id.clone().unwrap_or_default(),
    }
}

/// Formats the album count hint shown under `Upload to album:` (`LoadAlbums`).
pub(crate) fn imgur_album_status_text(count: usize) -> String {
    match count {
        0 => tr(s::DestinationSettings_No_albums_loaded).into(),
        1 => tr(s::DestinationSettings_Album_count_loaded_singular).replace("{0}", "1"),
        n => tr(s::DestinationSettings_Album_count_loaded_plural).replace("{0}", &n.to_string()),
    }
}

/// Returns the combo index matching `selected` inside `albums`.
pub(crate) fn selected_imgur_album_index(albums: &[ImgurAlbumData], selected: Option<&ImgurAlbumData>) -> Option<usize> {
    let selected_id = selected.and_then(|a| a.id.as_deref())?;
    albums.iter().position(|candidate| candidate.id.as_deref() == Some(selected_id))
}

/// Reconciles `selected` against refreshed `albums`, dropping stale selections not present in `albums`.
pub(crate) fn reconcile_imgur_selected_album(albums: &[ImgurAlbumData], selected: Option<&ImgurAlbumData>) -> Option<ImgurAlbumData> {
    let idx = selected_imgur_album_index(albums, selected)?;
    albums.get(idx).cloned()
}

fn imgur_albums_slice(config: &UploadersConfig) -> &[ImgurAlbumData] {
    config.imgur_album_list.as_deref().unwrap_or(&[])
}

fn refresh_imgur_albums(ui: &Entity<DestinationUiState>, cx: &mut App) {
    let Some(mut info) = AppState::get(cx).uploaders.imgur_oauth2_info.clone().filter(|i| oauth_ready_for_request(Some(i))) else {
        ui.update(cx, |ui, cx| {
            ui.imgur_status = Some(tr(s::DestinationSettings_Connect_Imgur_account_first).into());
            cx.notify();
        });
        cx.refresh_windows();
        return;
    };
    let initial_token = info.token.clone();
    let ui_ref = ui.clone();
    run_provider_task(
        ui,
        "imgur-albums",
        cx,
        move |job| {
            let mut errors = Vec::new();
            let albums = imgur::get_albums(&job, &mut errors, &mut info, 10, 50);
            (albums, errors, info)
        },
        move |(_, _, info), cx| {
            persist_refreshed_oauth(&mut AppState::get_mut(cx).uploaders.imgur_oauth2_info, &initial_token, info.token.clone())
        },
        move |(albums, errors, _), cx| {
            if !errors.is_empty() {
                let text = errors
                    .iter()
                    .find_map(|e| accounts::sanitize_status_text(e))
                    .unwrap_or_else(|| sanitize_status_error("", s::DestinationSettings_No_albums_loaded));
                ui_ref.update(cx, |ui, _| ui.imgur_status = Some(text));
                return;
            }
            let count = albums.len();
            {
                let uploaders = &mut AppState::get_mut(cx).uploaders;
                uploaders.imgur_selected_album = reconcile_imgur_selected_album(&albums, uploaders.imgur_selected_album.as_ref());
                uploaders.imgur_album_list = Some(albums);
            }
            ui_ref.update(cx, |ui, _| {
                ui.imgur_status = Some(imgur_album_status_text(count));
            });
        },
    );
}

/// Builds the Imgur `Albums` card (`BuildImgurAlbumsCard` at `DestinationSettingsPageBuilder.cs:343-398`).
pub(crate) fn imgur_albums_card(ui: &Entity<DestinationUiState>) -> Card {
    let get_options = |cx: &App| {
        imgur_albums_slice(&AppState::get(cx).uploaders)
            .iter()
            .map(imgur_album_label)
            .map(SharedString::from)
            .collect()
    };
    let album_row = custom_combo_row(
        ui,
        "ImgurAlbum",
        tr(s::DestinationSettings_Upload_to_album).into(),
        get_options,
        |cx| {
            let u = &AppState::get(cx).uploaders;
            selected_imgur_album_index(imgur_albums_slice(u), u.imgur_selected_album.as_ref())
        },
        |idx, cx| {
            let uploaders = &mut AppState::get_mut(cx).uploaders;
            let picked = uploaders.imgur_album_list.as_deref().and_then(|list| list.get(idx)).cloned();
            uploaders.imgur_selected_album = picked;
        },
        None,
        Vec::new(),
    );

    let status_ui = ui.clone();
    let status_row = Row::labeled(tr(s::DestinationSettings_Status), move |_, cx| {
        let state = status_ui.read(cx);
        let text = state
            .imgur_status
            .clone()
            .unwrap_or_else(|| imgur_album_status_text(imgur_albums_slice(&AppState::get(cx).uploaders).len()));
        hint_line(text, cx).into_any_element()
    });

    let refresh_ui = ui.clone();
    let buttons = Row::buttons(vec![(
        tr(s::DestinationSettings_Refresh_albums).into(),
        Rc::new(move |_, cx| refresh_imgur_albums(&refresh_ui, cx)),
    )]);

    Card::new(tr(s::DestinationSettings_Albums), vec![album_row, status_row, buttons])
}

/// Remote folder browser providers supported by `BuildRemoteFolderCard`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RemoteProvider {
    OneDrive,
    Box,
}

impl RemoteProvider {
    pub(crate) fn page_id(self) -> &'static str {
        match self {
            Self::OneDrive => "onedrive",
            Self::Box => "box",
        }
    }

    pub(crate) fn request_key(self) -> &'static str {
        match self {
            Self::OneDrive => "onedrive-folders",
            Self::Box => "box-folders",
        }
    }

    pub(crate) fn root_item(self) -> RemoteFolderItem {
        match self {
            Self::OneDrive => {
                let root = OneDriveFileInfo::default();
                RemoteFolderItem { id: root.id, name: root.name }
            }
            Self::Box => {
                let root = BoxFileEntry::default();
                RemoteFolderItem { id: root.id, name: root.name }
            }
        }
    }

    fn root_label(self) -> &'static str {
        match self {
            Self::OneDrive => tr(s::OneDrive_Root_folder),
            Self::Box => tr(s::DestinationSettings_Root_folder),
        }
    }
}

/// Lightweight folder entry used by the OneDrive and Box upload folder browsers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteFolderItem {
    pub id: String,
    pub name: String,
}

/// Formats folder count text for OneDrive and Box browsers (`BuildRemoteFolderCard`).
pub(crate) fn folder_count_status(count: usize) -> String {
    match count {
        0 => tr(s::DestinationSettings_No_child_folders).into(),
        1 => tr(s::DestinationSettings_Folder_count_singular).replace("{0}", "1"),
        n => tr(s::DestinationSettings_Folder_count_plural).replace("{0}", &n.to_string()),
    }
}

fn non_empty_folder_name(raw: &str, fallback: sharex_l10n::Key) -> String {
    if raw.trim().is_empty() { tr(fallback).into() } else { raw.to_string() }
}

/// Transient navigation state for a OneDrive or Box remote folder browser.
#[derive(Clone, Debug)]
pub(crate) struct RemoteFolderState {
    pub stack: Vec<RemoteFolderItem>,
    pub children: Vec<RemoteFolderItem>,
    pub list_selected: Option<usize>,
    pub status: String,
}

impl RemoteFolderState {
    pub(crate) fn new(provider: RemoteProvider) -> Self {
        Self {
            stack: vec![provider.root_item()],
            children: Vec::new(),
            list_selected: None,
            status: tr(s::DestinationSettings_Select_Refresh_to_load_folders).into(),
        }
    }

    pub(crate) fn current(&self) -> &RemoteFolderItem {
        self.stack.last().expect("remote folder stack always contains root")
    }

    #[cfg(test)]
    pub(crate) fn can_go_back(&self) -> bool {
        self.stack.len() > 1
    }

    pub(crate) fn selected_child(&self) -> Option<&RemoteFolderItem> {
        self.list_selected.and_then(|i| self.children.get(i))
    }

    pub(crate) fn child_labels(&self) -> Vec<String> {
        self.children
            .iter()
            .map(|c| non_empty_folder_name(&c.name, s::DestinationSettings_Unnamed_folder))
            .collect()
    }

    pub(crate) fn prepare_open_selected(&mut self) -> Option<RemoteFolderItem> {
        let next = self.selected_child()?.clone();
        self.stack.push(next.clone());
        self.children.clear();
        self.list_selected = None;
        Some(next)
    }

    pub(crate) fn prepare_back(&mut self) -> Option<RemoteFolderItem> {
        if self.stack.len() <= 1 {
            return None;
        }
        self.stack.pop();
        self.children.clear();
        self.list_selected = None;
        Some(self.current().clone())
    }

    pub(crate) fn prepare_root(&mut self, provider: RemoteProvider) -> RemoteFolderItem {
        let root = provider.root_item();
        self.stack.clear();
        self.stack.push(root.clone());
        self.children.clear();
        self.list_selected = None;
        root
    }

    pub(crate) fn apply_children(&mut self, items: Vec<RemoteFolderItem>) {
        self.list_selected = None;
        self.status = folder_count_status(items.len());
        self.children = items;
    }

    pub(crate) fn apply_error(&mut self, errors: &[String]) {
        self.status = errors
            .iter()
            .find_map(|e| accounts::sanitize_status_text(e))
            .unwrap_or_else(|| sanitize_status_error("", s::DestinationSettings_Select_Refresh_to_load_folders));
    }

    pub(crate) fn apply_not_connected(&mut self) {
        self.status = tr(s::DestinationSettings_Not_connected).into();
    }
}

pub(crate) fn onedrive_items_from_list(list: &onedrive::OneDriveFileList) -> Vec<RemoteFolderItem> {
    list.value
        .iter()
        .map(|item| RemoteFolderItem {
            id: item.id.clone(),
            name: non_empty_folder_name(&item.name, s::DestinationSettings_Unnamed_folder),
        })
        .collect()
}

pub(crate) fn box_folder_items_from_info(info: &box_storage::BoxFileInfo) -> Vec<RemoteFolderItem> {
    info.entries
        .iter()
        .filter(|entry| entry.entry_type == "folder")
        .map(|entry| RemoteFolderItem {
            id: entry.id.clone(),
            name: non_empty_folder_name(&entry.name, s::DestinationSettings_Unnamed_folder),
        })
        .collect()
}

pub(crate) fn selected_remote_folder_text(provider: RemoteProvider, config: &UploadersConfig) -> String {
    let raw = match provider {
        RemoteProvider::OneDrive => &config.onedrive_v2_selected_folder.name,
        RemoteProvider::Box => &config.box_selected_folder.name,
    };
    if raw.trim().is_empty() { provider.root_label().into() } else { raw.clone() }
}

pub(crate) fn write_selected_remote_folder(provider: RemoteProvider, config: &mut UploadersConfig, item: &RemoteFolderItem) {
    match provider {
        RemoteProvider::OneDrive => {
            config.onedrive_v2_selected_folder = OneDriveFileInfo {
                id: item.id.clone(),
                name: non_empty_folder_name(&item.name, s::DestinationSettings_Unnamed_folder),
                web_url: None,
            };
        }
        RemoteProvider::Box => {
            config.box_selected_folder = BoxFileEntry {
                entry_type: "folder".into(),
                id: item.id.clone(),
                name: non_empty_folder_name(&item.name, s::DestinationSettings_Unnamed_folder),
                ..Default::default()
            };
        }
    }
}

fn ensure_remote_state(ui: &mut DestinationUiState, provider: RemoteProvider) -> &mut RemoteFolderState {
    ui.remote_folders
        .entry(provider.page_id())
        .or_insert_with(|| RemoteFolderState::new(provider))
}

fn load_remote_folder(ui: &Entity<DestinationUiState>, provider: RemoteProvider, folder_id: String, cx: &mut App) {
    let oauth_info = match provider {
        RemoteProvider::OneDrive => AppState::get(cx).uploaders.onedrive_v2_oauth2_info.clone(),
        RemoteProvider::Box => AppState::get(cx).uploaders.box_oauth2_info.clone(),
    };
    let Some(mut auth) = oauth_info.filter(|i| oauth_ready_for_request(Some(i))) else {
        ui.update(cx, |ui, cx| {
            ensure_remote_state(ui, provider).apply_not_connected();
            cx.notify();
        });
        cx.refresh_windows();
        return;
    };
    let initial_token = auth.token.clone();
    let refresh_coordinator = AppState::get(cx).uploaders.refresh_coordinator.clone();
    let ui_ref = ui.clone();
    run_provider_task(
        ui,
        provider.request_key(),
        cx,
        move |job| {
            let mut errors = Vec::new();
            let items = match provider {
                RemoteProvider::OneDrive => onedrive::get_path_info(&job, &mut errors, &mut auth, &folder_id).map(|l| onedrive_items_from_list(&l)),
                RemoteProvider::Box => box_storage::get_files_with_coordinator(
                    &job,
                    &mut errors,
                    &mut auth,
                    &folder_id,
                    Some(&refresh_coordinator),
                )
                .map(|info| box_folder_items_from_info(&info)),
            };
            (items, errors, auth)
        },
        move |(_, _, auth), cx| {
            let stored = match provider {
                RemoteProvider::OneDrive => &mut AppState::get_mut(cx).uploaders.onedrive_v2_oauth2_info,
                RemoteProvider::Box => &mut AppState::get_mut(cx).uploaders.box_oauth2_info,
            };
            persist_refreshed_oauth(stored, &initial_token, auth.token.clone())
        },
        move |(items, errors, _), cx| {
            if let Some(items) = items && errors.is_empty() {
                ui_ref.update(cx, |ui, _| ensure_remote_state(ui, provider).apply_children(items));
            } else {
                ui_ref.update(cx, |ui, _| ensure_remote_state(ui, provider).apply_error(&errors));
            }
        },
    );
}

fn open_selected_remote_folder(ui: &Entity<DestinationUiState>, provider: RemoteProvider, cx: &mut App) {
    let next = ui.update(cx, |ui, _| ensure_remote_state(ui, provider).prepare_open_selected());
    if let Some(folder) = next {
        load_remote_folder(ui, provider, folder.id, cx);
    }
}

/// Builds the OneDrive or Box `Upload folder` card (`BuildRemoteFolderCard` at `DestinationSettingsPageBuilder.cs:562-640`).
pub(crate) fn remote_folder_card(provider: RemoteProvider, ui: &Entity<DestinationUiState>) -> Card {
    let sel_row = Row::labeled(tr(s::DestinationSettings_Selected_folder), move |_, cx| {
        let text = selected_remote_folder_text(provider, &AppState::get(cx).uploaders);
        hint_line(text, cx).into_any_element()
    });

    let list_ui = ui.clone();
    let list_id: &'static str = match provider {
        RemoteProvider::OneDrive => "onedrive-folders-list",
        RemoteProvider::Box => "box-folders-list",
    };
    let list_row = Row::Custom(Rc::new(move |window, cx| {
        let state = list_ui.read(cx).remote_folders.get(provider.page_id());
        let (items, selected) = match state {
            Some(s) => (s.child_labels(), s.list_selected),
            None => (Vec::new(), None),
        };
        let pick_ui = list_ui.clone();
        let on_pick: ListIndexCallback = Rc::new(move |idx, cx| {
            let item = pick_ui.update(cx, |ui, cx| {
                let s = ensure_remote_state(ui, provider);
                s.list_selected = Some(idx);
                let item = s.children.get(idx).cloned();
                cx.notify();
                item
            });
            if let Some(item) = item {
                write_selected_remote_folder(provider, &mut AppState::get_mut(cx).uploaders, &item);
                cx.refresh_windows();
            }
        });
        settings_list_box(
            list_id,
            tr(s::DestinationSettings_Upload_folder).into(),
            items,
            selected,
            130.0,
            220.0,
            on_pick,
            window,
            cx,
        )
    }));

    let (refresh_ui, open_ui, back_ui, root_ui) = (ui.clone(), ui.clone(), ui.clone(), ui.clone());
    let buttons = Row::buttons(vec![
        (
            tr(s::DestinationSettings_Refresh).into(),
            Rc::new(move |_, cx| {
                let folder_id = refresh_ui.update(cx, |ui, _| ensure_remote_state(ui, provider).current().id.clone());
                load_remote_folder(&refresh_ui, provider, folder_id, cx);
            }),
        ),
        (
            tr(s::DestinationSettings_Open_folder).into(),
            Rc::new(move |_, cx| open_selected_remote_folder(&open_ui, provider, cx)),
        ),
        (
            tr(s::DestinationSettings_Back).into(),
            Rc::new(move |_, cx| {
                let prev = back_ui.update(cx, |ui, _| ensure_remote_state(ui, provider).prepare_back());
                if let Some(folder) = prev {
                    load_remote_folder(&back_ui, provider, folder.id, cx);
                }
            }),
        ),
        (
            tr(s::DestinationSettings_Root).into(),
            Rc::new(move |_, cx| {
                let root = root_ui.update(cx, |ui, _| ensure_remote_state(ui, provider).prepare_root(provider));
                write_selected_remote_folder(provider, &mut AppState::get_mut(cx).uploaders, &root);
                load_remote_folder(&root_ui, provider, root.id, cx);
            }),
        ),
    ]);

    let status_ui = ui.clone();
    let status_row = Row::labeled(tr(s::DestinationSettings_Browser_status), move |_, cx| {
        let text = status_ui
            .read(cx)
            .remote_folders
            .get(provider.page_id())
            .map(|s| s.status.clone())
            .unwrap_or_else(|| tr(s::DestinationSettings_Select_Refresh_to_load_folders).into());
        hint_line(text, cx).into_any_element()
    });

    Card::new(tr(s::DestinationSettings_Upload_folder), vec![sel_row, list_row, buttons, status_row])
}

/// One node inside the MEGA folder tree (`BuildMegaFolderTreeCard`).
#[derive(Clone, Debug)]
pub(crate) struct MegaTreeNode {
    pub id: u64,
    pub folder: MegaFolderInfo,
    pub expanded: bool,
    pub loaded: bool,
    pub loading: bool,
    pub children: Vec<u64>,
}

/// Flattened row rendered inside the MEGA `TreeView`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MegaVisibleRow {
    Folder { node_id: u64, parent_id: Option<u64>, depth: usize, expanded: bool, has_chevron: bool, label: String },
    Placeholder { parent_id: u64, depth: usize, label: &'static str },
}

impl MegaVisibleRow {
    pub(crate) fn node_id(&self) -> Option<u64> {
        match self {
            Self::Folder { node_id, .. } => Some(*node_id),
            Self::Placeholder { .. } => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Folder { label, .. } => label,
            Self::Placeholder { label, .. } => label,
        }
    }
}

/// Lazy MEGA folder tree state owned by [`DestinationUiState`].
#[derive(Clone, Debug)]
pub(crate) struct MegaTreeState {
    pub nodes: Vec<MegaTreeNode>,
    pub focused_node: Option<u64>,
}

impl Default for MegaTreeState {
    fn default() -> Self {
        Self {
            nodes: vec![MegaTreeNode {
                id: 0,
                folder: MegaFolderInfo::default(),
                expanded: false,
                loaded: false,
                loading: false,
                children: Vec::new(),
            }],
            focused_node: None,
        }
    }
}

pub(crate) fn mega_folder_label(folder: &MegaFolderInfo) -> String {
    if folder.name.trim().is_empty() {
        tr(s::DestinationSettings_Root_folder).into()
    } else {
        folder.name.clone()
    }
}

pub(crate) fn mega_is_selected(folder: &MegaFolderInfo, selected: &MegaFolderInfo) -> bool {
    let f_id = folder.id.trim();
    let s_id = selected.id.trim();
    (!f_id.is_empty() && f_id == s_id) || (f_id.is_empty() && s_id.is_empty())
}

impl MegaTreeState {
    pub(crate) fn node(&self, id: u64) -> Option<&MegaTreeNode> {
        self.nodes.get(id as usize)
    }

    fn node_mut(&mut self, id: u64) -> Option<&mut MegaTreeNode> {
        self.nodes.get_mut(id as usize)
    }

    /// Returns visible tree rows, including the disabled `…` child under an expanded unloaded node.
    pub(crate) fn visible_rows(&self) -> Vec<MegaVisibleRow> {
        let mut out = Vec::new();
        self.collect_rows(0, None, 0, &mut out);
        out
    }

    fn collect_rows(&self, node_id: u64, parent_id: Option<u64>, depth: usize, out: &mut Vec<MegaVisibleRow>) {
        let Some(node) = self.node(node_id) else { return };
        let has_chevron = !node.loaded || !node.children.is_empty();
        out.push(MegaVisibleRow::Folder {
            node_id: node.id,
            parent_id,
            depth,
            expanded: node.expanded,
            has_chevron,
            label: mega_folder_label(&node.folder),
        });
        if !node.expanded {
            return;
        }
        if !node.loaded {
            out.push(MegaVisibleRow::Placeholder { parent_id: node.id, depth: depth + 1, label: PLACEHOLDER_LABEL });
            return;
        }
        for &child_id in &node.children {
            self.collect_rows(child_id, Some(node.id), depth + 1, out);
        }
    }

    /// Expands `node_id` and returns `Some(folder)` when a lazy fetch should start.
    /// Keeps `loaded = false` with the `"…"` placeholder when disconnected or already loading.
    pub(crate) fn begin_expand(&mut self, node_id: u64, ready: bool) -> Option<MegaFolderInfo> {
        let node = self.node_mut(node_id)?;
        node.expanded = true;
        if node.loaded || node.loading || !ready {
            return None;
        }
        node.loading = true;
        Some(node.folder.clone())
    }

    pub(crate) fn collapse(&mut self, node_id: u64) {
        if let Some(node) = self.node_mut(node_id) {
            node.expanded = false;
        }
    }

    pub(crate) fn apply_loaded(&mut self, node_id: u64, folders: Vec<MegaFolderInfo>) {
        let mut child_ids = Vec::with_capacity(folders.len());
        for folder in folders {
            let id = self.nodes.len() as u64;
            self.nodes.push(MegaTreeNode {
                id,
                folder,
                expanded: false,
                loaded: false,
                loading: false,
                children: Vec::new(),
            });
            child_ids.push(id);
        }
        if let Some(node) = self.node_mut(node_id) {
            node.loading = false;
            node.loaded = true;
            node.children = child_ids;
        }
    }

    pub(crate) fn apply_error(&mut self, node_id: u64) {
        if let Some(node) = self.node_mut(node_id) {
            node.loading = false;
            node.loaded = false;
            node.children.clear();
        }
    }
}

fn toggle_mega_expand(ui: &Entity<DestinationUiState>, node_id: u64, expand: bool, cx: &mut App) {
    if !expand {
        ui.update(cx, |ui, cx| {
            ui.mega_tree.collapse(node_id);
            cx.notify();
        });
        cx.refresh_windows();
        return;
    }
    let config = &AppState::get(cx).uploaders;
    let ready = mega_ready_for_request(config);
    let (session_id, master_key) = (config.mega_session_id.clone(), config.mega_master_key.clone());
    let to_fetch = ui.update(cx, |ui, cx| {
        let res = ui.mega_tree.begin_expand(node_id, ready);
        cx.notify();
        res
    });
    cx.refresh_windows();
    let Some(folder) = to_fetch else { return };

    let parent_arg = (!folder.id.trim().is_empty()).then_some(folder.id);
    let (expected_gen, cancel) = ui.update(cx, |ui, _| {
        let entry = ui.requests.entry("mega-folders").or_default();
        (entry.0, entry.1.clone())
    });
    let job = sharex_uploaders::Job {
        proxy: crate::upload::job_proxy(&AppState::get(cx).config),
        cancel,
        ..Default::default()
    };
    let work = sharex_ui::large_stack::spawn("mega-folders", move || {
        mega::get_folders(&job, &session_id, &master_key, parent_arg.as_deref())
    });
    let ui_ref = ui.clone();
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            if !ui_ref.read(cx).is_current("mega-folders", expected_gen) || ui_ref.read(cx).closed() {
                return;
            }
            ui_ref.update(cx, |ui, cx| {
                match result {
                    Ok(Ok(folders)) => ui.mega_tree.apply_loaded(node_id, folders),
                    Ok(Err(e)) => {
                        log::warn!("reading a MEGA folder failed: {}", sharex_uploaders::http::log_line(&format!("{e:#}")));
                        ui.mega_tree.apply_error(node_id);
                    }
                    // The thread's own error is in the log already.
                    Err(_) => ui.mega_tree.apply_error(node_id),
                }
                cx.notify();
            });
            cx.refresh_windows();
        });
    })
    .detach();
}

fn select_mega_node(ui: &Entity<DestinationUiState>, node_id: u64, cx: &mut App) {
    let folder = ui.update(cx, |ui, cx| {
        ui.mega_tree.focused_node = Some(node_id);
        let folder = ui.mega_tree.node(node_id).map(|n| n.folder.clone());
        cx.notify();
        folder
    });
    if let Some(folder) = folder {
        AppState::get_mut(cx).uploaders.mega_selected_folder = folder;
        cx.refresh_windows();
    }
}

fn mega_tree_chevron(color: Rgba8, depth: usize, expanded: bool) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let scale = TREE_CHEVRON_SIZE / 20.0;
            let device = window.scale_factor();
            let short = (10.0 * scale * device).ceil() / device;
            let offset = (((TREE_CHEVRON_SIZE - short) / 2.0) * device).round() / device;
            let x = f32::from(bounds.origin.x);
            let h = f32::from(bounds.size.height);
            let y = f32::from(bounds.origin.y) + (((h - TREE_CHEVRON_SIZE) / 2.0) * device).round() / device;
            let pts = if expanded {
                TREE_CHEVRON_EXPANDED.map(|(px_x, px_y)| gpui::point(px(x + px_x * scale), px(y + offset + px_y * scale)))
            } else {
                TREE_CHEVRON_COLLAPSED.map(|(px_x, px_y)| gpui::point(px(x + offset + px_x * scale), px(y + px_y * scale)))
            };
            let mut path = gpui::PathBuilder::fill();
            path.add_polygon(&pts, true);
            if let Ok(path) = path.build() {
                window.paint_path(path, hsla(color));
            }
        },
    )
    .absolute()
    .left(px(TREE_CHEVRON_MARGIN + TREE_LEVEL_INDENT * depth as f32))
    .top_0()
    .bottom_0()
    .w(px(TREE_CHEVRON_SIZE))
}

/// Builds the MEGA `Upload folder` tree card (`BuildMegaFolderTreeCard` at `DestinationSettingsPageBuilder.cs:475-560`).
pub(crate) fn mega_folder_card(ui: &Entity<DestinationUiState>) -> Card {
    let sel_row = Row::labeled(tr(s::DestinationSettings_Selected_folder), move |_, cx| {
        let text = mega_folder_label(&AppState::get(cx).uploaders.mega_selected_folder);
        hint_line(text, cx).into_any_element()
    });

    let tree_ui = ui.clone();
    let tree_row = Row::Custom(Rc::new(move |window, cx| {
        let p = Theme::get(cx).palette.clone();
        let scroll = sharex_ui::focus::keyed_scroll("mega-folder-tree", window, cx);
        let focus = sharex_ui::focus::list_focus("mega-folder-tree", window, cx);
        let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
        let list_focused = focus.is_focused(window);
        let selected_folder = AppState::get(cx).uploaders.mega_selected_folder.clone();
        let rows = tree_ui.read(cx).mega_tree.visible_rows();
        let focused_node = tree_ui.read(cx).mega_tree.focused_node;

        let active_idx = focused_node
            .and_then(|nid| rows.iter().position(|r| r.node_id() == Some(nid)))
            .or_else(|| {
                rows.iter().position(|r| match r {
                    MegaVisibleRow::Folder { node_id, .. } => tree_ui
                        .read(cx)
                        .mega_tree
                        .node(*node_id)
                        .is_some_and(|n| mega_is_selected(&n.folder, &selected_folder)),
                    MegaVisibleRow::Placeholder { .. } => false,
                })
            });

        let pointer_keys: Vec<String> = rows
            .iter()
            .filter_map(|r| r.node_id().map(|id| format!("mega-node-{id}")))
            .collect();
        let pointer = sharex_ui::list_item::pointer(
            "mega-folder-tree",
            move |key| pointer_keys.iter().any(|k| k == key),
            window,
            cx,
        );
        let brushes = p.tree_view_item();

        let selectable_indices: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter_map(|(idx, r)| r.node_id().map(|_| idx))
            .collect();

        let ui_key_pick = tree_ui.clone();
        let scroll_pick = scroll.clone();
        let on_list_pick = move |row_idx: usize, _: &mut gpui::Window, cx: &mut App| {
            scroll_pick.scroll_to_item(row_idx);
            if let Some(node_id) = ui_key_pick.read(cx).mega_tree.visible_rows().get(row_idx).and_then(MegaVisibleRow::node_id) {
                select_mega_node(&ui_key_pick, node_id, cx);
            }
        };

        let ui_tree_keys = tree_ui.clone();
        let rows_for_keys = rows.clone();
        let scroll_keys = scroll.clone();
        let tree_keys = move |e: &gpui::KeyDownEvent, _: &mut gpui::Window, cx: &mut App| {
            let key = e.keystroke.key.as_str();
            let Some(cur) = active_idx.and_then(|i| rows_for_keys.get(i)) else { return };
            let MegaVisibleRow::Folder { node_id, parent_id, expanded, has_chevron, .. } = cur else { return };
            let (node_id, parent_id, expanded, has_chevron) = (*node_id, *parent_id, *expanded, *has_chevron);
            match key {
                "down" => {
                    if let Some(next_idx) = selectable_indices.iter().copied().find(|&i| Some(i) > active_idx) {
                        scroll_keys.scroll_to_item(next_idx);
                        if let Some(next_id) = rows_for_keys.get(next_idx).and_then(MegaVisibleRow::node_id) {
                            select_mega_node(&ui_tree_keys, next_id, cx);
                        }
                        cx.stop_propagation();
                    }
                }
                "up" => {
                    if let Some(prev_idx) = selectable_indices.iter().copied().rfind(|&i| Some(i) < active_idx) {
                        scroll_keys.scroll_to_item(prev_idx);
                        if let Some(prev_id) = rows_for_keys.get(prev_idx).and_then(MegaVisibleRow::node_id) {
                            select_mega_node(&ui_tree_keys, prev_id, cx);
                        }
                        cx.stop_propagation();
                    }
                }
                "right" if has_chevron => {
                    if !expanded {
                        toggle_mega_expand(&ui_tree_keys, node_id, true, cx);
                    } else if let Some(next_idx) = selectable_indices.iter().copied().find(|&i| Some(i) > active_idx) {
                        scroll_keys.scroll_to_item(next_idx);
                        if let Some(next_id) = rows_for_keys.get(next_idx).and_then(MegaVisibleRow::node_id) {
                            select_mega_node(&ui_tree_keys, next_id, cx);
                        }
                    }
                    cx.stop_propagation();
                }
                "left" => {
                    if expanded && has_chevron {
                        toggle_mega_expand(&ui_tree_keys, node_id, false, cx);
                    } else if let Some(pid) = parent_id {
                        if let Some(p_idx) = rows_for_keys.iter().position(|r| r.node_id() == Some(pid)) {
                            scroll_keys.scroll_to_item(p_idx);
                        }
                        select_mega_node(&ui_tree_keys, pid, cx);
                    }
                    cx.stop_propagation();
                }
                "enter" if has_chevron => {
                    toggle_mega_expand(&ui_tree_keys, node_id, !expanded, cx);
                    cx.stop_propagation();
                }
                _ => {}
            }
        };

        let container = div()
            .id("mega-folder-tree")
            .role(gpui::Role::Tree)
            .aria_label(SharedString::from(tr(s::DestinationSettings_Upload_folder)))
            .min_h(px(180.0))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .rounded(px(4.0))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .bg(hsla(p.background_main))
            .flex()
            .flex_col()
            .p(px(4.0))
            .on_key_down(tree_keys);

        let mut tree = sharex_ui::focus::list_keys(
            container,
            &focus,
            rows.len(),
            active_idx,
            sharex_ui::focus::ListKind::Tree,
            on_list_pick,
        );

        for (row_idx, row) in rows.iter().enumerate() {
            match row {
                MegaVisibleRow::Placeholder { depth, label, .. } => {
                    let indent = TREE_CHEVRON_COLUMN + TREE_LEVEL_INDENT * *depth as f32;
                    let item = div()
                        .id(("mega-placeholder", row_idx))
                        .min_h(px(MEGA_TREE_ROW_MIN_HEIGHT))
                        .flex()
                        .items_center()
                        .pl(px(indent))
                        .pr(px(8.0))
                        .text_color(hsla(p.text_disabled))
                        .child(SharedString::from(*label));
                    tree = tree.child(item);
                }
                MegaVisibleRow::Folder { node_id, depth, expanded, has_chevron, label, .. } => {
                    let node_id = *node_id;
                    let expanded = *expanded;
                    let has_chevron = *has_chevron;
                    let indent = TREE_CHEVRON_COLUMN + TREE_LEVEL_INDENT * *depth as f32;
                    let is_selected = tree_ui
                        .read(cx)
                        .mega_tree
                        .node(node_id)
                        .is_some_and(|n| mega_is_selected(&n.folder, &selected_folder));
                    let keyboard_here = Some(row_idx) == active_idx;
                    let item_key = SharedString::from(format!("mega-node-{node_id}"));

                    let ui_expand = tree_ui.clone();
                    let ui_collapse = tree_ui.clone();
                    let ui_pick = tree_ui.clone();

                    let mut tree_item = div()
                        .id(item_key.clone())
                        .role(gpui::Role::TreeItem)
                        .aria_label(SharedString::from(label.clone()))
                        .aria_selected(is_selected)
                        .when(has_chevron, |d| {
                            d.aria_expanded(expanded)
                                .on_a11y_action(gpui::AccessibleAction::Expand, move |_, _, cx| {
                                    toggle_mega_expand(&ui_expand, node_id, true, cx);
                                })
                                .on_a11y_action(gpui::AccessibleAction::Collapse, move |_, _, cx| {
                                    toggle_mega_expand(&ui_collapse, node_id, false, cx);
                                })
                        })
                        .when(list_focused && keyboard_here, |d| d.aria_active_descendant());

                    tree_item = sharex_ui::focus::list_item(tree_item)
                        .min_h(px(MEGA_TREE_ROW_MIN_HEIGHT))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .relative()
                        .my(px(1.0))
                        .map(|el| {
                            sharex_ui::list_item::item(
                                el.px(px(2.0)).py(px(2.0)),
                                &brushes,
                                is_selected,
                                item_key.clone(),
                                &pointer,
                                window,
                                cx,
                            )
                        })
                        .when(is_selected, |el| {
                            el.child(div().absolute().inset_0().rounded(px(4.0)).scaled_border(1.0).border_color(hsla(p.accent_border)))
                        })
                        .when(has_chevron, |el| {
                            let ui_btn = tree_ui.clone();
                            let ui_down = tree_ui.clone();
                            let focus_chevron = focus.clone();
                            el.child(mega_tree_chevron(p.text_strong, *depth, expanded)).child(
                                div()
                                    .id(("mega-chevron", node_id as usize))
                                    .absolute()
                                    .left(px(TREE_CHEVRON_MARGIN + TREE_LEVEL_INDENT * *depth as f32))
                                    .top_0()
                                    .bottom_0()
                                    .w(px(TREE_CHEVRON_SIZE))
                                    .flex()
                                    .items_center()
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        window.prevent_default();
                                        sharex_ui::focus::list_clicked(&focus_chevron, row_idx, active_idx, window, cx);
                                        ui_down.update(cx, |ui, cx| {
                                            ui.mega_tree.focused_node = Some(node_id);
                                            cx.notify();
                                        });
                                    })
                                    .on_click(move |_, _, cx| {
                                        toggle_mega_expand(&ui_btn, node_id, !expanded, cx);
                                    }),
                            )
                        })
                        .child(div().w(px(indent)).flex_none())
                        .child(
                            div()
                                .flex_1()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hsla(if is_selected { p.accent_foreground } else { p.text }))
                                .child(SharedString::from(label.clone())),
                        )
                        .when(ring && keyboard_here, |el| el.child(sharex_ui::combo::focus_ring(&p)));

                    tree = tree.child(sharex_ui::focus::select_on_press(
                        tree_item,
                        &focus,
                        row_idx,
                        active_idx,
                        move |_, cx| select_mega_node(&ui_pick, node_id, cx),
                    ));
                }
            }
        }

        tree.child(div().flex_none().h(px(0.0)))
            .vertical_scroll_bar_inside_border(&scroll, 1.0, cx)
            .into_any_element()
    }));

    Card::new(tr(s::DestinationSettings_Upload_folder), vec![sel_row, tree_row])
}

/// Returns any provider-specific card for `page_id` shown between `accounts::card` and generic `Settings`.
pub(crate) fn provider_card(page_id: &'static str, ui: &Entity<DestinationUiState>) -> Option<Card> {
    match page_id {
        "imgur" => Some(imgur_albums_card(ui)),
        "onedrive" => Some(remote_folder_card(RemoteProvider::OneDrive, ui)),
        "box" => Some(remote_folder_card(RemoteProvider::Box, ui)),
        "mega" => Some(mega_folder_card(ui)),
        _ => None,
    }
}
