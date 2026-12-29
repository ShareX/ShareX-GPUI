//! The Remote storage browser (`ShareX.Tools/Tools/RemoteStorageBrowser/RemoteStorageBrowserWindow.axaml`): the
//! files of the Amazon S3 bucket and the FTP, FTPS and SFTP accounts, listed one folder at a time, with download,
//! upload (also by dropping files), new folder, rename, delete, view and the file's URL. The list's state is
//! [`model`]; the storage is `sharex_uploaders::remote_storage`, called off the UI thread.

pub mod model;

use sharex_core::files::file_name;
use crate::state::AppState;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, Context, Entity, ExternalPaths, FocusHandle, FontWeight, Global,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowHandle,
};
use model::{BrowserModel, Commands, SortColumn};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::controls::button_frame;
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use sharex_ui::message_box::{Buttons, DialogResult, Icon, MessageBox};
use sharex_ui::{hsla, icon, Theme};
use sharex_uploaders::remote_storage::{RemoteStorageError, RemoteStorageItem, RemoteStorageProvider};
use sharex_uploaders::Job;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use sharex_ui::text_undo::SetText as _;

type Provider = Arc<dyn RemoteStorageProvider>;

/// The open window.
#[derive(Default)]
struct OpenRemoteStorageBrowser(Option<WindowHandle<RemoteStorageBrowserWindow>>);
impl Global for OpenRemoteStorageBrowser {}

/// The C# `TrimEnd('.', '…')` of a menu text used as a title.
fn trim_ellipsis(text: &str) -> &str {
    text.trim_end_matches(['.', '…'])
}

/// `TaskHelpers.OpenRemoteStorageBrowser`: a provider for the Amazon S3 settings when they are valid, and one per
/// valid FTP account, upload allowed unless uploads are disabled; with none, a box says so.
pub fn open(cx: &mut App) {
    // This window uploads without a task, so it checks this itself.
    let allow_upload = !crate::upload::uploads_disabled(cx);
    let state = AppState::get(cx);
    let config = &state.uploaders;
    let options = sharex_uploaders::remote::TransferOptions { known_hosts: state.paths.sftp_known_hosts_file(), ..Default::default() };
    let mut providers: Vec<Provider> = Vec::new();
    if sharex_uploaders::s3::is_valid_s3_remote_storage(&config.amazon_s3_settings) {
        providers.push(Arc::from(sharex_uploaders::remote_storage::s3_provider(config.amazon_s3_settings.clone(), allow_upload)));
    }
    for account in config.ftp_account_list.iter().filter(|a| crate::destination_pages::is_valid_ftp_remote_storage_account(a)) {
        providers.push(Arc::from(sharex_uploaders::remote_storage::ftp_provider(account.clone(), options.clone(), allow_upload)));
    }
    if providers.is_empty() {
        let caption = format!("ShareX - {}", trim_ellipsis(tr(m::MainMenuBuilder_RemoteStorageBrowser)));
        let mb = MessageBox::new(tr(m::TaskHelpers_RemoteStorageNotConfigured), caption, Buttons::Ok).icon(Icon::Information);
        sharex_ui::message_box::show_over_active(mb, |_, _, _| {}, cx);
        return;
    }
    show(providers, cx);
}

/// `ToolsIntegration.ShowRemoteStorageBrowserWindow`: a new window over `providers` (the open one closes first).
pub fn show(providers: Vec<Provider>, cx: &mut App) {
    cx.default_global::<OpenRemoteStorageBrowser>();
    if let Some(handle) = cx.global_mut::<OpenRemoteStorageBrowser>().0.take() {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    // A request while the window is opening replaces it once it is open, as a request to an open one does.
    let replacement = providers.clone();
    let Some(opening) = sharex_ui::single_window::begin_with("remote storage browser", cx, move |_: &WindowHandle<RemoteStorageBrowserWindow>, cx| show(replacement, cx)) else {
        return;
    };
    let proxy = crate::upload::job_proxy(&AppState::get(cx).config);
    // 1000 x 650, at least 760 x 480, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(1000.0), px(650.0)), cx);
    let title = SharedString::from(tr(t::RemoteStorageBrowser_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(760.0), px(480.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so that a second request closes this one.
        cx.global_mut::<OpenRemoteStorageBrowser>().0 = window.window_handle().downcast::<RemoteStorageBrowserWindow>();
        cx.new(|cx| RemoteStorageBrowserWindow::new(providers, proxy, window, cx))
    });
    opening.when_open(opened, cx, |opened, cx| match opened {
        Ok(handle) => {
            let _ = handle.update(cx, |this, window, cx| this.browse(this.provider().root_path(), window, cx));
        }
        Err(e) => log::error!("opening the remote storage browser failed: {e:#}"),
    });
}

pub struct RemoteStorageBrowserWindow {
    providers: Vec<Provider>,
    provider: usize,
    model: BrowserModel,
    location: Entity<InputState>,
    search: Entity<InputState>,
    proxy: Option<sharex_uploaders::ProxySettings>,
    /// The running call's cancel (`_operationCancellation`), set when the window closes.
    cancel: Arc<AtomicBool>,
    combo_open: bool,
    menu: Option<(Point<Pixels>, Entity<FlyoutMenu>)>,
    drag_over: bool,
    list_scroll: gpui::UniformListScrollHandle,
    list_focus: FocusHandle,
    /// The window, for the menu's commands.
    handle: gpui::AnyWindowHandle,
    /// When the window opened, for the progress bar's animation.
    opened: std::time::Instant,
    _subscriptions: Vec<gpui::Subscription>,
}

impl RemoteStorageBrowserWindow {
    fn new(providers: Vec<Provider>, proxy: Option<sharex_uploaders::ProxySettings>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let location = cx.new(|cx| InputState::new(window, cx));
        let search = cx.new(|cx| InputState::new(window, cx));
        let mut subscriptions = vec![cx.subscribe_in(&search, window, |this: &mut Self, state, e: &InputEvent, _, cx| {
            if matches!(e, InputEvent::Change) {
                let text = state.read(cx).value().to_string();
                this.model.set_search_text(text);
                cx.notify();
            }
        })];
        // `OnClosed`: the running call is cancelled.
        let cancel = Arc::new(AtomicBool::new(false));
        let on_close = cancel.clone();
        subscriptions.push(cx.on_release(move |_, _| on_close.store(true, Ordering::Relaxed)));
        let root = providers[0].root_path();
        let mut this = Self {
            providers,
            provider: 0,
            model: BrowserModel { current_path: root, ..Default::default() },
            location,
            search,
            proxy,
            cancel,
            combo_open: false,
            menu: None,
            drag_over: false,
            list_scroll: gpui::UniformListScrollHandle::new(),
            list_focus: cx.focus_handle(),
            handle: window.window_handle(),
            opened: std::time::Instant::now(),
            _subscriptions: subscriptions,
        };
        this.update_location(window, cx);
        this
    }

    fn provider(&self) -> Provider {
        self.providers[self.provider].clone()
    }

    fn job(&self) -> Job {
        Job { proxy: self.proxy.clone(), cancel: self.cancel.clone(), ..Default::default() }
    }

    fn selected_url(&self) -> Option<String> {
        self.model.selected_item().filter(|i| !i.is_folder).and_then(|i| self.provider().url(i))
    }

    fn commands(&self) -> Commands {
        let provider = self.provider();
        let has_parent = provider.parent_path(&self.model.current_path).is_some();
        Commands::of(&self.model, provider.capabilities(), has_parent, self.selected_url().as_deref())
    }

    /// `UpdateLocation`.
    fn update_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.provider().display_path(&self.model.current_path);
        self.location.set_text(text, window, cx);
    }

    fn set_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.read(cx).value() != text {
            let text = text.to_string();
            self.search.set_text(text, window, cx);
        }
    }

    /// `RunOperationAsync`: one call at a time, off the UI thread, the list disabled meanwhile. On success the status
    /// line shows `success`, then `done` runs; a failure shows the error and "Operation failed."; a cancel does nothing.
    fn run<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        operation: impl FnOnce(&dyn RemoteStorageProvider, &Job) -> Result<T, RemoteStorageError> + Send + 'static,
        success: Option<String>,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.model.busy || self.cancel.load(Ordering::Relaxed) {
            return;
        }
        self.model.busy = true;
        self.menu = None;
        cx.notify();
        let provider = self.provider();
        let job = self.job();
        let work = sharex_ui::large_stack::spawn("remote-storage", move || operation(provider.as_ref(), &job));
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.model.busy = false;
                let failure = match result {
                    Ok(Ok(value)) => {
                        if let Some(status) = success {
                            this.model.status_text = status;
                        }
                        done(this, value, window, cx);
                        None
                    }
                    Ok(Err(RemoteStorageError::Cancelled)) => None,
                    Ok(Err(e)) => Some(e.to_string()),
                    Err(e) => Some(e.to_string()),
                };
                if let Some(message) = failure {
                    log::warn!("Remote storage operation failed: {message}");
                    this.model.status_text = tr(t::RemoteStorageBrowser_OperationFailed).to_string();
                    // `RunOperationAsync` shows the error from inside the operation, with `MessageBox.Show`, which
                    // returns only when the box closes: until then the window stays busy (the veil with the failure,
                    // every button off).
                    this.model.busy = true;
                    let entity = cx.entity().downgrade();
                    let mb = MessageBox::new(message, tr(t::RemoteStorageBrowser_Title), Buttons::Ok).icon(Icon::Error);
                    sharex_ui::message_box::show(
                        mb,
                        Some(window),
                        move |_, _, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                this.model.busy = false;
                                cx.notify();
                            });
                        },
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `ShowError`.
    fn show_error(&self, message: String, window: &mut Window, cx: &mut App) {
        let mb = MessageBox::new(message, tr(t::RemoteStorageBrowser_Title), Buttons::Ok).icon(Icon::Error);
        sharex_ui::message_box::show(mb, Some(window), |_, _, _| {}, cx);
    }

    /// `BrowseAsync`.
    fn browse(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let provider_index = self.provider;
        self.model.status_text = tr(t::RemoteStorageBrowser_Loading).to_string();
        let listed = path.clone();
        self.run(window, cx, move |p, job| p.items(job, &listed), None, move |this, items, window, cx| {
            // Another provider was chosen meanwhile.
            if this.provider != provider_index {
                return;
            }
            this.model.set_listing(path, items);
            let search = this.model.search_text.clone();
            this.set_search(&search, window, cx);
            this.update_location(window, cx);
        });
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.model.current_path.clone();
        self.browse(path, window, cx);
    }

    /// `ChangeProviderAsync`.
    fn change_provider(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.combo_open = false;
        if index == self.provider || index >= self.providers.len() || self.model.busy {
            cx.notify();
            return;
        }
        self.provider = index;
        let root = self.provider().root_path();
        self.model.reset(root.clone());
        self.set_search("", window, cx);
        self.update_location(window, cx);
        self.browse(root, window, cx);
    }

    fn go_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = self.provider().parent_path(&self.model.current_path) {
            self.browse(parent, window, cx);
        }
    }

    fn open_folder(&mut self, item: &RemoteStorageItem, window: &mut Window, cx: &mut Context<Self>) {
        if item.is_folder {
            self.browse(item.path.clone(), window, cx);
        }
    }

    fn select(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if self.model.selected != index {
            self.model.selected = index;
            cx.notify();
        }
    }

    /// `OnUploadClick`: the files picked, uploaded into the current folder.
    fn pick_upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.commands().upload {
            return;
        }
        self.menu = None;
        let options = sharex_ui::open_dialog::OpenOptions::file().title(tr(t::RemoteStorageBrowser_SelectFilesToUpload)).multiple(true);
        let picked = sharex_ui::open_dialog::prompt_for_paths(options, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(paths) = picked.await {
                let _ = this.update_in(cx, |this, window, cx| this.upload(paths, window, cx));
            }
        })
        .detach();
    }

    /// `UploadAsync`: each file in turn, then the folder again.
    fn upload(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_file()).collect();
        if files.is_empty() || !self.commands().upload {
            return;
        }
        let target = self.model.current_path.clone();
        let status = tr(t::RemoteStorageBrowser_UploadedFiles).replace("{0}", &files.len().to_string());
        let folder = target.clone();
        self.run(
            window,
            cx,
            move |p, job| {
                for file in &files {
                    sharex_uploaders::remote_storage::check_cancelled(job)?;
                    let name = file_name(file);
                    let data = sharex_uploaders::UploadData::from_file(file).map_err(|e| RemoteStorageError::Failed(e.to_string()))?;
                    p.upload(job, &folder, &name, &data)?;
                }
                Ok(())
            },
            Some(status),
            move |this, (), window, cx| this.browse(target, window, cx),
        );
    }

    /// `OnCreateFolderClick`: the name asked in an input box.
    fn ask_create_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.commands().create_folder {
            return;
        }
        self.menu = None;
        let title = trim_ellipsis(tr(t::RemoteStorageBrowser_CreateFolder));
        let view = cx.entity().downgrade();
        let handle = window.window_handle();
        let asked_in = self.model.current_path.clone();
        crate::upload_dialogs::show_input_box(title, tr(t::RemoteStorageBrowser_NewFolder), title, tr(t::RemoteStorageBrowser_Cancel), move |name, cx| {
            if let Some(name) = name {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        // The box does not block the window: the name is for the folder it was asked in.
                        if this.model.current_path == asked_in {
                            this.create_folder(name.trim().to_string(), window, cx);
                        }
                    });
                });
            }
        }, cx);
    }

    /// `CreateFolderAsync`.
    fn create_folder(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if name.trim().is_empty() {
            return;
        }
        if self.model.name_exists(&name, None) {
            self.show_error(tr(t::RemoteStorageBrowser_NameAlreadyExists).replace("{0}", &name), window, cx);
            return;
        }
        let target = self.model.current_path.clone();
        let folder = target.clone();
        let status = tr(t::RemoteStorageBrowser_CreatedFolder).replace("{0}", &name);
        self.run(window, cx, move |p, job| p.create_folder(job, &folder, &name), Some(status), move |this, (), window, cx| this.browse(target, window, cx));
    }

    /// `OnRenameClick`.
    fn ask_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.model.selected_item().cloned().filter(|_| self.commands().rename) else { return };
        self.menu = None;
        let title = trim_ellipsis(tr(t::RemoteStorageBrowser_Rename));
        let view = cx.entity().downgrade();
        let handle = window.window_handle();
        let asked_in = self.model.current_path.clone();
        crate::upload_dialogs::show_input_box(title, &item.name.clone(), title, tr(t::RemoteStorageBrowser_Cancel), move |name, cx| {
            if let Some(name) = name {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        // The box does not block the window: the item must still be in the folder shown.
                        if this.model.current_path == asked_in {
                            this.rename(item, name.trim().to_string(), window, cx);
                        }
                    });
                });
            }
        }, cx);
    }

    /// `RenameAsync`.
    fn rename(&mut self, item: RemoteStorageItem, new_name: String, window: &mut Window, cx: &mut Context<Self>) {
        if new_name.trim().is_empty() || new_name == item.name {
            return;
        }
        if self.model.name_exists(&new_name, Some(&item.path)) {
            self.show_error(tr(t::RemoteStorageBrowser_NameAlreadyExists).replace("{0}", &new_name), window, cx);
            return;
        }
        let target = self.model.current_path.clone();
        let status = tr(t::RemoteStorageBrowser_Renamed).replace("{0}", &item.name).replace("{1}", &new_name);
        self.run(window, cx, move |p, job| p.rename(job, &item, &new_name), Some(status), move |this, (), window, cx| this.browse(target, window, cx));
    }

    /// `OnDeleteClick`: asked first; a folder with something in it is asked about again, No the default.
    fn ask_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.model.selected_item().cloned().filter(|_| self.commands().delete) else { return };
        self.menu = None;
        let prompt = if item.is_folder { tr(t::RemoteStorageBrowser_DeleteFolderConfirmation) } else { tr(t::RemoteStorageBrowser_DeleteFileConfirmation) };
        let title = trim_ellipsis(tr(t::RemoteStorageBrowser_Delete)).to_string();
        let mb = MessageBox::new(prompt.replace("{0}", &item.name), title.clone(), Buttons::YesNo).icon(Icon::Question);
        let view = cx.entity().downgrade();
        let handle = window.window_handle();
        sharex_ui::message_box::show(mb, Some(window), move |answer, _, cx| {
            if answer != DialogResult::Yes {
                return;
            }
            let _ = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if !item.is_folder {
                        this.delete(item, window, cx);
                        return;
                    }
                    let folder = item.clone();
                    this.run(window, cx, move |p, job| p.has_children(job, &folder), None, move |this, has_children, window, cx| {
                        if !has_children {
                            this.delete(item, window, cx);
                            return;
                        }
                        let warning = tr(t::RemoteStorageBrowser_DeleteNonEmptyFolderConfirmation).replace("{0}", &item.name);
                        let mb = MessageBox::new(warning, title, Buttons::YesNo).icon(Icon::Warning).default_button(1);
                        let view = cx.entity().downgrade();
                        let handle = window.window_handle();
                        sharex_ui::message_box::show(mb, Some(window), move |answer, _, cx| {
                            if answer == DialogResult::Yes {
                                let _ = handle.update(cx, |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| this.delete(item, window, cx));
                                });
                            }
                        }, cx);
                    });
                });
            });
        }, cx);
    }

    /// `DeleteAsync`.
    fn delete(&mut self, item: RemoteStorageItem, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.model.current_path.clone();
        let status = tr(t::RemoteStorageBrowser_Deleted).replace("{0}", &item.name);
        self.run(window, cx, move |p, job| p.delete(job, &item), Some(status), move |this, (), window, cx| this.browse(target, window, cx));
    }

    /// `DownloadSelectedAsync`: saved where the user says; a failed download leaves no file behind.
    fn download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.model.selected_item().cloned().filter(|_| self.commands().download) else { return };
        self.menu = None;
        // `FilePickerSaveOptions { Title = SaveDownloadedFile, FileTypeChoices = [FilePickerFileTypes.All] }`.
        let types = vec![sharex_ui::open_dialog::all_files()];
        let directory = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
        let title = tr(t::RemoteStorageBrowser_SaveDownloadedFile);
        let picked = sharex_ui::save_dialog::prompt_for_new_path_titled(&directory, Some(&item.name), &types, Some(title), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let status = tr(t::RemoteStorageBrowser_Downloaded).replace("{0}", &item.name);
                let target = path.clone();
                this.run(
                    window,
                    cx,
                    move |p, job| {
                        download_to(&target, |file| p.download(job, &item, file))?;
                        // The storage may hold files that others put there, so the saved file is marked as a
                        // download, with the item's public URL when it has one.
                        sharex_core::files::mark_downloaded(&target, p.url(&item).as_deref());
                        Ok(())
                    },
                    Some(status),
                    |_, (), _, _| {},
                );
            });
        })
        .detach();
    }

    /// `ViewSelectedAsync`: an image read into memory and shown in the image viewer.
    fn view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.model.selected_item().cloned().filter(|_| self.commands().view) else { return };
        self.menu = None;
        let status = tr(t::RemoteStorageBrowser_Downloaded).replace("{0}", &item.name);
        let name = item.name.clone();
        self.run(
            window,
            cx,
            // Decoded on the operation's thread too: a large photo takes a while.
            move |p, job| {
                let mut data = Vec::new();
                p.download(job, &item, &mut data)?;
                if data.is_empty() {
                    return Ok(None);
                }
                Ok(match sharex_imaging::load_image_from_memory(&data) {
                    Ok(image) => Some(Arc::new(image)),
                    Err(e) => {
                        log::warn!("the remote image {} could not be decoded: {e:#}", item.name);
                        None
                    }
                })
            },
            Some(status),
            move |_, image, _, cx| {
                if let Some(image) = image {
                    crate::image_viewer::show_image(image, Some(name), cx);
                }
            },
        );
    }

    /// `OnOpenUrlClick`.
    fn open_url(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if let Some(url) = self.selected_url().filter(|u| !u.trim().is_empty()) {
            sharex_core::shell::open_url(&url);
        }
        cx.notify();
    }

    /// `OnCopyUrlClick`.
    fn copy_url(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if let Some(url) = self.selected_url().filter(|u| !u.trim().is_empty())
            && let Err(e) = sharex_core::clipboard::copy_text(&url)
        {
            log::warn!("copying the URL failed: {e:#}");
        }
        cx.notify();
    }

    /// `OnItemDoubleTapped`: a folder opens, an image shows.
    fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.model.selected_item().cloned() {
            Some(item) if item.is_folder => self.open_folder(&item, window, cx),
            Some(_) if self.commands().view => self.view(window, cx),
            _ => {}
        }
    }

    /// `OnFileListKeyDown`: Enter opens a folder, Delete deletes.
    fn on_list_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // As the main window's list; the C# window's menu needs the mouse.
        if sharex_ui::keys::opens_menu(&e.keystroke) {
            self.open_menu(sharex_ui::list_item::menu_place(&self.list_scroll, self.model.selected, self.model.items.len()), cx);
            return cx.stop_propagation();
        }
        match sharex_ui::keys::key_name(&e.keystroke) {
            "enter" => {
                if let Some(item) = self.model.selected_item().cloned().filter(|i| i.is_folder) {
                    self.open_folder(&item, window, cx);
                    cx.stop_propagation();
                }
            }
            "delete" if self.commands().delete => {
                self.ask_delete(window, cx);
                cx.stop_propagation();
            }
            "up" | "down" | "home" | "end" => {
                let count = self.model.items.len();
                if count == 0 {
                    return;
                }
                let current = self.model.selected;
                let next = match e.keystroke.key.as_str() {
                    "up" => current.map_or(0, |i| i.saturating_sub(1)),
                    "down" => current.map_or(0, |i| (i + 1).min(count - 1)),
                    "home" => 0,
                    _ => count - 1,
                };
                self.select(Some(next), cx);
                self.list_scroll.scroll_to_item(next, gpui::ScrollStrategy::Nearest);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// The list's `ContextMenu`, its entries shown as `OnContextMenuOpened` decides.
    fn open_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let commands = self.commands();
        let view = cx.entity().downgrade();
        let handle = self.handle;
        let item = |label: &'static str, action: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let view = view.clone();
            FlyoutEntry::item(label, "", move |cx: &mut App| {
                let view = view.clone();
                // After the menu's own click, so a box it opens has this window as its owner.
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = view.update(cx, |this, cx| action(this, window, cx));
                    });
                });
            })
        };
        let mut entries = Vec::new();
        if commands.download {
            entries.push(item(tr(t::RemoteStorageBrowser_Download), Self::download));
        }
        if commands.upload {
            entries.push(item(tr(t::RemoteStorageBrowser_Upload), Self::pick_upload));
        }
        if commands.create_folder {
            entries.push(item(tr(t::RemoteStorageBrowser_CreateFolder), Self::ask_create_folder));
        }
        if !entries.is_empty() && (commands.rename || commands.delete) {
            entries.push(FlyoutEntry::Separator);
        }
        if commands.rename {
            entries.push(item(tr(t::RemoteStorageBrowser_Rename), Self::ask_rename));
        }
        if commands.delete {
            entries.push(item(tr(t::RemoteStorageBrowser_Delete), Self::ask_delete));
        }
        if !entries.is_empty() && (commands.view || commands.use_url) {
            entries.push(FlyoutEntry::Separator);
        }
        if commands.view {
            entries.push(item(tr(t::RemoteStorageBrowser_View), Self::view));
        }
        if commands.use_url {
            entries.push(item(tr(t::RemoteStorageBrowser_OpenUrl), |this, _, cx| this.open_url(cx)));
            entries.push(item(tr(t::RemoteStorageBrowser_CopyUrl), |this, _, cx| this.copy_url(cx)));
        }
        if entries.is_empty() {
            return;
        }
        let close = cx.entity().downgrade();
        let menu = cx.new(|_| {
            FlyoutMenu::context(
                "remote-storage-menu",
                move |_| entries.clone(),
                move |_, cx| {
                    let _ = close.update(cx, |v, cx| {
                        v.menu = None;
                        cx.notify();
                    });
                },
            )
        });
        self.menu = Some((position, menu));
        cx.notify();
    }
}

/// Saves what `download` writes as `target`. It goes to a file beside it first, so that a download that fails leaves the
/// file it was going to replace as it was.
fn download_to(target: &std::path::Path, download: impl FnOnce(&mut std::fs::File) -> Result<(), RemoteStorageError>) -> Result<(), RemoteStorageError> {
    let failed = |e: std::io::Error| RemoteStorageError::Failed(e.to_string());
    let mut partial = target.as_os_str().to_owned();
    partial.push(format!(".{}.part", std::process::id()));
    let partial = PathBuf::from(partial);
    let mut file = std::fs::File::create(&partial).map_err(failed)?;
    let result = download(&mut file);
    drop(file);
    let result = result.and_then(|()| sharex_files::rename(&partial, target).map_err(failed));
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

/// The icon size of a `Button.toolbar-button` (`ControlStyles.axaml`: `FontSize="18"`).
const TOOLBAR_ICON_SIZE: f32 = 18.0;

/// A `Button.toolbar-button` (at least 38 x 34, padding 9,5) with an icon and, for the `auto-width` ones, its label.
fn toolbar_button(id: &'static str, icon_key: &'static str, label: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(button_frame(id, p, false, !enabled), label)
        .min_w(px(38.0))
        .min_h(px(34.0))
        .px(px(9.0))
        .py(px(5.0))
        .flex()
        .items_center()
        .justify_center()
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, enabled, p).rest))
        .when(enabled, |d| d.cursor_pointer())
        // `Button.toolbar-button` is FontSize 18, which its `IconPresenter` takes; the label keeps the 13px TextBlock style.
        .child(sharex_ui::fields::icon_label_sized(
            TOOLBAR_ICON_SIZE,
            sharex_ui::form::text_block_line_scaled(13.0),
            7.0,
            |size| sharex_ui::controls::button_icon(icon_key, size, false, enabled, p),
            sharex_ui::rounded_text::rounded_text(label),
        ))
}

/// The `34,*,140,190` columns 8 apart, of the heading and of every row.
fn columns(icon_cell: AnyElement, name: AnyElement, size: AnyElement, modified: AnyElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        // The `IconPresenter` stretches across its 34px column and draws its glyph in the middle.
        .child(div().w(px(34.0)).flex_none().flex().items_center().justify_center().child(icon_cell))
        .child(div().flex_1().min_w_0().child(name))
        .child(div().w(px(140.0)).flex_none().child(size))
        .child(div().w(px(190.0)).flex_none().child(modified))
}

impl RemoteStorageBrowserWindow {
    /// The top panel: Provider, Create folder and Upload; Location, Up, Refresh and the search.
    fn header(&self, commands: Commands, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let idle = !self.model.busy;
        let label = |text: &'static str| div().flex_none().font_weight(FontWeight::NORMAL).child(text);
        let first = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(label(tr(t::RemoteStorageBrowser_Provider)))
            .child(div().flex_1().min_w_0().child(self.provider_combo(idle, p, window, cx)))
            .child(toolbar_button("rs-create-folder", i::FOLDER_ADD, tr(t::RemoteStorageBrowser_CreateFolder), commands.create_folder, p)
                .on_click(cx.listener(|this, _, window, cx| this.ask_create_folder(window, cx))))
            .child(toolbar_button("rs-upload", i::UPLOAD, tr(t::RemoteStorageBrowser_Upload), commands.upload, p)
                .on_click(cx.listener(|this, _, window, cx| this.pick_upload(window, cx))));
        let location = sharex_ui::fields::text_box(p)
            .flex_1()
            .min_w_0()
            .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(&self.location, cx), true, p))
            .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(
                sharex_ui::a11y::text_input(Input::new(&self.location).appearance(false).px_0(), tr(t::RemoteStorageBrowser_Location)).readonly(true),
                &self.location,
            )));
        let search = sharex_ui::fields::text_box_with(idle, p)
            .w(px(250.0))
            .flex_none()
            .relative()
            .pl(px(32.0))
            .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(&self.search, cx), idle, p))
            .child(div().absolute().left(px(10.0)).top_0().bottom_0().flex().items_center().child(icon(i::SEARCH, 16.0, p.text)))
            .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(
                sharex_ui::a11y::text_input(Input::new(&self.search).appearance(false).px_0(), tr(t::RemoteStorageBrowser_SearchCurrentFolder)).disabled(!idle),
                &self.search,
            )))
            .children(sharex_ui::fields::watermark(&self.search, tr(t::RemoteStorageBrowser_SearchCurrentFolder), 32.0, cx));
        let second = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(label(tr(t::RemoteStorageBrowser_Location)))
            .child(location)
            .child(self.icon_button("rs-up", i::ARROW_UP, tr(t::RemoteStorageBrowser_Up), commands.go_up, Self::go_up, cx))
            .child(self.icon_button("rs-refresh", i::REFRESH, tr(t::RemoteStorageBrowser_Refresh), idle, Self::refresh, cx))
            .child(search);
        div()
            .flex_none()
            .bg(hsla(p.background_panel))
            .scaled_border_b(1.0)
            .border_color(hsla(p.border))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(first)
            .child(second)
    }

    /// A `Button.toolbar-button` with only an icon and its tooltip (Up, Refresh).
    fn icon_button(&self, id: &'static str, key: &'static str, tip: &'static str, enabled: bool, action: fn(&mut Self, &mut Window, &mut Context<Self>), cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        sharex_ui::controls::IconButton::new(id, key).size(40.0).height(34.0).icon_size(TOOLBAR_ICON_SIZE).disabled(!enabled).tooltip(tip).on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| {
                if !this.model.busy {
                    action(this, window, cx);
                }
            });
        })
    }

    fn provider_combo(&self, enabled: bool, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = "rs-provider";
        let open = self.combo_open && enabled;
        let items: Vec<SharedString> = self.providers.iter().map(|p| SharedString::from(p.display_name())).collect();
        let selected = self.provider;
        let text = items.get(selected).cloned().unwrap_or_default();
        let hover = hsla(p.control_background_hover);
        let select = {
            let entity = cx.entity().downgrade();
            std::rc::Rc::new(move |index: usize, window: &mut Window, cx: &mut App| {
                let _ = entity.update(cx, |this, cx| this.change_provider(index, window, cx));
            })
        };
        let set_open = sharex_ui::fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            this.combo_open = open;
            cx.notify();
        });
        let nav = combo::state(id, window, cx);
        let keys = ComboKeys::new(open, items.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let trigger = div()
            .id(id)
            .w_full()
            .h(px(40.0))
            .pl(px(7.0))
            .pr(px(5.0))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .bg(hsla(if enabled { p.control_background } else { p.control_background_disabled }))
            .when(enabled && !open, |d| d.hover(move |s| s.bg(hover)).cursor_pointer())
            .text_color(hsla(if enabled { p.text } else { p.text_secondary }))
            .child(div().flex_1().min_w_0().whitespace_nowrap().overflow_hidden().child(text))
            .child(icon(i::CHEVRON_DOWN, 20.0, p.text))
            .on_click(cx.listener(move |this, _, _, cx| {
                if enabled {
                    this.combo_open = !this.combo_open;
                    cx.notify();
                }
            }));
        let trigger = sharex_ui::a11y::name(combo::keyboard(trigger, &nav, keys, p, window, cx), tr(t::RemoteStorageBrowser_Provider));
        let list_keys = nav.read(cx).list();
        let width = f32::from(window.viewport_size().width) - 400.0;
        div()
            .relative()
            .w_full()
            .child(trigger)
            .when(open, |d| {
                let list = sharex_ui::form::combo_list_weighted((id, 1usize), items, selected, width.max(200.0), list_keys, FontWeight::NORMAL, p, move |i, w, cx| select(i, w, cx));
                sharex_ui::combo::with_drop_down(d, list, 2)
            })
            .into_any_element()
    }

    /// The column headings: Name, Size and Modified, the sorted one with its arrow.
    fn heading(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let idle = !self.model.busy;
        let arrow = if self.model.sort_descending { i::ARROW_DOWN } else { i::ARROW_UP };
        let heading = |id: &'static str, text: &'static str, column: SortColumn, cx: &mut Context<Self>| -> AnyElement {
            let sorted = self.model.sort_column == column;
            sharex_ui::a11y::button(div().id(id), text)
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(idle, |d| d.cursor_pointer())
                .text_color(hsla(p.text_secondary))
                .font_weight(FontWeight::NORMAL)
                .child(text)
                .when(sorted, |d| d.child(icon(arrow, 14.0, p.text_secondary)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.model.busy {
                        this.model.sort_by(column);
                        cx.notify();
                    }
                }))
                .into_any_element()
        };
        let name = heading("rs-sort-name", tr(t::RemoteStorageBrowser_Name), SortColumn::Name, cx);
        let size = heading("rs-sort-size", tr(t::RemoteStorageBrowser_Size), SortColumn::Size, cx);
        let modified = heading("rs-sort-modified", tr(t::RemoteStorageBrowser_Modified), SortColumn::Modified, cx);
        div()
            .flex_none()
            .h(px(38.0))
            .px(px(10.0))
            .bg(hsla(p.background_panel))
            .scaled_border_b(1.0)
            .border_color(hsla(p.border))
            .flex()
            .items_center()
            .child(columns(div().into_any_element(), name, size, modified).w_full())
    }

    /// One item's row.
    fn row(&self, index: usize, brushes: &sharex_theme::ListItemBrushes, pointer: &Entity<sharex_ui::list_item::ListPointer>, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let idle = !self.model.busy;
        let Some(item) = self.model.items.get(index) else { return div().into_any_element() };
        let is_selected = self.model.selected == Some(index);
        let key = SharedString::from(index.to_string());
        let text = if is_selected { p.accent_foreground } else { p.text };
        let icon_key = if item.is_folder { i::FOLDER } else if model::is_image(item) { i::FILE_IMAGE } else { i::FILE };
        let cell = |s: String| div().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::NORMAL).text_color(hsla(text)).child(s).into_any_element();
        div()
            .id(("rs-item", index))
            .relative()
            .w_full()
            .px(px(10.0))
            .py(px(8.0))
            // The TextBlocks' line as Avalonia rounds it (18px for 13px text at 100%), so a row is 34px high.
            .line_height(px(sharex_ui::form::text_block_line_scaled(13.0)))
            .map(|d| {
                if is_selected {
                    sharex_ui::list_item::track(d.bg(sharex_ui::accent_gradient(p)), key, pointer)
                        .child(div().absolute().inset_0().scaled_border(1.0).border_color(hsla(p.accent_border)))
                } else if idle {
                    sharex_ui::list_item::item(d, brushes, false, key, pointer, window, cx)
                } else {
                    d
                }
            })
            .child(columns(icon(icon_key, 17.0, if is_selected { p.accent_foreground } else { p.text_secondary }).on_accent(is_selected).into_any_element(), cell(item.name.clone()), cell(model::size_text(item)), cell(model::modified_text(item))))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                if this.model.busy {
                    return;
                }
                window.focus(&this.list_focus, cx);
                this.select(Some(index), cx);
                if e.click_count == 2 {
                    this.activate(window, cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                if this.model.busy {
                    return;
                }
                window.focus(&this.list_focus, cx);
                this.select(Some(index), cx);
                this.open_menu(e.position, cx);
                cx.stop_propagation();
            }))
        .into_any_element()
    }

    /// The items; only the rows in view are built, as a folder can hold thousands.
    fn rows(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.model.items.len();
        let brushes = crate::clipboard_viewer_window::list_box_item_brushes(p);
        let pointer = sharex_ui::list_item::pointer("rs-items", |k| k.parse::<usize>().is_ok_and(|i| i < count), window, cx);
        let (row_pointer, row_palette) = (pointer.clone(), p.clone());
        let list = gpui::uniform_list(
            "rs-item-rows",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| range.map(|index| this.row(index, &brushes, &row_pointer, &row_palette, window, cx)).collect::<Vec<_>>()),
        )
        .track_scroll(&self.list_scroll)
        .size_full();
        let list = sharex_ui::scroll_bar::reserve(list, &self.list_scroll, cx);
        sharex_ui::a11y::list_box(div().id("rs-items"), count)
            .track_focus(&self.list_focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if !this.model.busy {
                    this.on_list_key(e, window, cx)
                }
            }))
            .map(|d| sharex_ui::scroll_bar::page_keys(d, &self.list_scroll))
            .size_full()
            .relative()
            .child(list)
            .child(sharex_ui::list_item::exit_tracker(&pointer))
            .child(sharex_ui::scroll_bar::vertical(&self.list_scroll))
    }

    /// The list panel: headings, rows, and over them the empty notice, the drop notice or the busy veil.
    fn list_panel(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let empty = self.model.empty_message();
        let can_drop = self.commands().upload;
        let body = div()
            .id("rs-list-area")
            .flex_1()
            .min_h_0()
            .relative()
            .child(self.rows(p, window, cx))
            // A right click on the empty part of the list opens the menu with no item selected.
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                if !this.model.busy {
                    this.select(None, cx);
                    this.open_menu(e.position, cx);
                }
            }))
            .on_file_drop_exit(cx.listener(|this, _, _, cx| {
                if this.drag_over {
                    this.drag_over = false;
                    cx.notify();
                }
            }))
            .on_drag_move::<ExternalPaths>(cx.listener(move |this, e: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
                let over = can_drop && e.bounds.contains(&e.event.position);
                if this.drag_over != over {
                    this.drag_over = over;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.drag_over = false;
                if this.commands().upload {
                    this.upload(paths.paths().to_vec(), window, cx);
                }
                cx.notify();
            }))
            .when_some(empty, |d, message| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(10.0))
                        .child(icon(i::FOLDER_OPEN, 48.0, p.text_secondary))
                        .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(message)),
                )
            })
            .when(self.drag_over, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset(px(8.0))
                        .bg(hsla(p.background_panel))
                        .opacity(0.96)
                        .rounded(px(8.0))
                        .scaled_border(2.0)
                        .border_color(hsla(p.accent_border))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(10.0))
                        .child(icon(i::UPLOAD, 42.0, p.accent_icon))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(t::RemoteStorageBrowser_DropFilesToUpload))),
                )
            })
            .when(self.model.busy, |d| {
                d.child(
                    div()
                        .id("rs-busy")
                        .absolute()
                        .inset_0()
                        .bg(hsla(Rgba8 { r: 0, g: 0, b: 0, a: 0x66 }))
                        .occlude()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(12.0))
                        .child(sharex_ui::progress::indeterminate_bar_width(self.opened.elapsed(), 220.0, 4.0, p, window))
                        .child(div().text_color(gpui::white()).child(self.model.status_text.clone())),
                )
            });
        div()
            .flex_1()
            .min_h_0()
            .m(px(12.0))
            .flex()
            .flex_col()
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .overflow_hidden()
            .child(self.heading(p, cx))
            .child(body)
    }
}

impl Render for RemoteStorageBrowserWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let commands = self.commands();
        let menu = self.menu.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            // The app's TextBlock style: 13px semibold in the theme's font and line height.
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(hsla(p.background_main))
            .text_color(hsla(p.text))
            .child(self.header(commands, &p, window, cx))
            .child(self.list_panel(&p, window, cx))
            .child(
                div()
                    .flex_none()
                    .bg(hsla(p.background_panel))
                    .scaled_border_t(1.0)
                    .border_color(hsla(p.border))
                    .px(px(12.0))
                    .py(px(7.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(hsla(p.text_secondary))
                    .child(self.model.status_text.clone()),
            )
            .when_some(menu, |d, (position, menu)| {
                let view = cx.entity().downgrade();
                d.child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::ContextMenu, move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify();
                    });
                }))
                .child(sharex_ui::dismiss::popup(gpui::anchored().position(position).snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(3))
            })
            .children(sharex_ui::message_box::owner_blocker(window.window_handle(), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn a_failed_download_leaves_the_file_it_would_replace() {
        let dir = crate::test_support::temp_dir("remote-download");
        let target = dir.join("photo.png");
        std::fs::write(&target, b"old").unwrap();
        let failed = download_to(&target, |file| {
            file.write_all(b"half").unwrap();
            Err(RemoteStorageError::Cancelled)
        });
        assert_eq!(failed, Err(RemoteStorageError::Cancelled));
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        let saved = download_to(&target, |file| {
            file.write_all(b"new").unwrap();
            Ok(())
        });
        assert_eq!(saved, Ok(()));
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no partial file stays behind");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
