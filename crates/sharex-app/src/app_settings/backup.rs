//! The Export and import card of the Settings page (`ApplicationSettingsWindow`'s `ExportAndImport` section): which
//! parts to export, and the Export, Import and Reset settings buttons. The files and the settings they hold are
//! `crate::settings_transfer`.

use crate::message_box::{Buttons, DialogResult, Icon, MessageBox};
use crate::settings_transfer as transfer;
use crate::state::AppState;
use gpui::{div, px, App, IntoElement, ParentElement, Styled, Window};
use sharex_core::settings::transfer::ARCHIVE_EXTENSION;
use sharex_l10n::{main as m, tr};
use sharex_ui::settings::{settings_button_with, Card, Row};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// `ExportSettings` and `ExportHistory`: both on, as in the view model.
struct ExportOptions {
    settings: bool,
    history: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self { settings: true, history: true }
    }
}

impl gpui::Global for ExportOptions {}

/// `StatusMessage` and `IsBusy`: the banner's text, when the export or import that is running began, and when the
/// window was made (its `ProgressBar`'s animation runs from then, shown or not).
#[derive(Default)]
struct Status {
    text: String,
    busy_since: Option<Instant>,
    clock: Option<Instant>,
}

impl gpui::Global for Status {}

impl Status {
    /// `IsBusy = true; StatusMessage = ...` when an export or import starts.
    fn begin(&mut self, text: String, now: Instant) {
        self.text = text;
        self.busy_since = Some(now);
    }

    /// The result, and `IsBusy = false` (`finally`).
    fn finish(&mut self, text: String) {
        self.text = text;
        self.busy_since = None;
    }

    /// A new window starts with an empty banner, not the last one's result; an export or import still running from the
    /// last window shows on.
    fn window_opened(&mut self, now: Instant) {
        self.clock = Some(now);
        if !self.is_busy() {
            self.text.clear();
        }
    }

    fn is_busy(&self) -> bool {
        self.busy_since.is_some()
    }


    /// Where the bar's loop is at `now` while busy: the time since the window was made, as the C# bar's animation
    /// has been running since then, or since the start of the export or import when that isn't known.
    fn bar_elapsed(&self, now: Instant) -> Option<Duration> {
        self.busy_since.map(|start| now.saturating_duration_since(self.clock.unwrap_or(start)))
    }
}

/// The Application settings window was made, with a view model of its own: the banner is empty and both parts to export
/// are ticked, and the busy bar's loop is timed from now.
pub fn window_opened(cx: &mut App) {
    cx.set_global(ExportOptions::default());
    cx.default_global::<Status>().window_opened(Instant::now());
}

/// `CanExport`: not busy, and Settings or History ticked.
fn can_export(busy: bool, settings: bool, history: bool) -> bool {
    !busy && (settings || history)
}

/// Import and Reset settings (`IsEnabled="{Binding !IsBusy}"`).
fn can_import_or_reset(busy: bool) -> bool {
    !busy
}

fn options(cx: &App) -> (bool, bool) {
    cx.try_global::<ExportOptions>().map_or((true, true), |o| (o.settings, o.history))
}

/// Shows `text` in the banner, and the window as no longer busy.
fn set_status(text: String, cx: &mut App) {
    cx.default_global::<Status>().finish(text);
    cx.refresh_windows();
}

/// Shows `text` in the banner with the busy bar, and greys the card's buttons until [`set_status`].
fn set_busy(text: String, cx: &mut App) {
    cx.default_global::<Status>().begin(text, Instant::now());
    cx.refresh_windows();
}

fn is_busy(cx: &App) -> bool {
    cx.try_global::<Status>().is_some_and(Status::is_busy)
}

/// The window's status banner text (`StatusMessage`): the result of the last export, import or reset.
pub fn status(cx: &App) -> String {
    cx.try_global::<Status>().map(|s| s.text.clone()).unwrap_or_default()
}

/// How long the running export or import has taken, while one runs (`IsBusy`), for the banner's bar.
pub fn busy(cx: &App) -> Option<Duration> {
    cx.try_global::<Status>().and_then(|s| s.bar_elapsed(Instant::now()))
}

/// The Export and import card (`StackPanel Spacing="6"`).
pub fn card() -> Card {
    Card::new(
        tr(m::ApplicationSettingsWindow_ExportAndImport),
        vec![
            Row::Hint(tr(m::ApplicationSettingsWindow_DoNotShareAnExportedBackupItCanContainPrivateInformationSuchAsAccountDetailsAndUploadHistory).into()),
            Row::Hint(tr(m::SettingsTransfer_SecretsNotIncluded).into()),
            // Settings and History side by side (`StackPanel Orientation="Horizontal" Spacing="8"`).
            Row::Custom(Rc::new(|_window: &mut Window, cx: &mut App| {
                let p = sharex_ui::Theme::get(cx).palette.clone();
                let (settings, history) = options(cx);
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(sharex_ui::form::check_box("export-settings", tr(m::ApplicationSettingsWindow_Settings), settings, true, &p, |v, window, cx| {
                        cx.default_global::<ExportOptions>().settings = v;
                        window.refresh();
                    }))
                    .child(sharex_ui::form::check_box("export-history", tr(m::ApplicationSettingsWindow_History), history, true, &p, |v, window, cx| {
                        cx.default_global::<ExportOptions>().history = v;
                        window.refresh();
                    }))
                    .into_any_element()
            }))
            .search_text([tr(m::ApplicationSettingsWindow_Settings), tr(m::ApplicationSettingsWindow_History)]),
            // Export is enabled while there is something to export and nothing runs (`CanExport`), Import and Reset
            // while nothing runs (`!IsBusy`). The buttons' `StackPanel Spacing="5"`.
            Row::Custom(Rc::new(|_window: &mut Window, cx: &mut App| {
                let theme = sharex_ui::Theme::get(cx);
                let (p, d) = (theme.palette.clone(), theme.density.clone());
                let (settings, history) = options(cx);
                let busy = is_busy(cx);
                div()
                    .flex()
                    .gap(px(5.0))
                    .child(settings_button_with("backup-export", tr(m::ApplicationSettingsWindow_Export), can_export(busy, settings, history), &p, &d, |_, cx| export(cx)))
                    .child(settings_button_with("backup-import", tr(m::ApplicationSettingsWindow_Import), can_import_or_reset(busy), &p, &d, |_, cx| import(cx)))
                    .child(settings_button_with("backup-reset", tr(m::ApplicationSettingsWindow_ResetSettings), can_import_or_reset(busy), &p, &d, reset))
                    .into_any_element()
            }))
            .search_text([tr(m::ApplicationSettingsWindow_Export), tr(m::ApplicationSettingsWindow_Import), tr(m::ApplicationSettingsWindow_ResetSettings)]),
        ],
    )
    .spacing(6.0)
}

/// An error box over the active window, as `MessageBox.Show(..., SettingManager_ErrorTitle, OK, Error)`.
fn show_error(body: String, cx: &mut App) {
    crate::message_box::show_over_active(error_box(body), |_, _, _| {}, cx);
}

fn error_box(body: String) -> MessageBox {
    MessageBox::new(body, tr(m::SettingManager_ErrorTitle), Buttons::Ok).icon(Icon::Error)
}

/// `ResetAsync`'s question (`MessageBoxButtons.YesNo`, `MessageBoxIcon.Exclamation`), with the line on what Reset keeps.
fn reset_box() -> MessageBox {
    MessageBox::new(
        format!("{}\n{}", tr(m::ApplicationSettingsForm_btnResetSettings_Click_WouldYouLikeToResetShareXSettings), tr(m::SettingsTransfer_ResetKeepsDestinations)),
        format!("ShareX - {}", tr(m::Confirmation)),
        Buttons::YesNo,
    )
    .icon(Icon::Warning)
}

fn start_directory() -> PathBuf {
    dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default()
}

/// `ShareX-<version>-<machine>-backup.sxb`.
fn suggested_name() -> String {
    let machine = sharex_core::sys::machine_name();
    let machine: String = machine.to_lowercase().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let machine = if machine.is_empty() { String::new() } else { format!("{machine}-") };
    format!("ShareX-{}-{machine}backup.{ARCHIVE_EXTENSION}", sharex_core::settings::SHAREX_VERSION)
}

/// `OnExportClick` and `ExportAsync`: saves the settings first (`SettingManager.SaveAllSettings`), asks where to
/// put the backup, and writes it off the UI thread.
fn export(cx: &mut App) {
    let (settings, history) = options(cx);
    if !can_export(is_busy(cx), settings, history) {
        return;
    }
    AppState::get_mut(cx).save();
    let entries = if settings {
        match transfer::export_entries(AppState::get(cx)) {
            Ok(entries) => entries,
            Err(e) => {
                log::error!("export failed: {e}");
                set_status(tr(m::ApplicationSettingsWindow_BackupExportFailed).to_string(), cx);
                return show_error(tr(m::SettingManager_ExportBackupError).replace("{0}", &e.to_string()), cx);
            }
        }
    } else {
        Vec::new()
    };
    let history_db = history.then(|| AppState::get(cx).paths.history_file());
    // `FileTypeChoices`: ShareX backup, then All (`FilePickerFileTypes.All`).
    let types = [sharex_ui::save_dialog::FileType::new(tr(m::ApplicationSettingsWindow_ShareXBackup), &[ARCHIVE_EXTENSION]), sharex_ui::open_dialog::all_files()];
    let receiver = sharex_ui::save_dialog::prompt_for_new_path(&start_directory(), Some(&suggested_name()), &types, cx);
    cx.spawn(async move |cx| {
        let path = match receiver.await {
            Ok(Ok(Some(path))) => path,
            Ok(Err(e)) => {
                log::warn!("the export save dialog failed: {e:#}");
                return;
            }
            _ => return,
        };
        cx.update(|cx| set_busy(tr(m::ApplicationSettingsWindow_ExportingBackup).to_string(), cx));
        let target = path.clone();
        // The history is copied and the archive compressed here, not on the UI thread.
        let result = sharex_ui::large_stack::spawn("settings-transfer", move || transfer::export_archive(&target, entries, history_db.as_deref()))
            .await
            .map_err(|e| sharex_core::settings::transfer::TransferError::from(std::io::Error::from(e)))
            .and_then(|r| r);
        cx.update(|cx| match result {
            Ok(()) => set_status(tr(m::ApplicationSettingsWindow_BackupExportedTo).replace("{0}", &path.to_string_lossy()), cx),
            Err(e) => {
                log::error!("export failed: {e}");
                set_status(tr(m::ApplicationSettingsWindow_BackupExportFailed).to_string(), cx);
                show_error(tr(m::SettingManager_ExportBackupError).replace("{0}", &e.to_string()), cx);
            }
        });
    })
    .detach();
}

/// `OnImportClick` and `ImportAsync`: picks a backup, reads and checks all of it off the UI thread, and only then
/// replaces the settings.
fn import(cx: &mut App) {
    if !can_import_or_reset(is_busy(cx)) {
        return;
    }
    let receiver = sharex_ui::open_dialog::prompt_for_path(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::backup_types()).title(tr(m::ApplicationSettingsWindow_ImportShareXBackup)), cx);
    cx.spawn(async move |cx| {
        let Some(path) = receiver.await else { return };
        if !path.is_file() {
            return;
        }
        cx.update(|cx| set_busy(tr(m::ApplicationSettingsWindow_ImportingBackup).to_string(), cx));
        let source = path.clone();
        let prepared = sharex_ui::large_stack::spawn("settings-transfer", move || transfer::prepare_import(&source))
            .await
            .map_err(|e| sharex_core::settings::transfer::TransferError::from(std::io::Error::from(e)))
            .and_then(|r| r);
        cx.update(|cx| {
            let secrets = AppState::get(cx).secrets.clone();
            let result = prepared.and_then(|prepared| transfer::apply_import(AppState::get_mut(cx), prepared, secrets.as_ref()));
            match result {
                Ok(outcome) => {
                    reload(cx);
                    set_status(done_message(tr(m::ApplicationSettingsWindow_BackupImportedFrom).replace("{0}", &path.to_string_lossy()), &outcome), cx);
                }
                Err(e) => {
                    log::warn!("import of {} failed: {e}", path.display());
                    set_status(tr(m::ApplicationSettingsWindow_BackupImportFailed).to_string(), cx);
                    show_error(tr(m::SettingManager_ImportBackupError).replace("{0}", &e.to_string()), cx);
                }
            }
        });
    })
    .detach();
}

/// `ResetAsync`: asks first (`MessageBoxButtons.YesNo`), then resets.
fn reset(window: &mut Window, cx: &mut App) {
    if !can_import_or_reset(is_busy(cx)) {
        return;
    }
    crate::message_box::show(
        reset_box(),
        Some(window),
        |answer, _, cx| {
            if answer != DialogResult::Yes {
                return;
            }
            match transfer::reset(AppState::get_mut(cx)) {
                Ok(outcome) => {
                    reload(cx);
                    let first = format!("{} {}", tr(m::ApplicationSettingsWindow_SettingsReset), tr(m::SettingsTransfer_ResetKeepsDestinations));
                    set_status(done_message(first, &outcome), cx);
                }
                Err(e) => {
                    log::error!("reset failed: {e}");
                    set_status(e.to_string(), cx);
                    show_error(e.to_string(), cx);
                }
            }
        },
        cx,
    );
}

/// The status after an import or reset: what was done, where the old files went, and what is left to do.
fn done_message(first: String, outcome: &transfer::Outcome) -> String {
    let mut lines = vec![first];
    if let Some(folder) = &outcome.backup {
        lines.push(tr(m::SettingsTransfer_SettingsBackedUpTo).replace("{0}", &folder.to_string_lossy()));
    }
    if outcome.history_skipped {
        lines.push(tr(m::SettingsTransfer_HistoryNotImported).to_string());
    }
    if !outcome.default_account_instances.is_empty() {
        lines.push(tr(m::SettingsTransfer_ResetDefaultAccount).replace("{0}", &outcome.default_account_instances.join(", ")));
    }
    if !outcome.needs_credentials.is_empty() {
        lines.push(tr(m::SettingsTransfer_NeedsCredentials).replace("{0}", &outcome.needs_credentials.join(", ")));
    }
    lines.join("\n")
}

/// What `LanguageHelper.ChangeLanguage`, `Reload` and `UpdateApplicationAsync` do after the settings were replaced:
/// the language, the theme, the hotkeys and the main window follow the new settings, the personal folder box
/// shows what `PersonalPath.cfg` says, and the window goes back to its first page (`Reload` makes the navigation
/// again and selects its first item).
fn reload(cx: &mut App) {
    crate::apply_language(cx);
    crate::apply_theme(cx);
    crate::hotkeys::register_all(cx);
    // `ReloadCoreAsync` runs `UpdateWatchFolders` too.
    crate::watch_folders::sync(cx);
    // `ReloadCoreAsync` runs `UpdateHotkeysAsync`, which warns about the hotkeys that failed again.
    crate::hotkeys::show_failed(cx);
    crate::load_recent_colors(cx);
    // An open Image effects window loads the presets again rather than writing its own back.
    crate::image_effects_window::presets_changed();
    crate::custom_uploader_settings::reload(cx);
    crate::main_window::refresh(cx);
    super::set_personal_path_text(sharex_core::paths::read_personal_path_config(&sharex_core::paths::personal_path_config_file()), cx);
    super::select_first_page(cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod message_box_tests {
    use super::*;

    #[test]
    fn an_import_error_is_an_ok_box_with_the_error_icon() {
        let mb = error_box("bad archive".into());
        assert_eq!((mb.text.as_str(), mb.caption.as_str(), mb.buttons, mb.icon), ("bad archive", tr(m::SettingManager_ErrorTitle), Buttons::Ok, Icon::Error));
    }

    #[test]
    fn reset_asks_yes_or_no_with_yes_as_the_default() {
        let mb = reset_box();
        assert_eq!((mb.buttons, mb.icon, mb.default_index()), (Buttons::YesNo, Icon::Warning, 0));
        assert_eq!(mb.caption, format!("ShareX - {}", tr(m::Confirmation)));
        assert!(mb.text.starts_with(tr(m::ApplicationSettingsForm_btnResetSettings_Click_WouldYouLikeToResetShareXSettings)), "{}", mb.text);
        // The question says that destinations and their stored credentials are kept (#454).
        assert!(mb.text.ends_with(tr(m::SettingsTransfer_ResetKeepsDestinations)), "{}", mb.text);
        // Escape and the close button do nothing: the question needs an answer.
        assert_eq!(crate::message_box::close_answer(mb.buttons), None);
    }

    #[test]
    fn an_export_or_import_is_busy_until_its_result_and_greys_the_buttons() {
        let start = Instant::now();
        let mut status = Status::default();
        assert!(!status.is_busy());
        assert!(can_export(status.is_busy(), true, true) && can_import_or_reset(status.is_busy()));

        status.begin("Importing backup...".into(), start);
        assert!(status.is_busy());
        assert_eq!(status.text, "Importing backup...");
        // `CanExport` and `!IsBusy`: all three buttons are greyed while it runs.
        assert!(!can_export(status.is_busy(), true, true));
        assert!(!can_import_or_reset(status.is_busy()));

        status.finish("Backup imported from x".into());
        assert!(!status.is_busy());
        assert_eq!(status.text, "Backup imported from x");
        assert!(can_export(status.is_busy(), true, false) && can_import_or_reset(status.is_busy()));
        // Nothing to export still greys Export alone.
        assert!(!can_export(false, false, false));
    }

    #[test]
    fn a_new_window_does_not_show_the_last_ones_result() {
        let now = Instant::now();
        let mut status = Status::default();
        status.finish("Backup exported to x".into());
        status.window_opened(now);
        assert_eq!(status.text, "");
        // One still running shows on in the window opened meanwhile.
        status.begin("Exporting backup...".into(), now);
        status.window_opened(now);
        assert_eq!(status.text, "Exporting backup...");
    }

    #[test]
    fn the_bar_runs_from_when_the_window_was_made_and_only_while_busy() {
        let opened = Instant::now();
        let mut status = Status { clock: Some(opened), ..Status::default() };
        assert_eq!(status.bar_elapsed(opened + Duration::from_secs(5)), None);
        status.begin("Exporting backup...".into(), opened + Duration::from_secs(3));
        assert_eq!(status.bar_elapsed(opened + Duration::from_millis(3250)), Some(Duration::from_millis(3250)));
        status.finish("done".into());
        assert_eq!(status.bar_elapsed(opened + Duration::from_secs(4)), None);
        // Without the window's time, from the start of the work.
        let mut status = Status::default();
        status.begin("Importing backup...".into(), opened);
        assert_eq!(status.bar_elapsed(opened + Duration::from_millis(40)), Some(Duration::from_millis(40)));
    }

    #[test]
    fn a_transfer_gets_more_stack_than_a_gcd_worker_has() {
        // 2 MB of locals: four times the 512 KB a GCD worker thread has.
        let mut task = std::pin::pin!(sharex_ui::large_stack::spawn("settings-transfer", || {
            let locals = [7u8; 2 * 1024 * 1024];
            std::hint::black_box(&locals)[12_345]
        }));
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        let byte = loop {
            if let std::task::Poll::Ready(out) = task.as_mut().poll(&mut cx) {
                break out;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(byte.unwrap(), 7);
    }
}
