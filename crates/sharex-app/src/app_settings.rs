//! The Application settings window (`ApplicationSettingsWindow.axaml`).

mod backup;
pub mod clipboard_formats;
mod integration;
pub mod spacing;

use crate::message_box::{Buttons, Icon, MessageBox};
use crate::state::AppState;
use gpui::{App, SharedString};
use sharex_core::text::enum_description;
use sharex_core::*;
use sharex_icons::app as i;
use sharex_l10n::{helpers as h, main as m, tr};
use sharex_ui::settings::{Card, NumberSpec, Page, Row};
use serde_json::Value;

macro_rules! check {
    ($label:expr, $($field:ident).+) => {
        Row::check(tr($label), |cx| AppState::get(cx).config.$($field).+, |v, cx| AppState::get_mut(cx).config.$($field).+ = v)
    };
}

fn other_check(label: sharex_l10n::Key, path: &'static str, default: bool) -> Row {
    Row::check(tr(label), move |cx| AppState::get(cx).config.other_bool(path, default), move |v, cx| AppState::get_mut(cx).config.set_other(path, Value::Bool(v)))
}

/// A number box in Application settings. C#'s `NumericUpDown`s there set no `Increment`, so they take Avalonia's default of
/// `1.0m`, and 150 stepped up shows `151.0` ([`Row::default_increment`], #1371). They are bound to view-model
/// properties that return the setting, which replaces the box's value after a step ([`Row::read_back`]). Every number
/// row of this page is made here.
fn number(label: impl Into<SharedString>, min: f64, max: f64, get: impl Fn(&App) -> f64 + 'static, set: impl Fn(f64, &mut App) + 'static) -> Row {
    Row::number(label, min, max, get, set).default_increment().read_back()
}

fn other_number(label: sharex_l10n::Key, path: &'static str, min: f64, max: f64, default: i64) -> Row {
    number(tr(label), min, max, move |cx| AppState::get(cx).config.other_i64(path, default) as f64, move |v, cx| {
        AppState::get_mut(cx).config.set_other(path, Value::from(v as i64))
    })
}

fn other_text(label: sharex_l10n::Key, path: &'static str) -> Row {
    Row::text(tr(label), move |cx| AppState::get(cx).config.other_str(path), move |v, cx| AppState::get_mut(cx).config.set_other(path, Value::String(v)))
}

fn enum_names(type_name: &str, names: &[&'static str]) -> Vec<SharedString> {
    names.iter().map(|n| SharedString::from(enum_description(type_name, n))).collect()
}

/// A combo box over a `named_enum!` field.
macro_rules! enum_combo {
    ($label:expr, $ty:ident, $($field:ident).+) => {{
        let names: Vec<&'static str> = $ty::ALL.iter().map(|v| v.name()).collect();
        Row::combo(
            tr($label),
            enum_names(stringify!($ty), &names),
            |cx| AppState::get(cx).config.$($field).+.index(),
            |i, cx| AppState::get_mut(cx).config.$($field).+ = $ty::ALL[i],
        )
    }};
}

const LANGUAGE_NAMES: [&str; 30] = [
    "",
    "العربية (Arabic)",
    "Čeština (Czech)",
    "Dansk (Danish)",
    "Nederlands (Dutch)",
    "English",
    "Français (French)",
    "Deutsch (German)",
    "עִברִית (Hebrew)",
    "हिन्दी (Hindi)",
    "Magyar (Hungarian)",
    "Bahasa Indonesia (Indonesian)",
    "Italiano (Italian)",
    "日本語 (Japanese)",
    "한국어 (Korean)",
    "Español mexicano (Mexican Spanish)",
    "فارسی (Persian)",
    "Polski (Polish)",
    "Português (Portuguese)",
    "Português-Brasil (Portuguese-Brazil)",
    "Română (Romanian)",
    "Русский (Russian)",
    "简体中文 (Simplified Chinese)",
    "Español (Spanish)",
    "Svenska (Swedish)",
    "ไทย (Thai)",
    "繁體中文 (Traditional Chinese)",
    "Türkçe (Turkish)",
    "Українська (Ukrainian)",
    "Tiếng Việt (Vietnamese)",
];

pub(crate) fn language_names() -> Vec<SharedString> {
    LANGUAGE_NAMES
        .iter()
        .enumerate()
        .map(|(i, n)| if i == 0 { SharedString::from(enum_description("SupportedLanguage", "Automatic")) } else { SharedString::from(*n) })
        .collect()
}

/// `ToSizeString` with decimal (1000) or binary (1024) units.
fn size_string(bytes: u64, binary: bool) -> String {
    let base = if binary { 1024.0 } else { 1000.0 };
    let units = if binary { ["B", "KiB", "MiB", "GiB", "TiB"] } else { ["B", "KB", "MB", "GB", "TB"] };
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= base && u < units.len() - 1 {
        v /= base;
        u += 1;
    }
    format!("{} {}", v.round(), units[u])
}

/// Main window > Thumbnail view's Thumbnail size: the width and height boxes on one row (50 to 500, as C#'s
/// `NumericUpDown`s), and Reset, which puts them back to 200 × 150 (`ResetThumbnailSize`). Each change resizes the
/// thumbnails live, as C# does.
fn thumbnail_size_row() -> Row {
    let width = NumberSpec::new(50.0, 500.0, |cx| AppState::get(cx).config.thumbnail_size.width as f64, |v, cx| AppState::get_mut(cx).config.thumbnail_size.width = v as i32).default_increment().read_back();
    let height = NumberSpec::new(50.0, 500.0, |cx| AppState::get(cx).config.thumbnail_size.height as f64, |v, cx| AppState::get_mut(cx).config.thumbnail_size.height = v as i32).default_increment().read_back();
    Row::size(tr(m::ApplicationSettingsWindow_ThumbnailSizeLabel), width, height).reset(tr(m::ApplicationSettingsWindow_Reset), |_, cx| reset_thumbnail_size(&mut AppState::get_mut(cx).config))
}

/// `ResetThumbnailSize`: 200 × 150, the default.
fn reset_thumbnail_size(config: &mut settings::ApplicationConfig) {
    config.thumbnail_size = settings::ApplicationConfig::default().thumbnail_size;
}

fn tray_action(label: sharex_l10n::Key, get: fn(&settings::ApplicationConfig) -> HotkeyType, set: fn(&mut settings::ApplicationConfig, HotkeyType), cx: &App) -> Row {
    let jobs = tray_jobs(get(&AppState::get(cx).config));
    let names = jobs.iter().map(|h| SharedString::from(text::hotkey_type_description(*h))).collect();
    let shown = jobs.clone();
    Row::combo(
        tr(label),
        names,
        move |cx| {
            let job = get(&AppState::get(cx).config);
            shown.iter().position(|j| *j == job).unwrap_or(0)
        },
        move |i, cx| {
            if let Some(&job) = jobs.get(i) {
                set(&mut AppState::get_mut(cx).config, job);
            }
        },
    )
}

/// The jobs a tray click offers: those that run on this system (D164), and `current`, so a job set elsewhere still
/// shows.
fn tray_jobs(current: HotkeyType) -> Vec<HotkeyType> {
    HotkeyType::ALL.iter().copied().filter(|j| crate::menus::job_offered(*j) || *j == current).collect()
}

/// The personal folder path being edited on the Paths page (`PersonalFolderPath`), read from `PersonalPath.cfg`
/// when the window opens and written back when it closes, if it changed.
#[derive(Default)]
struct PersonalPathEdit {
    text: String,
    dirty: bool,
}

impl gpui::Global for PersonalPathEdit {}

fn personal_path_text(cx: &App) -> String {
    cx.try_global::<PersonalPathEdit>().map(|e| e.text.clone()).unwrap_or_default()
}

fn set_personal_path_text(text: String, cx: &mut App) {
    let edit = cx.default_global::<PersonalPathEdit>();
    if edit.text != text {
        edit.text = text;
        edit.dirty = true;
    }
}

/// `PersonalFolderPreview`: the folder the typed path stands for.
fn personal_folder_preview(cx: &App) -> std::path::PathBuf {
    sharex_core::paths::personal_folder_preview(&personal_path_text(cx), AppState::get(cx).paths.portable)
}

/// `OnBrowsePersonalFolderClick`: picks a folder and puts it in the text box.
fn browse_personal_folder(cx: &mut App) {
    browse_folder(tr(m::ApplicationSettingsWindow_ChooseShareXPersonalFolderPath), set_personal_path_text, cx);
}

/// `PickFolderAsync`: asks for a folder with the picker's `title` and hands its path to `set`.
fn browse_folder(title: impl Into<gpui::SharedString>, set: fn(String, &mut App), cx: &mut App) {
    let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder().title(title), cx);
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = receiver.await {
            if let Some(folder) = paths.into_iter().next() {
                cx.update(|cx| {
                    set(folder.display().to_string(), cx);
                    cx.refresh_windows();
                });
            }
        }
    })
    .detach();
}

/// `UpdateScreenshotsFolderPreview`: `TaskHelpers.GetScreenshotsFolder()` with no task and no capture, so the screenshots
/// folder with the sub folder pattern (`...\\Screenshots\\2026-11` with the default `%y-%mo`), or the error prefix and
/// the message when the path cannot be built.
fn screenshots_folder_preview(paths: &sharex_core::paths::AppPaths, config: &sharex_core::settings::ApplicationConfig, error_prefix: &str) -> String {
    let folder = sharex_core::task_helpers::get_screenshots_folder(
        paths,
        config,
        &sharex_core::settings::TaskSettings::default(),
        &sharex_core::task_helpers::TaskMetadata::default(),
    );
    // `Path.GetFullPath` throws on a null character, which the preview shows instead of a path.
    if folder.to_string_lossy().contains('\0') {
        return format!("{error_prefix} {}", tr(m::ApplicationSettingsWindow_NullCharacterInPath));
    }
    folder.display().to_string()
}

/// The screenshots folder preview with the Open button at its right end (`Grid ColumnDefinitions="*,Auto"`).
fn preview_with_open(preview: String) -> Row {
    let preview = SharedString::from(preview);
    let texts = [preview.clone(), tr(m::ApplicationSettingsWindow_Open).into()];
    Row::Custom(std::rc::Rc::new(move |_window, cx| {
        use gpui::{div, px, IntoElement, ParentElement, Styled};
        let theme = sharex_ui::Theme::get(cx);
        let (p, d) = (theme.palette.clone(), theme.density.clone());
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(sharex_ui::form::hint(preview.clone(), &p).flex_1())
            .child(sharex_ui::settings::settings_button("screenshots-folder-open", tr(m::ApplicationSettingsWindow_Open), &p, &d, |_, cx| {
                crate::jobs::execute_job(HotkeyType::OpenScreenshotsFolder, None, cx)
            }))
            .into_any_element()
    }))
    .search_text(texts)
}

/// `OpenPersonalFolder` (`FileHelpers.OpenFolder`): opens the previewed folder, or says it does not exist.
fn open_personal_folder(window: &mut gpui::Window, cx: &mut App) {
    let folder = personal_folder_preview(cx);
    if folder.is_dir() {
        sharex_core::shell::open_path(&folder);
    } else {
        crate::message_box::show(folder_missing_box(&folder), Some(window), |_, _, _| {}, cx);
    }
}

/// `FileHelpers.OpenFolder`'s box for a folder that does not exist.
fn folder_missing_box(folder: &std::path::Path) -> MessageBox {
    MessageBox::new(format!("{}\n{}", tr(h::Helpers_OpenFolder_Folder_not_exist_), folder.display()), "ShareX", Buttons::Ok).icon(Icon::Information)
}

/// `FlushPersonalPath`: writes a changed personal folder path to `PersonalPath.cfg`. The new folder is used from
/// the next start; the settings and history in the old folder stay where they are. Returns the box to show when the
/// file cannot be written.
fn flush_personal_path(cx: &mut App) -> Option<MessageBox> {
    let text = {
        let edit = cx.default_global::<PersonalPathEdit>();
        if !std::mem::take(&mut edit.dirty) {
            return None;
        }
        sharex_core::paths::sanitize_personal_path(&edit.text)
    };
    if AppState::get(cx).paths.sandbox {
        return None;
    }
    let file = sharex_core::paths::personal_path_config_file();
    match sharex_core::paths::write_personal_path_config(&file, &text) {
        Ok(changed) => {
            if changed {
                log::info!("personal folder path \"{text}\" stored in {}; it takes effect after a restart", file.display());
            }
            None
        }
        Err(e) => {
            log::error!("cannot write {}: {e}", file.display());
            Some(personal_path_error_box(&e, &file))
        }
    }
}

/// `PersonalPathManager.WriteConfig`'s boxes: a warning when the file can't be accessed, otherwise the error
/// (`Exception.ShowError`).
fn personal_path_error_box(e: &std::io::Error, file: &std::path::Path) -> MessageBox {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        MessageBox::new(tr(m::Program_WritePersonalPathConfig_Cant_access_to_file).replace("{0}", &file.display().to_string()), "ShareX", Buttons::Ok)
            .icon(Icon::Warning)
    } else {
        MessageBox::error(e.to_string())
    }
}

pub fn pages(cx: &App) -> Vec<Page> {
    let config = &AppState::get(cx).config;
    let binary = config.binary_units;
    let disable_update_check = config.disable_update_check();
    let personal = personal_folder_preview(cx).display().to_string();
    let screenshots = {
        let state = AppState::get(cx);
        screenshots_folder_preview(&state.paths, &state.config, tr(m::ApplicationSettingsWindow_ErrorPrefix))
    };
    let mut pages = vec![
        Page {
            id: "general",
            level: 0,
            icon: i::SETTINGS,
            title: tr(m::ApplicationSettingsWindow_General).into(),
            cards: vec![
                Card::new(
                    tr(m::ApplicationSettingsWindow_Application),
                    vec![
                        Row::combo(tr(m::ApplicationSettingsWindow_LanguageLabel), language_names(), |cx| AppState::get(cx).config.language.index(), |i, cx| {
                            AppState::get_mut(cx).config.language = SupportedLanguage::ALL[i];
                            crate::apply_language(cx);
                        })
                        // `LanguageOption`'s template: the translate icon for Automatic, else the language's flag.
                        .leading(|i, window, cx| {
                            let p = sharex_ui::Theme::get(cx).palette.clone();
                            SupportedLanguage::ALL.get(i).map(|&language| crate::start_screen::language_mark(language, &p, window))
                        }),
                        check!(m::ApplicationSettingsWindow_ShowTrayIcon, show_tray),
                        check!(m::ApplicationSettingsWindow_MinimizeToTrayOnStart, silent_run).enabled_when(|cx| AppState::get(cx).config.show_tray),
                        check!(m::ApplicationSettingsWindow_ShowProgressInTrayIcon, tray_icon_progress_enabled),
                        check!(m::ApplicationSettingsWindow_ShowProgressInTaskbarButton, taskbar_progress_enabled),
                        check!(m::ApplicationSettingsWindow_UseWhiteShareXIcon, use_white_share_x_icon),
                        check!(m::ApplicationSettingsWindow_RememberMainWindowPosition, remember_main_form_position),
                        check!(m::ApplicationSettingsWindow_RememberMainWindowSize, remember_main_form_size),
                    ],
                ),
                Card::new(
                    tr(m::ApplicationSettingsWindow_TrayActions),
                    vec![
                        tray_action(m::ApplicationSettingsWindow_OnTrayIconDoubleLeftClickLabel, |c| c.tray_left_double_click_action, |c, v| c.tray_left_double_click_action = v, cx),
                        tray_action(m::ApplicationSettingsWindow_OnTrayIconLeftClickLabel, |c| c.tray_left_click_action, |c, v| c.tray_left_click_action = v, cx),
                        tray_action(m::ApplicationSettingsWindow_OnTrayIconMiddleClickLabel, |c| c.tray_middle_click_action, |c, v| c.tray_middle_click_action = v, cx),
                        Row::button(tr(m::ApplicationSettingsWindow_EditQuickTaskMenu), |_, cx| crate::quick_task_menu_editor::open(cx)),
                    ],
                )
                // Most cards' `StackPanel Spacing` is 6; [`Card`]'s default is the 4 of the others.
                .spacing(6.0)
                .label_width(220.0),
            ]
            .into_iter()
            // `UpdatesVisible`: `SystemOptions.DisableUpdateCheck` hides the Updates card.
            .chain((!disable_update_check).then(|| {
                Card::new(
                    tr(m::ApplicationSettingsWindow_Updates),
                    vec![
                        check!(m::ApplicationSettingsWindow_AutomaticallyCheckForUpdates, auto_check_update),
                        enum_combo!(m::ApplicationSettingsWindow_UpdateChannelLabel, UpdateChannel, update_channel),
                    ],
                )
                .spacing(6.0)
            }))
            .collect(),
        },
        Page {
            id: "theme",
            level: 0,
            icon: i::PALETTE,
            title: tr(m::ApplicationSettingsWindow_Theme).into(),
            cards: vec![
                Card::new(
                    tr(m::ApplicationSettingsWindow_ApplicationTheme),
                    vec![
                        Row::check(
                            tr(m::ApplicationSettingsWindow_FollowSystemTheme),
                            |cx| AppState::get(cx).config.theme_options.use_system_theme,
                            |v, cx| {
                                AppState::get_mut(cx).config.theme_options.use_system_theme = v;
                                crate::apply_theme(cx);
                            },
                        ),
                        Row::combo(
                            tr(m::ApplicationSettingsWindow_ThemeLabel),
                            vec![tr(m::ApplicationSettingsWindow_Dark).into(), tr(m::ApplicationSettingsWindow_Light).into()],
                            |cx| if AppState::get(cx).config.theme_options.is_dark() { 0 } else { 1 },
                            |i, cx| {
                                AppState::get_mut(cx).config.theme_options.theme = if i == 0 { "Dark".into() } else { "Light".into() };
                                crate::apply_theme(cx);
                            },
                        )
                        .min_width(130.0)
                        .visible_when(|cx| !AppState::get(cx).config.theme_options.use_system_theme),
                        Row::check(
                            tr(m::ApplicationSettingsWindow_FollowSystemAccentColor),
                            |cx| AppState::get(cx).config.theme_options.use_system_accent_color,
                            |v, cx| {
                                AppState::get_mut(cx).config.theme_options.use_system_accent_color = v;
                                crate::apply_theme(cx);
                            },
                        ),
                        Row::color(
                            tr(m::ApplicationSettingsWindow_AccentColorLabel),
                            |cx| sharex_theme::accent_color(&AppState::get(cx).config.theme_options.accent_color_hex),
                            |c, cx| {
                                // `AccentColor`'s setter: `#AARRGGBB`.
                                AppState::get_mut(cx).config.theme_options.accent_color_hex = c.to_hex_argb();
                                crate::apply_theme(cx);
                            },
                        )
                        .visible_when(|cx| !AppState::get(cx).config.theme_options.use_system_accent_color),
                        Row::check(
                            tr(m::ApplicationSettingsWindow_AlwaysExpandScrollBars),
                            |cx| AppState::get(cx).config.theme_options.always_expand_scroll_bars,
                            |v, cx| {
                                AppState::get_mut(cx).config.theme_options.always_expand_scroll_bars = v;
                                crate::apply_theme(cx);
                            },
                        ),
                    ],
                )
                .spacing(6.0),
                Card::new(
                    tr(m::ApplicationSettingsWindow_Icons),
                    vec![Row::combo(
                        tr(m::ApplicationSettingsWindow_IconPackLabel),
                        vec![tr(m::ApplicationSettingsWindow_IconPackModern).into(), tr(m::ApplicationSettingsWindow_IconPackLegacy).into()],
                        |cx| if AppState::get(cx).config.theme_options.icon_pack == "Legacy" { 1 } else { 0 },
                        |i, cx| {
                            AppState::get_mut(cx).config.theme_options.icon_pack = if i == 1 { "Legacy".into() } else { "Modern".into() };
                            crate::apply_theme(cx);
                        },
                    )
                    .min_width(130.0)],
                )
                .spacing(6.0),
                spacing::card(),
            ],
        },
        Page {
            id: "paths",
            level: 0,
            icon: i::FOLDER,
            title: tr(m::ApplicationSettingsWindow_Paths).into(),
            cards: vec![
                Card::new(
                    tr(m::ApplicationSettingsWindow_ShareXPersonalFolder),
                    vec![
                        Row::text_buttons(
                            personal_path_text,
                            set_personal_path_text,
                            vec![
                                (tr(m::ApplicationSettingsWindow_Browse).into(), std::rc::Rc::new(|_, cx| browse_personal_folder(cx))),
                                (tr(m::ApplicationSettingsWindow_Open).into(), std::rc::Rc::new(open_personal_folder)),
                            ],
                        ),
                        Row::hint(personal),
                        Row::hint(tr(m::ApplicationSettingsWindow_ChangesToThePersonalFolderAreStoredImmediatelyAndTakeEffectAfterRestart)),
                    ],
                )
                .spacing(6.0),
                Card::new(
                    tr(m::ApplicationSettingsWindow_ScreenshotsFolder),
                    vec![
                        check!(m::ApplicationSettingsWindow_UseCustomScreenshotsFolder, use_custom_screenshots_path),
                        Row::text_buttons(
                            |cx| AppState::get(cx).config.custom_screenshots_path.clone(),
                            |v, cx| AppState::get_mut(cx).config.custom_screenshots_path = v,
                            vec![(
                                tr(m::ApplicationSettingsWindow_Browse).into(),
                                std::rc::Rc::new(|_, cx| browse_folder(tr(m::ApplicationSettingsWindow_ChooseScreenshotsFolderPath), |v, cx| AppState::get_mut(cx).config.custom_screenshots_path = v, cx)),
                            )],
                        ),
                        // `AttachFilenamePatternMenu`: each with the variables it can use.
                        Row::text(tr(m::ApplicationSettingsWindow_SubFolderPatternLabel), |cx| AppState::get(cx).config.save_image_sub_folder_pattern.clone(), |v, cx| {
                            AppState::get_mut(cx).config.save_image_sub_folder_pattern = v
                        })
                        .code_menu(sharex_ui::code_menu::filename(&["%t", "%pn", "%i", "%width", "%height", "%n"])),
                        Row::text(tr(m::ApplicationSettingsWindow_SubFolderPatternForWindowLabel), |cx| AppState::get(cx).config.save_image_sub_folder_pattern_window.clone(), |v, cx| {
                            AppState::get_mut(cx).config.save_image_sub_folder_pattern_window = v
                        })
                        .code_menu(sharex_ui::code_menu::filename(&["%i", "%n"])),
                        preview_with_open(screenshots),
                    ],
                )
                .label_width(210.0)
                .spacing(6.0),
            ],
        },
        Page {
            id: "settings",
            level: 0,
            icon: i::DATABASE_BACKUP,
            title: tr(m::ApplicationSettingsWindow_Settings).into(),
            cards: vec![
                backup::card(),
                Card::new(
                    tr(m::ApplicationSettingsWindow_AutomaticCleanup),
                    vec![
                        other_check(m::ApplicationSettingsWindow_AutomaticallyCleanupOldBackupFiles, "AutoCleanupBackupFiles", false),
                        other_check(m::ApplicationSettingsWindow_AutomaticallyCleanupOldLogFiles, "AutoCleanupLogFiles", false),
                        other_number(m::ApplicationSettingsWindow_NumberOfFilesToKeepLabel, "CleanupKeepFileCount", 1.0, 10000.0, 10),
                    ],
                ),
            ],
        },
        Page {
            id: "main-window",
            level: 0,
            icon: i::MONITOR,
            title: tr(m::ApplicationSettingsWindow_MainWindow).into(),
            cards: vec![
                Card::untitled(vec![
                    enum_combo!(m::ApplicationSettingsWindow_TaskViewModeLabel, TaskViewMode, task_view_mode),
                    check!(m::ApplicationSettingsWindow_ShowTaskBar, show_task_bar),
                ])
                .label_width(180.0)
                .spacing(6.0),
                Card::new(
                    tr(m::ApplicationSettingsWindow_ListView),
                    vec![
                        check!(m::ApplicationSettingsWindow_ShowColumns, show_columns),
                        enum_combo!(m::ApplicationSettingsWindow_ImagePreviewLabel, ImagePreviewVisibility, image_preview),
                        enum_combo!(m::ApplicationSettingsWindow_ImagePreviewLocationLabel, ImagePreviewLocation, image_preview_location),
                    ],
                )
                .label_width(180.0)
                .spacing(6.0),
                Card::new(
                    tr(m::ApplicationSettingsWindow_ThumbnailView),
                    vec![
                        check!(m::ApplicationSettingsWindow_ShowTitle, show_thumbnail_title),
                        enum_combo!(m::ApplicationSettingsWindow_TitleLocationLabel, ThumbnailTitleLocation, thumbnail_title_location),
                        thumbnail_size_row(),
                        enum_combo!(m::ApplicationSettingsWindow_ThumbnailClickActionLabel, ThumbnailViewClickAction, thumbnail_click_action),
                    ],
                )
                .label_width(180.0)
                .spacing(6.0),
            ],
        },
        Page {
            id: "upload",
            level: 0,
            icon: i::UPLOAD,
            title: tr(m::ApplicationSettingsWindow_Upload).into(),
            cards: vec![Card::untitled(vec![
                number(tr(m::ApplicationSettingsWindow_SimultaneousUploadLimitLabel), 0.0, 25.0, |cx| AppState::get(cx).config.upload_limit as f64, |v, cx| {
                    AppState::get_mut(cx).config.upload_limit = v as i32
                })
                .suffix(tr(m::ApplicationSettingsWindow_ZeroDisablesTheLimit)),
                Row::combo(
                    tr(m::ApplicationSettingsWindow_BufferSizeLabel),
                    (0..14).map(|power| SharedString::from(size_string((1u64 << power) * 1024, binary))).collect(),
                    |cx| AppState::get(cx).config.buffer_size_power.clamp(0, 13) as usize,
                    |i, cx| AppState::get_mut(cx).config.buffer_size_power = i as i32,
                ),
                number(tr(m::ApplicationSettingsWindow_NumberOfTimesToRetryIfUploadFailsLabel), 0.0, 5.0, |cx| AppState::get(cx).config.max_upload_fail_retry as f64, |v, cx| {
                    AppState::get_mut(cx).config.max_upload_fail_retry = v as i32
                }),
            ])
            .label_width(240.0)
            .spacing(6.0)],
        },
        Page {
            id: "history",
            level: 0,
            icon: i::HISTORY,
            title: tr(m::ApplicationSettingsWindow_History).into(),
            cards: vec![
                Card::new(
                    tr(m::ApplicationSettingsWindow_History),
                    vec![
                        check!(m::ApplicationSettingsWindow_SaveTasksToHistory, history_save_tasks),
                        check!(m::ApplicationSettingsWindow_OnlySaveIfUrlIsNotEmpty, history_check_url),
                        check!(m::ApplicationSettingsWindow_SaveOCRTextToHistory, history_save_ocr_text),
                    ],
                ),
                Card::new(
                    tr(m::ApplicationSettingsWindow_RecentTasks),
                    vec![
                        check!(m::ApplicationSettingsWindow_SaveRecentTasks, recent_tasks_save),
                        number(tr(m::ApplicationSettingsWindow_MaximumNumberOfTasksToSaveLabel), 1.0, 10000.0, |cx| AppState::get(cx).config.recent_tasks_max_count as f64, |v, cx| {
                            AppState::get_mut(cx).config.recent_tasks_max_count = v as i32
                        }),
                        check!(m::ApplicationSettingsWindow_ShowRecentTasksInMainWindowOnStartup, recent_tasks_show_in_main_window),
                        check!(m::ApplicationSettingsWindow_ShowRecentTasksInTrayMenu, recent_tasks_show_in_tray_menu),
                        check!(m::ApplicationSettingsWindow_InTrayMenuShowMostRecentTasksFirst, recent_tasks_tray_menu_most_recent_first),
                    ],
                )
                .label_width(230.0),
            ],
        },
        Page {
            id: "print",
            level: 0,
            icon: i::PRINTER,
            title: tr(m::ApplicationSettingsWindow_Print).into(),
            cards: vec![Card::untitled(vec![
                other_check(m::ApplicationSettingsWindow_DontShowImagePrintSettingsDialog, "DontShowPrintSettingsDialog", false),
                Row::button(tr(m::ApplicationSettingsWindow_ImagePrintSettings), show_image_print_settings),
                Row::check(
                    tr(m::ApplicationSettingsWindow_DontShowWindowsPrintDialog),
                    |cx| !AppState::get(cx).config.other_bool("PrintSettings.ShowPrintDialog", true),
                    |v, cx| AppState::get_mut(cx).config.set_other("PrintSettings.ShowPrintDialog", Value::Bool(!v)),
                ),
                // `DefaultPrinterOverrideVisible`: only while the Windows print dialog is skipped.
                other_text(m::ApplicationSettingsWindow_DefaultPrinterOverrideLabel, "PrintSettings.DefaultPrinterOverride")
                    .visible_when(|cx| !AppState::get(cx).config.other_bool("PrintSettings.ShowPrintDialog", true)),
            ])
            .spacing(6.0)],
        },
        Page {
            id: "proxy",
            level: 0,
            icon: i::NETWORK,
            title: tr(m::ApplicationSettingsWindow_Proxy).into(),
            cards: vec![Card::untitled(vec![
                Row::combo(
                    tr(m::ApplicationSettingsWindow_ProxyConfigurationLabel),
                    enum_names("ProxyMethod", &["None", "Manual", "Automatic"]),
                    |cx| match AppState::get(cx).config.other_str("ProxySettings.ProxyMethod").as_str() {
                        "None" => 0,
                        "Automatic" => 2,
                        _ => 1,
                    },
                    |i, cx| AppState::get_mut(cx).config.set_other("ProxySettings.ProxyMethod", Value::String(["None", "Manual", "Automatic"][i].into())),
                ),
                other_text(m::ApplicationSettingsWindow_UsernameLabel, "ProxySettings.Username"),
                other_text(m::ApplicationSettingsWindow_PasswordLabel, "ProxySettings.Password").password(),
                other_text(m::ApplicationSettingsWindow_HostLabel, "ProxySettings.Host"),
                other_number(m::ApplicationSettingsWindow_PortLabel, "ProxySettings.Port", 0.0, 65535.0, 0),
            ])
            .label_width(170.0)
            .spacing(6.0)],
        },
        Page {
            id: "advanced",
            level: 0,
            icon: i::SLIDERS,
            title: tr(m::ApplicationSettingsWindow_Advanced).into(),
            cards: vec![
                Card::new(
                    tr(m::ApplicationSettingsWindow_AdvancedApplication),
                    vec![
                        check!(m::ApplicationSettingsWindow_BinaryUnits, binary_units),
                        check!(m::ApplicationSettingsWindow_ShowMostRecentTaskFirst, show_most_recent_task_first),
                        check!(m::ApplicationSettingsWindow_WorkflowsOnlyShowEdited, workflows_only_show_edited),
                        check!(m::ApplicationSettingsWindow_TrayAutoExpandCaptureMenu, tray_auto_expand_capture_menu),
                        check!(m::ApplicationSettingsWindow_ShowFileDeleteConfirmation, show_file_delete_confirmation),
                        Row::text(tr(m::ApplicationSettingsWindow_BrowserPath), |cx| AppState::get(cx).config.browser_path.clone().unwrap_or_default(), |v, cx| AppState::get_mut(cx).config.browser_path = Some(v)),
                        check!(m::ApplicationSettingsWindow_SaveSettingsAfterTaskCompleted, save_settings_after_task_completed),
                        check!(m::ApplicationSettingsWindow_DevMode, dev_mode),
                    ],
                ),
                Card::new(
                    tr(m::ApplicationSettingsWindow_AdvancedHotkeys),
                    vec![
                        check!(m::ApplicationSettingsWindow_DisableHotkeys, disable_hotkeys),
                        check!(m::ApplicationSettingsWindow_DisableHotkeysOnFullscreen, disable_hotkeys_on_fullscreen),
                        number(tr(m::ApplicationSettingsWindow_HotkeyRepeatLimit), 200.0, i32::MAX as f64, |cx| AppState::get(cx).config.hotkey_repeat_limit as f64, |v, cx| {
                            AppState::get_mut(cx).config.hotkey_repeat_limit = v as i32
                        }),
                    ],
                ),
                Card::new(
                    tr(m::ApplicationSettingsWindow_AdvancedClipboard),
                    vec![
                        check!(m::ApplicationSettingsWindow_ShowClipboardContentViewer, show_clipboard_content_viewer),
                        other_check(m::ApplicationSettingsWindow_DefaultClipboardCopyImageFillBackground, "DefaultClipboardCopyImageFillBackground", true),
                        other_check(m::ApplicationSettingsWindow_UseAlternativeClipboardCopyImage, "UseAlternativeClipboardCopyImage", false),
                        // Kept for round-tripping only (#1765): 22.5's `ClipboardHelpers.GetImageAlternative2` is
                        // `GetImage`, so `ClipboardUpload` reads the clipboard the same way with it on or off, as
                        // `clipboard_read` does on every platform.
                        other_check(m::ApplicationSettingsWindow_UseAlternativeClipboardGetImage, "UseAlternativeClipboardGetImage", false),
                    ],
                ),
                Card::new(
                    tr(m::ApplicationSettingsWindow_AdvancedImage),
                    vec![
                        other_check(m::ApplicationSettingsWindow_RotateImageByExifOrientationData, "RotateImageByExifOrientationData", true),
                        // Kept for round-tripping only (#1765): our PNG encoder writes no gAMA, cHRM, sRGB or iCCP
                        // chunk, so there is nothing to strip.
                        other_check(m::ApplicationSettingsWindow_PNGStripColorSpaceInformation, "PNGStripColorSpaceInformation", false),
                    ],
                ),
                Card::new(
                    tr(m::ApplicationSettingsWindow_AdvancedUpload),
                    vec![
                        check!(m::ApplicationSettingsWindow_DisableUpload, disable_upload),
                        other_check(m::ApplicationSettingsWindow_URLEncodeIgnoreEmoji, "URLEncodeIgnoreEmoji", true),
                        check!(m::ApplicationSettingsWindow_ShowMultiUploadWarning, show_multi_upload_warning),
                        number(tr(m::ApplicationSettingsWindow_ShowLargeFileSizeWarning), 0.0, i32::MAX as f64, |cx| AppState::get(cx).config.show_large_file_size_warning as f64, |v, cx| {
                            AppState::get_mut(cx).config.show_large_file_size_warning = v as i32
                        }),
                    ],
                ),
                Card::new(
                    tr(m::ApplicationSettingsWindow_AdvancedPaths),
                    vec![
                        check!(m::ApplicationSettingsWindow_UseMachineSpecificUploadersConfig, use_machine_specific_uploaders_config),
                        Row::text(tr(m::ApplicationSettingsWindow_CustomUploadersConfigPath), |cx| AppState::get(cx).config.custom_uploaders_config_path.clone().unwrap_or_default(), |v, cx| {
                            AppState::get_mut(cx).config.custom_uploaders_config_path = (!v.is_empty()).then_some(v)
                        }),
                        Row::text(tr(m::ApplicationSettingsWindow_CustomHotkeysConfigPath), |cx| AppState::get(cx).config.custom_hotkeys_config_path.clone().unwrap_or_default(), |v, cx| {
                            AppState::get_mut(cx).config.custom_hotkeys_config_path = (!v.is_empty()).then_some(v)
                        }),
                        Row::text(tr(m::ApplicationSettingsWindow_CustomScreenshotsPath2), |cx| AppState::get(cx).config.custom_screenshots_path2.clone().unwrap_or_default(), |v, cx| {
                            AppState::get_mut(cx).config.custom_screenshots_path2 = (!v.is_empty()).then_some(v)
                        }),
                    ],
                ),
                Card::new(
                    tr(m::ApplicationSettingsWindow_AdvancedDragAndDropWindow),
                    vec![
                        other_number(m::ApplicationSettingsWindow_DropSize, "DropSize", 1.0, i32::MAX as f64, 150),
                        other_number(m::ApplicationSettingsWindow_DropOffset, "DropOffset", i32::MIN as f64, i32::MAX as f64, 5),
                        Row::combo(
                            tr(m::ApplicationSettingsWindow_DropAlignment),
                            [
                                m::ApplicationSettingsWindow_TopLeft,
                                m::ApplicationSettingsWindow_TopCenter,
                                m::ApplicationSettingsWindow_TopRight,
                                m::ApplicationSettingsWindow_MiddleLeft,
                                m::ApplicationSettingsWindow_MiddleCenter,
                                m::ApplicationSettingsWindow_MiddleRight,
                                m::ApplicationSettingsWindow_BottomLeft,
                                m::ApplicationSettingsWindow_BottomCenter,
                                m::ApplicationSettingsWindow_BottomRight,
                            ]
                            .into_iter()
                            .map(|k| SharedString::from(tr(k)))
                            .collect(),
                            |cx| ContentAlignment::from_name(&AppState::get(cx).config.other_str("DropAlignment")).unwrap_or(ContentAlignment::BottomRight).index(),
                            |i, cx| AppState::get_mut(cx).config.set_other("DropAlignment", Value::String(ContentAlignment::ALL[i].name().into())),
                        ),
                        other_number(m::ApplicationSettingsWindow_DropOpacity, "DropOpacity", 0.0, 255.0, 100),
                        other_number(m::ApplicationSettingsWindow_DropHoverOpacity, "DropHoverOpacity", 0.0, 255.0, 255),
                    ],
                ),
            ],
        },
    ];
    let at = pages.iter().position(|p| p.id == "upload").unwrap_or(pages.len());
    pages.insert(at, clipboard_formats::page());
    // Integration comes after Theme (`CreateNavigationItems`).
    let at = pages.iter().position(|p| p.id == "theme").map_or(pages.len(), |i| i + 1);
    pages.insert(at, integration::page(cx));
    // The Advanced page aligns its controls at 240px, and every card on it spaces its rows 6 apart.
    if let Some(advanced) = pages.iter_mut().find(|p| p.id == "advanced") {
        for card in &mut advanced.cards {
            card.label_width = 240.0;
            card.spacing = 6.0;
        }
    }
    pages
}

/// `ApplicationSettingsViewModel.ShowImagePrintSettings`: captures the active monitor and opens the Print window in
/// preview-only mode as a modal dialog of Application settings.
fn show_image_print_settings(window: &mut gpui::Window, cx: &mut App) {
    let task = AppState::get(cx).config.default_task_settings.clone();
    let Some(image) = crate::jobs::capture_active_monitor(&task) else { return };
    let settings = crate::print::PrintSettings::load(&AppState::get(cx).config);
    crate::print_window::show(std::sync::Arc::new(image), settings, true, Some(window.window_handle()), cx);
}

/// The open Application settings window: opening it again brings it to the front (`ApplicationSettingsIntegration.Show`).
#[derive(Default)]
struct OpenWindow(Option<gpui::WindowHandle<sharex_ui::settings::SettingsView>>);

impl gpui::Global for OpenWindow {}

/// Selects the open window's first page (General), as `Reload` does after an import or reset. Deferred, so it can
/// be called while the window is being updated.
fn select_first_page(cx: &mut App) {
    cx.defer(|cx| {
        if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) {
            let _ = handle.update(cx, |view, _, cx| view.select("general", cx));
        }
    });
}

/// Reads the Integration page's states from the system again, after something other than the page changed them
/// (moving the C# app's registrations here, #1764). The page reads them itself whenever the window opens.
pub fn refresh_integration(cx: &mut App) {
    integration::refresh(cx);
}

/// Opens the Application settings window; settings are saved when it closes.
pub fn open(cx: &mut App) {
    if let Some(handle) = cx.default_global::<OpenWindow>().0 {
        if handle.update(cx, |_, window, _| window.activate_window()).is_ok() {
            return;
        }
    }
    let Some(opening) = sharex_ui::single_window::begin("application settings", cx) else { return };
    integration::refresh(cx);
    cx.set_global(PersonalPathEdit { text: sharex_core::paths::read_personal_path_config(&sharex_core::paths::personal_path_config_file()), dirty: false });
    let opened = sharex_ui::settings::open_settings_window(tr(m::ApplicationSettingsWindow_WindowTitle), pages, crate::main_window::refresh, cx);
    opening.when_open(opened, cx, |opened, cx| match opened {
        Ok(handle) => {
            cx.set_global(OpenWindow(Some(handle)));
            // `Reload` and opening the Integration page read the startup state again (`RefreshStartWithWindows`).
            crate::startup::refresh(cx);
            let _ = handle.update(cx, |view, window, cx| {
                // `StatusMessage`: the banner above the pages.
                view.status = Some(std::rc::Rc::new(backup::status));
                view.busy = Some(std::rc::Rc::new(backup::busy));
                backup::window_opened(cx);
                view.on_select = Some(std::rc::Rc::new(|id, cx| {
                    if id == "integration" {
                        crate::startup::refresh(cx);
                    }
                }));
                // The caption's close button and Escape.
                view.on_close(window, cx, move |window, cx| {
                    AppState::get_mut(cx).save();
                    crate::hotkeys::register_all(cx);
                    // `PersonalPathManager.WriteConfig` shows a message box and the window still closes.
                    if let Some(mb) = flush_personal_path(cx) {
                        crate::message_box::show(
                            mb,
                            Some(window),
                            move |_, _, cx| {
                                let _ = handle.update(cx, |_, window, _| window.remove_window());
                            },
                            cx,
                        );
                        return false;
                    }
                    true
                });
            });
        }
        Err(e) => log::error!("{e:#}"),
    });
}

#[cfg(test)]
mod message_box_tests {
    use super::*;

    #[test]
    fn a_missing_personal_folder_is_an_information_box() {
        let folder = std::path::Path::new("missing-folder");
        let mb = folder_missing_box(folder);
        assert_eq!(mb.text, format!("{}\n{}", tr(h::Helpers_OpenFolder_Folder_not_exist_), folder.display()));
        assert_eq!((mb.caption.as_str(), mb.buttons, mb.icon), ("ShareX", Buttons::Ok, Icon::Information));
    }

    #[test]
    fn writing_the_personal_path_warns_on_access_and_shows_other_errors() {
        let file = std::path::Path::new("PersonalPath.cfg");
        let denied = personal_path_error_box(&std::io::Error::from(std::io::ErrorKind::PermissionDenied), file);
        assert_eq!((denied.caption.as_str(), denied.buttons, denied.icon), ("ShareX", Buttons::Ok, Icon::Warning));
        assert!(denied.text.contains("PersonalPath.cfg"), "{}", denied.text);
        let other = personal_path_error_box(&std::io::Error::other("disk full"), file);
        assert_eq!(other, MessageBox::error("disk full"));
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    use sharex_core::paths::{expand_folder_variables, AppPaths};

    fn paths() -> AppPaths {
        AppPaths { personal_folder: std::path::PathBuf::from("/personal/ShareX"), portable: false, sandbox: false }
    }

    #[test]
    fn the_preview_has_the_sub_folder_pattern() {
        let mut config = sharex_core::settings::ApplicationConfig::default();
        config.save_image_sub_folder_pattern = "fixed".into();
        let preview = std::path::PathBuf::from(screenshots_folder_preview(&paths(), &config, "Error:"));
        // The folder is a full path (`Path.GetFullPath`): on Windows `/personal` is on a drive, the application
        // folder's, which is not the current directory's when the build folder is on another drive.
        assert_eq!(preview, sharex_core::paths::absolute_path("/personal/ShareX/Screenshots/fixed"));
        // The default pattern names a year and a month: `2026-11`.
        config.save_image_sub_folder_pattern = "%y-%mo".into();
        let preview = std::path::PathBuf::from(screenshots_folder_preview(&paths(), &config, "Error:"));
        let last = preview.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(last.len(), 7, "{last}");
        assert_eq!(last.as_bytes()[4], b'-');
        assert_eq!(preview.parent().unwrap(), sharex_core::paths::absolute_path("/personal/ShareX/Screenshots"));
    }

    #[test]
    fn the_preview_follows_a_custom_folder_with_variables() {
        let mut config = sharex_core::settings::ApplicationConfig::default();
        config.use_custom_screenshots_path = true;
        config.custom_screenshots_path = "%UserProfile%/Shots".into();
        config.custom_screenshots_path2 = None;
        config.save_image_sub_folder_pattern = "sub".into();
        let expected = std::path::Path::new(&expand_folder_variables("%UserProfile%")).join("Shots").join("sub");
        let preview = std::path::PathBuf::from(screenshots_folder_preview(&paths(), &config, "Error:"));
        assert_eq!(preview, expected);
        assert!(!preview.to_string_lossy().contains('%'));
    }

    #[test]
    fn an_unusable_path_shows_the_error_prefix_and_the_message() {
        let mut config = sharex_core::settings::ApplicationConfig::default();
        config.use_custom_screenshots_path = true;
        config.custom_screenshots_path = "/shots/a\0b".into();
        assert_eq!(screenshots_folder_preview(&paths(), &config, "Error:"), "Error: Null character in path.");
    }
}

#[cfg(test)]
mod thumbnail_size_tests {
    use super::*;

    #[test]
    fn reset_puts_the_thumbnail_size_back_to_200_by_150() {
        // `ResetThumbnailSize`: `new Size(200, 150)`.
        let mut config = settings::ApplicationConfig { thumbnail_size: sharex_core::drawing::DSize { width: 321, height: 99 }, ..Default::default() };
        reset_thumbnail_size(&mut config);
        assert_eq!((config.thumbnail_size.width, config.thumbnail_size.height), (200, 150));
    }

    #[test]
    fn the_thumbnail_size_is_one_row_with_a_reset_button() {
        // C# has one `Grid` for the label, both boxes and Reset (#1357), where Rust had two number rows.
        let row = thumbnail_size_row();
        assert!(matches!(&row, Row::Size { width, height, reset: Some(_), .. } if (width.min, width.max, height.min, height.max) == (50.0, 500.0, 50.0, 500.0)));
    }
}

#[cfg(test)]
mod increment_tests {
    use super::*;

    #[test]
    fn every_number_box_steps_by_avalonias_default_increment_of_one_point_zero() {
        // None of the 13 `NumericUpDown`s in ApplicationSettingsWindow.axaml sets `Increment`, so each takes `1.0m` and
        // shows `151.0` after a step from 150 (#1371).
        let row = other_number(m::ApplicationSettingsWindow_DropSize, "DropSize", 1.0, 100.0, 150);
        assert!(matches!(&row, Row::Number { step, read_back: true, .. } if step.to_string() == "1.0"));
        let row = number("n", 0.0, 5.0, |_| 0.0, |_, _| {});
        assert!(matches!(&row, Row::Number { step, .. } if step.to_string() == "1.0"));
        let Row::Size { width, height, .. } = thumbnail_size_row() else { panic!("the thumbnail size is a size row") };
        assert_eq!((width.step.to_string(), height.step.to_string()), ("1.0".into(), "1.0".into()));
        assert!(width.read_back && height.read_back);
    }
}

#[cfg(test)]
mod tray_action_tests {
    use super::*;

    /// A tray click offers only the jobs that run here (D164), and keeps the one set now so it still shows (#1532).
    #[test]
    fn a_tray_click_offers_the_jobs_that_run_here_and_the_one_set() {
        assert!(tray_jobs(HotkeyType::RectangleRegion).iter().all(|j| crate::menus::job_offered(*j)));
        for job in HotkeyType::ALL.iter() {
            assert!(tray_jobs(*job).contains(job), "{job:?}");
        }
    }
}
