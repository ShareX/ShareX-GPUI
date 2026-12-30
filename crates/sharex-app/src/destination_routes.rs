//! The destination instances and routes window (`R008 §3.6`, `ShareX/ShareX#8868`), built with the `routes-ui` feature.
//! The first release shows the C# Destination settings window instead ([`crate::destination_settings`]); this one opens
//! from Task settings' "File extension & destination routes" card. Its tabs follow the order a destination is set up in:
//! - **Destination instances**: create, duplicate, rename, narrow `accepts`, edit per-instance settings, remove with replacement.
//! - **File type routes**: map premade (`Images`, `Videos`, `Audio`, `Text`, `Documents`, `Archives`, `Other files`)
//!   and user-defined custom file types to compatible destination instances.
//! - **Extension routes**: add, edit, search, remove, and live-test file extension overrides (`.png`, `.mp4`, `.md`,
//!   `.tar.gz`, ...).
//! - **Migration**: preview/apply lossless migration from legacy `UploadersConfig.json` / `ApplicationConfig.json` /
//!   `HotkeysConfig.json`.
//!
//! All changes persist immediately to the sidecar `FileTypeRoutes.json` through [`sharex_uploaders::RouteStore`]
//! under its cross-process lock, leaving legacy `UploadersConfig.json` strictly untouched.

use crate::tool_style::{card, card_title};
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::destination_ftp_view::{self as ftp_view, FtpCombo, FtpHooks, TestRequest, TestUi};
use crate::destination_s3_view::{self as s3_view, S3Combo, S3Hooks};
use crate::destination_settings_form_view::SettingsForm;
use crate::state::AppState;
use gpui::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight, Global,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, WindowHandle,
};
use serde_json::Value;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr, Key};
use sharex_theme::Palette;
use sharex_ui::controls::{button_icon, text_button_frame, ButtonContent};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::fields::{by_value, combo, empty_state, input, text_box_for, textarea_watermark, watermark};
use sharex_ui::form::combo_list;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{accent_gradient, hsla, icon, Theme};
use sharex_uploaders::instances::{
    self, CustomFileType, DestinationInstance, FileTypeRef, MigrationReport, PremadeFileType, migrate_from_legacy,
};
use sharex_uploaders::routes::{
    CUSTOM_TARGET_PREFIX, FileTypeRouteTable, INSTANCE_TARGET_PREFIX, RouteOutcome, RouteSource, RouteTarget,
    normalize_extension, resolve_upload_route_for_task,
};
use sharex_uploaders::instance_oauth::{self, SignedIn};
use sharex_uploaders::{DataKind, Destinations, Job, UploaderService, UploadersConfig};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use sharex_ui::text_undo::SetText as _;

/// How long a browser sign-in waits for the provider's redirect before it gives up: enough to look up a password and a
/// second factor, or to make an account.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(600);
/// How long a pasted-code sign-in waits for the user to paste the code before it is dropped.
const PASTE_CODE_TIMEOUT: Duration = Duration::from_secs(600);

/// The tabs, in the order a destination is set up: add the instances, route file types to them, then override single
/// extensions. Migration from the legacy settings is a one-off, so it has a tab of its own at the end.
const TABS: [(Key, &str); 4] = [
    (m::DestinationRoutesWindow_DestinationInstances, i::SERVER),
    (m::DestinationRoutesWindow_FileTypeRoutes, i::DESTINATIONS),
    (m::DestinationRoutesWindow_ExtensionRoutes, i::FILTER),
    (m::DestinationRoutesWindow_Migration, i::DOWNLOAD),
];
pub const TAB_INSTANCES: usize = 0;
pub const TAB_FILE_TYPE_ROUTES: usize = 1;
pub const TAB_EXTENSION_ROUTES: usize = 2;
pub const TAB_MIGRATION: usize = 3;

/// One selectable target in the Extension Routes target picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TargetOption {
    /// Stored value in `FileTypeRoute.target` (e.g. `"instance:<uuid>"`, `"AmazonS3"`, `"custom:My Host"`).
    pub key: String,
    /// User-facing label shown in the dropdown.
    pub label: String,
}

/// One selectable uploader type when creating a new named destination instance.
#[derive(Clone, Debug, PartialEq, Eq)]
struct UploaderKindOption {
    id: String,
    label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum OpenCombo {
    ExtTarget,
    AddRouteFileType,
    AddRouteInstance,
    RouteRow(String),
    NewInstanceUploader,
    RemoveReplacement,
    S3Endpoints,
    S3StorageClass,
    FtpProtocol,
    FtpBrowserProtocol,
    FtpEncryption,
    FormChoice(usize),
}

#[derive(Clone)]
enum PendingSignIn {
    OAuth2(Box<instance_oauth::PendingCode>),
    OAuth1(Box<instance_oauth::PendingOAuth1>),
}

impl PendingSignIn {
    fn url(&self) -> &str {
        match self {
            Self::OAuth2(p) => &p.url,
            Self::OAuth1(p) => &p.url,
        }
    }
}

enum CompletedSignIn {
    OAuth2(SignedIn),
    OAuth1(instance_oauth::SignedInOAuth1),
}

impl CompletedSignIn {
    fn who(&self) -> &str {
        match self {
            Self::OAuth2(s) => &s.who,
            Self::OAuth1(s) => &s.who,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusKind {
    Info,
    Success,
    Error,
}

pub struct DestinationSettingsWindow {
    tab: usize,
    open_combo: Option<OpenCombo>,
    status: (StatusKind, String),
    focus: FocusHandle,

    // Extension routes tab
    ext_input: Entity<InputState>,
    ext_target_key: String,
    ext_search: Entity<InputState>,
    test_file_input: Entity<InputState>,

    // File type routes & custom file types tab
    add_route_ft_key: Option<String>,
    add_route_inst_id: Option<String>,
    custom_name_input: Entity<InputState>,
    custom_exts_input: Entity<InputState>,

    // Destination instances and Migration tabs
    selected_instance_id: Option<String>,
    new_inst_name_input: Entity<InputState>,
    new_inst_uploader: String,
    rename_input: Entity<InputState>,
    settings_json_input: Entity<TextareaState>,
    /// The Settings form of the selected instance (built from the settings JSON text), shown unless `json_view`.
    form: Option<SettingsForm>,
    /// Whether the raw JSON editor replaces the form.
    json_view: bool,
    replacement_inst_id: Option<String>,
    migration_preview: Option<MigrationReport>,
    /// A browser sign-in in progress: the instance and the flag that cancels it.
    sign_in: Option<(String, Arc<AtomicBool>)>,
    /// A pasted-code sign-in that opened the browser and waits for the user to paste the code: the instance and the
    /// pending sign-in. Nothing is stored until the code is accepted; Cancel or the wait limit drops it.
    pending_code: Option<(String, PendingSignIn)>,
    /// Counts pasted-code sign-ins started, so a timer only ever drops the sign-in it was started for.
    pending_nonce: u64,
    /// Set when the wait limit passed while a code was being checked: a failed check then drops the sign-in.
    pending_expired: bool,
    /// Where the user pastes the code of a pasted-code sign-in.
    code_input: Entity<InputState>,
    /// Whether the selected instance has a stored account, read once per selection (not per render).
    account_cache: Option<(String, bool)>,
    /// An FTP Test connection in progress (on its own thread): which run it is and the flag that cancels it.
    ftp_test: Option<(u64, Arc<AtomicBool>)>,
    /// Counts FTP tests started, so a result only lands for the test it belongs to.
    ftp_test_nonce: u64,
    /// The last FTP test's result line (whether it worked, and the line), for the selected instance.
    ftp_test_result: Option<(bool, String)>,
    /// The form's edit stamp when that result arrived: a different stamp means the form was edited since.
    ftp_test_stamp: u64,

    _subs: Vec<Subscription>,
}

impl Drop for DestinationSettingsWindow {
    fn drop(&mut self) {
        if let Some((_, cancel)) = &self.sign_in {
            cancel.store(true, Ordering::Relaxed);
        }
        self.cancel_ftp_test();
    }
}

#[derive(Default)]
struct OpenWindow(Option<WindowHandle<DestinationSettingsWindow>>);
impl Global for OpenWindow {}

/// Opens the Destination settings window, or activates it if already open.
pub fn open(cx: &mut App) {
    open_tab(TAB_INSTANCES, cx);
}

/// Opens the Destination settings window directly on a specific tab (one of the `TAB_*` constants).
pub fn open_tab(tab: usize, cx: &mut App) {
    if !crate::upload::uploader_settings_enabled() {
        return;
    }
    cx.default_global::<OpenWindow>();
    if let Some(handle) = cx.global::<OpenWindow>().0
        && handle
            .update(cx, |view, window, cx| {
                view.tab = tab.min(TABS.len() - 1);
                view.open_combo = None;
                cx.notify();
                window.activate_window();
            })
            .is_ok()
    {
        return;
    }
    // A request while the window is opening asks for its tab too, once it is open.
    let Some(opening) = sharex_ui::single_window::begin_with("destination routes", cx, move |handle: &WindowHandle<DestinationSettingsWindow>, cx| {
        let _ = handle.update(cx, |view, window, cx| {
            view.tab = tab.min(TABS.len() - 1);
            view.open_combo = None;
            cx.notify();
            window.activate_window();
        });
    }) else {
        return;
    };
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(1020.0), px(700.0)), cx);
    let title = SharedString::from(tr(m::DestinationRoutesWindow_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(820.0), px(540.0))),
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let result = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so a second request after it finds it open.
        cx.global_mut::<OpenWindow>().0 = window.window_handle().downcast();
        window.on_window_should_close(cx, closing);
        cx.new(|cx| DestinationSettingsWindow::new(tab.min(TABS.len() - 1), window, cx))
    });
    opening.detached(result, "destination settings window", cx);
}

/// Closing the window, by its caption's close button or Escape.
fn closing(_: &mut Window, cx: &mut gpui::App) -> bool {
    crate::main_window::refresh(cx);
    true
}

/// A catalog string with its `{0}`, `{1}` ... placeholders filled in from `args`, in one pass, so an argument that
/// itself holds `{1}` (an instance name, say) is never filled in again.
pub(crate) fn fill(key: Key, args: &[&str]) -> String {
    let template = tr(key);
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let arg = rest.find('}').and_then(|close| Some((close, args.get(rest[1..close].parse::<usize>().ok()?)?)));
        match arg {
            Some((close, arg)) => {
                out.push_str(arg);
                rest = &rest[close + 1..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The name of a premade file type in the UI language.
fn premade_name(ft: PremadeFileType) -> &'static str {
    tr(match ft {
        PremadeFileType::Images => m::DestinationRoutesWindow_FileTypeImages,
        PremadeFileType::Videos => m::DestinationRoutesWindow_FileTypeVideos,
        PremadeFileType::Audio => m::DestinationRoutesWindow_FileTypeAudio,
        PremadeFileType::Text => m::DestinationRoutesWindow_FileTypeText,
        PremadeFileType::Documents => m::DestinationRoutesWindow_FileTypeDocuments,
        PremadeFileType::Archives => m::DestinationRoutesWindow_FileTypeArchives,
        PremadeFileType::OtherFiles => m::DestinationRoutesWindow_FileTypeOtherFiles,
    })
}

/// The name of a file type as the window shows it: a premade type in the UI language, a custom type by its own name.
pub(crate) fn file_type_name(table: &FileTypeRouteTable, ft: &FileTypeRef) -> String {
    match ft {
        FileTypeRef::Premade(pm) => premade_name(*pm).to_string(),
        FileTypeRef::Custom(_) => table.file_type_name(ft),
    }
}

/// What kind of data an uploader takes, as the target and uploader lists show it after the uploader's name.
fn service_kind(svc: UploaderService) -> &'static str {
    tr(match svc {
        UploaderService::Image(_) => m::DestinationRoutesWindow_KindImage,
        UploaderService::Text(_) => m::DestinationRoutesWindow_KindText,
        UploaderService::File(_) => m::DestinationRoutesWindow_KindFile,
    })
}

/// Parses comma-, semicolon-, or whitespace-separated extensions into normalized lowercase strings without leading dots.
pub(crate) fn parse_extension_list(raw: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for token in raw.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = normalize_extension(trimmed).ok_or_else(|| fill(m::DestinationRoutesWindow_InvalidExtension, &[trimmed]))?;
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    if out.is_empty() {
        return Err(tr(m::DestinationRoutesWindow_NoExtension).into());
    }
    Ok(out)
}

/// Builds the ordered list of selectable targets for extension overrides:
/// named `#8868` instances first, then built-in uploaders, then legacy custom uploaders.
pub(crate) fn build_target_options(table: &FileTypeRouteTable, uploaders: &UploadersConfig) -> Vec<TargetOption> {
    let mut options = Vec::new();
    for inst in &table.instances {
        let svc_label = UploaderService::from_identifier(&inst.uploader)
            .map(|s| s.service_name())
            .unwrap_or(&inst.uploader);
        options.push(TargetOption {
            key: format!("{INSTANCE_TARGET_PREFIX}{}", inst.id),
            label: fill(m::DestinationRoutesWindow_TargetInstance, &[&inst.name, svc_label]),
        });
    }
    for svc in UploaderService::all() {
        let kind = service_kind(svc);
        let key = svc.identifier().to_string();
        if !options.iter().any(|o| o.key.eq_ignore_ascii_case(&key)) {
            options.push(TargetOption {
                key,
                label: format!("{} [{kind}]", svc.service_name()),
            });
        }
    }
    for item in &uploaders.custom_uploaders_list {
        let name = item.display_name();
        if name.trim().is_empty() {
            continue;
        }
        let key = format!("{CUSTOM_TARGET_PREFIX}{name}");
        if !options.iter().any(|o| o.key.eq_ignore_ascii_case(&key)) {
            options.push(TargetOption {
                key,
                label: fill(m::DestinationRoutesWindow_TargetCustom, &[&name]),
            });
        }
    }
    options
}

fn build_uploader_kind_options() -> Vec<UploaderKindOption> {
    let mut out = Vec::new();
    for svc in UploaderService::all() {
        let id = svc.identifier().to_string();
        if !out.iter().any(|o: &UploaderKindOption| o.id.eq_ignore_ascii_case(&id)) {
            let kind = service_kind(svc);
            out.push(UploaderKindOption { id, label: format!("{} [{kind}]", svc.service_name()) });
        }
    }
    if !out.iter().any(|o| o.id.eq_ignore_ascii_case("CustomUploader")) {
        out.push(UploaderKindOption { id: "CustomUploader".into(), label: tr(m::DestinationRoutesWindow_CustomUploaderAll).into() });
    }
    out
}

/// Explains how `file_name` will be routed against the current table, uploaders, and default task destinations.
pub(crate) fn explain_filename_summary(
    file_name: &str,
    table: &FileTypeRouteTable,
    uploaders: &UploadersConfig,
    dests: &Destinations,
    filters: &[sharex_core::settings::UploaderFilter],
) -> (bool, String, String) {
    let trimmed = file_name.trim();
    if trimmed.is_empty() {
        return (true, tr(m::DestinationRoutesWindow_TestEmpty).into(), String::new());
    }
    match resolve_upload_route_for_task(uploaders, dests, table, &[], filters, None, DataKind::File, trimmed) {
        RouteOutcome::Resolved(res) => {
            let source = match &res.source {
                RouteSource::ExplicitOverride => tr(m::DestinationRoutesWindow_SourceExplicitOverride).to_string(),
                RouteSource::TaskOverride { file_type } => fill(m::DestinationRoutesWindow_SourceTaskOverride, &[file_type]),
                RouteSource::FileTypeRoute { extension } => fill(m::DestinationRoutesWindow_SourceExtensionOverride, &[extension]),
                RouteSource::DestinationRoute { file_type } => fill(m::DestinationRoutesWindow_SourceFileTypeRoute, &[file_type]),
                RouteSource::LegacyUploaderFilter { uploader } => fill(m::DestinationRoutesWindow_SourceLegacyUploaderFilter, &[uploader]),
                RouteSource::CategoryDefault(_) => tr(m::DestinationRoutesWindow_SourceCategoryDefault).to_string(),
            };
            let headline = format!("{}  ->  {}", trimmed, res.target.display_name());
            let detail = fill(m::DestinationRoutesWindow_TestDetail, &[&source, &res.rule_description, &res.target.describe()]);
            (true, headline, detail)
        }
        RouteOutcome::BrokenRoute { extension, missing_target } => (
            false,
            fill(m::DestinationRoutesWindow_BrokenRoute, &[&extension, &missing_target]),
            tr(m::DestinationRoutesWindow_BrokenRouteDetail).into(),
        ),
    }
}

/// Validates and parses JSON settings for a destination instance.
pub(crate) fn parse_instance_settings_json(raw: &str) -> Result<Value, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    let val: Value = serde_json::from_str(trimmed).map_err(|e| fill(m::DestinationRoutesWindow_InvalidJson, &[&e.to_string()]))?;
    if !val.is_object() {
        return Err(tr(m::DestinationRoutesWindow_SettingsNotObject).into());
    }
    Ok(val)
}

fn describe_route_target(raw_target: &str, table: &FileTypeRouteTable, uploaders: &UploadersConfig) -> (bool, String) {
    match RouteTarget::resolve_with_table(raw_target, uploaders, table) {
        Ok(t) => (true, t.describe()),
        Err(_) => (false, fill(m::DestinationRoutesWindow_MissingTarget, &[raw_target])),
    }
}

fn premade_extension_preview(ft: PremadeFileType) -> String {
    let exts = ft.extensions();
    if exts.is_empty() {
        return tr(m::DestinationRoutesWindow_CatchAllExtensions).into();
    }
    let shown: Vec<String> = exts.iter().take(10).map(|e| format!(".{e}")).collect();
    if exts.len() > 10 {
        fill(m::DestinationRoutesWindow_MoreExtensions, &[&shown.join(", "), &(exts.len() - 10).to_string()])
    } else {
        shown.join(", ")
    }
}

impl DestinationSettingsWindow {
    fn new(tab: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        let make_input = |value: &str, notify_on_change: bool, window: &mut Window, cx: &mut Context<Self>, subs: &mut Vec<Subscription>| {
            let state = cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()));
            if notify_on_change {
                subs.push(cx.subscribe(&state, |_: &mut Self, _, e: &InputEvent, cx| {
                    if matches!(e, InputEvent::Change) {
                        cx.notify();
                    }
                }));
            }
            state
        };

        let ext_input = make_input("", false, window, cx, &mut subs);
        let ext_search = make_input("", true, window, cx, &mut subs);
        let test_file_input = make_input("recording.mp4", true, window, cx, &mut subs);
        let custom_name_input = make_input("", false, window, cx, &mut subs);
        let custom_exts_input = make_input("", false, window, cx, &mut subs);
        let new_inst_name_input = make_input("", false, window, cx, &mut subs);
        let rename_input = make_input("", false, window, cx, &mut subs);
        let code_input = make_input("", false, window, cx, &mut subs);
        let settings_json_input = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).default_value("{}".to_string())));

        let (initial_target, first_inst_id, first_inst_name, first_inst_json, first_inst_uploader) = {
            let state = AppState::get(cx);
            let table = state.routes.snapshot();
            let options = build_target_options(&table, &state.uploaders);
            let target = options.first().map(|o| o.key.clone()).unwrap_or_else(|| "Dropbox".into());
            let first = table.instances.first();
            (
                target,
                first.map(|i| i.id.clone()),
                first.map(|i| i.name.clone()).unwrap_or_default(),
                first
                    .and_then(|i| serde_json::to_string_pretty(&i.settings).ok())
                    .unwrap_or_else(|| "{}".into()),
                first.map(|i| i.uploader.clone()).unwrap_or_default(),
            )
        };

        if !first_inst_name.is_empty() {
            rename_input.set_text(first_inst_name, window, cx);
            settings_json_input.set_text(first_inst_json, window, cx);
        }

        // Same fallback as `select_instance`: settings that are not an object open in the JSON editor.
        let mut initial_error = None;
        let form = if first_inst_id.is_none() {
            None
        } else {
            match parse_instance_settings_json(settings_json_input.read(cx).value().as_ref()) {
                Ok(v) => Some(SettingsForm::build(&v, &first_inst_uploader, window, cx)),
                Err(e) => {
                    initial_error = Some(e);
                    None
                }
            }
        };
        let status = match initial_error {
            Some(e) => (StatusKind::Error, e),
            None => (
                StatusKind::Info,
                tr(m::DestinationRoutesWindow_StatusIntro).into(),
            ),
        };
        let json_view = status.0 == StatusKind::Error;

        Self {
            tab,
            open_combo: None,
            status,
            focus: sharex_ui::focus::initial_focus(window, cx),
            ext_input,
            ext_target_key: initial_target,
            ext_search,
            test_file_input,
            add_route_ft_key: None,
            add_route_inst_id: None,
            custom_name_input,
            custom_exts_input,
            selected_instance_id: first_inst_id,
            new_inst_name_input,
            new_inst_uploader: "AmazonS3".into(),
            rename_input,
            settings_json_input,
            form,
            json_view,
            replacement_inst_id: None,
            migration_preview: None,
            sign_in: None,
            pending_code: None,
            pending_nonce: 0,
            pending_expired: false,
            code_input,
            account_cache: None,
            ftp_test: None,
            ftp_test_nonce: 0,
            ftp_test_result: None,
            ftp_test_stamp: 0,
            _subs: subs,
        }
    }

    fn set_status(&mut self, kind: StatusKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.status = (kind, msg.into());
        cx.notify();
    }

    fn select_instance(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_instance_id = id.clone();
        self.account_cache = None;
        // A test of another instance, or of the form as it was before this rebuild, never reports into the new one.
        self.cancel_ftp_test();
        self.ftp_test_result = None;
        self.replacement_inst_id = None;
        self.open_combo = None;
        let table = AppState::get(cx).routes.snapshot();
        if let Some(inst) = id.as_deref().and_then(|i| table.instance_by_id(i)) {
            let name = inst.name.clone();
            let json = serde_json::to_string_pretty(&inst.settings).unwrap_or_else(|_| "{}".into());
            self.rename_input.set_text(name, window, cx);
            self.settings_json_input.set_text(json, window, cx);
        } else {
            self.rename_input.set_text(String::new(), window, cx);
            self.settings_json_input.set_text("{}".to_string(), window, cx);
        }
        // Settings the form cannot show (not an object) fall back to the JSON editor, never a stale form.
        if let Err(e) = self.rebuild_form(window, cx) {
            self.set_status(StatusKind::Error, e, cx);
        }
        cx.notify();
    }

    /// Rebuilds the Settings form from the settings JSON text (no form when no instance is selected). Invalid JSON
    /// is an `Err` with the same message the JSON Apply button gives; the old form is dropped and the JSON editor
    /// takes over (`json_view`), so a form of another instance is never shown or applied.
    fn rebuild_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        if self.selected_instance_id.is_none() {
            self.form = None;
            return Ok(());
        }
        let raw = self.settings_json_input.read(cx).value().to_string();
        match parse_instance_settings_json(&raw) {
            Ok(parsed) => {
                let uploader = self
                    .selected_instance_id
                    .as_deref()
                    .and_then(|id| AppState::get(cx).routes.snapshot().instance_by_id(id).map(|i| i.uploader.clone()))
                    .unwrap_or_default();
                self.form = Some(SettingsForm::build(&parsed, &uploader, window, cx));
                Ok(())
            }
            Err(e) => {
                self.form = None;
                self.json_view = true;
                Err(e)
            }
        }
    }

    /// Switches between the Settings form and the raw JSON editor. Form to JSON writes the form's edits into the JSON
    /// text first (a number box holding no number stays in the form with its error). A credential typed into a
    /// password box and not applied yet is never written into the unmasked JSON text: the switch is refused with a
    /// message asking to Apply first. JSON to form re-reads the text (invalid JSON shows its error and stays in the
    /// JSON view).
    fn toggle_json_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.json_view {
            match self.rebuild_form(window, cx) {
                Ok(()) => {
                    self.json_view = false;
                    cx.notify();
                }
                Err(e) => self.set_status(StatusKind::Error, e, cx),
            }
        } else {
            if let Some(form) = &self.form {
                if form.has_unapplied_secret(cx) {
                    return self.set_status(
                        StatusKind::Error,
                        tr(m::DestinationRoutesWindow_UnappliedCredential),
                        cx,
                    );
                }
                match form.edited_settings(cx) {
                    Ok(v) => {
                        let json = serde_json::to_string_pretty(&v).unwrap_or_else(|_| "{}".into());
                        self.settings_json_input.set_text(json, window, cx);
                    }
                    Err(e) => return self.set_status(StatusKind::Error, e, cx),
                }
            }
            self.json_view = true;
            cx.notify();
        }
    }

    /// Whether the selected instance's editor (form or JSON text) differs from the settings stored for it (the
    /// stored value, sealed markers included, not whatever the editor was last rebuilt from).
    fn settings_editor_dirty(&self, stored: &Value, cx: &App) -> bool {
        if self.json_view || self.form.is_none() {
            match parse_instance_settings_json(self.settings_json_input.read(cx).value().as_ref()) {
                Ok(v) => v != *stored,
                Err(_) => true,
            }
        } else {
            self.form
                .as_ref()
                .is_some_and(|f| f.edited_settings(cx).map_or(true, |v| v != *stored))
        }
    }

    /// Apply in the form view: the form's edits go through the same path as the JSON Apply button, then the form is
    /// rebuilt from what was stored (a typed credential shows as the sealed marker).
    fn save_selected_instance_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let edited = match form.edited_settings(cx) {
            Ok(v) => v,
            Err(e) => return self.set_status(StatusKind::Error, e, cx),
        };
        if !self.commit_instance_settings(edited, cx) {
            return;
        }
        if let Some(id) = self.selected_instance_id.clone() {
            self.select_instance(Some(id), window, cx);
        }
    }

    /// Cancels a running FTP test and forgets it, so its result is ignored when it arrives.
    fn cancel_ftp_test(&mut self) {
        if let Some((_, cancel)) = self.ftp_test.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Test connection on the FTP page: connects with the account as edited now (unapplied edits included), on a
    /// background thread. A typed password stays in memory and goes to the thread; a sealed one is read from the
    /// secret store on that thread, only for the stored host, port, user name and protocol.
    fn start_ftp_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ftp_test.is_some() {
            return;
        }
        let Some(id) = self.selected_instance_id.clone() else { return };
        let Some(form) = &self.form else { return };
        let fail = |this: &mut Self, msg: String, cx: &mut Context<Self>| {
            this.ftp_test_stamp = this.form.as_ref().map_or(0, |f| f.edit_stamp(cx));
            this.ftp_test_result = Some((false, msg));
            cx.notify();
        };
        let edited = match form.edited_settings(cx) {
            Ok(v) => v,
            Err(e) => return fail(self, e, cx),
        };
        let stamp = form.edit_stamp(cx);
        let (stored, base, known_hosts, store) = {
            let state = AppState::get(cx);
            (
                state.routes.snapshot().instance_by_id(&id).cloned(),
                state.uploaders.clone(),
                state.paths.sftp_known_hosts_file(),
                state.secrets.clone(),
            )
        };
        let Some(stored) = stored else { return };
        let request = match TestRequest::new(&stored, edited, base, known_hosts) {
            Ok(r) => r,
            Err(e) => return fail(self, e, cx),
        };
        if let Err(e) = ftp_view::precheck(&request.account, &request.known_hosts) {
            return fail(self, e, cx);
        }
        self.ftp_test_nonce += 1;
        let nonce = self.ftp_test_nonce;
        let cancel = Arc::new(AtomicBool::new(false));
        self.ftp_test = Some((nonce, cancel.clone()));
        self.ftp_test_result = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let (ok, line) = sharex_ui::large_stack::spawn("ftp-test", move || ftp_view::run_test(request, store.as_ref(), cancel))
                .await
                .unwrap_or_else(|e| (false, e.to_string()));
            let _ = this.update_in(cx, |this, _, cx| {
                if this.ftp_test.as_ref().is_some_and(|(n, _)| *n == nonce) {
                    this.ftp_test = None;
                    this.ftp_test_stamp = stamp;
                    this.ftp_test_result = Some((ok, line));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---- Extension routes tab actions ----

    fn save_extension_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw_exts = self.ext_input.read(cx).value().to_string();
        let exts = match parse_extension_list(&raw_exts) {
            Ok(v) => v,
            Err(e) => {
                self.set_status(StatusKind::Error, e, cx);
                return;
            }
        };
        let target_key = self.ext_target_key.clone();
        let uploaders = AppState::get(cx).uploaders.clone();
        let mut saved = Vec::new();
        let res = AppState::get(cx).routes.update(|table| {
            let target = RouteTarget::resolve_with_table(&target_key, &uploaders, table)
                .map_err(|e| e.to_string())?;
            for ext in &exts {
                table.set(ext, &target)?;
                saved.push(format!(".{ext}"));
            }
            Ok::<String, String>(target.display_name())
        });
        match res {
            Ok(target_name) => {
                self.ext_input.set_text(String::new(), window, cx);
                self.open_combo = None;
                self.set_status(StatusKind::Success, fill(m::DestinationRoutesWindow_Routed, &[&saved.join(", "), &target_name]), cx);
            }
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    fn edit_extension_route(&mut self, ext: String, target: String, window: &mut Window, cx: &mut Context<Self>) {
        self.ext_input.set_text(ext.clone(), window, cx);
        self.ext_target_key = target;
        self.open_combo = None;
        self.set_status(StatusKind::Info, fill(m::DestinationRoutesWindow_LoadedExtension, &[&ext]), cx);
    }

    fn remove_extension_route(&mut self, ext: String, cx: &mut Context<Self>) {
        let res = AppState::get(cx).routes.remove_route(&ext);
        match res {
            Ok(true) => self.set_status(StatusKind::Success, fill(m::DestinationRoutesWindow_RemovedExtensionRoute, &[&ext]), cx),
            Ok(false) => self.set_status(StatusKind::Info, fill(m::DestinationRoutesWindow_NoExtensionRoute, &[&ext]), cx),
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    // ---- File type routes tab actions ----

    fn update_destination_route(&mut self, ft: FileTypeRef, instance_id: String, cx: &mut Context<Self>) {
        let res = AppState::get(cx).routes.update(|table| {
            table.set_destination_route(ft.clone(), &instance_id)?;
            let ft_name = file_type_name(table, &ft);
            let inst_name = table.instance_by_id(&instance_id).map(|i| i.name.clone()).unwrap_or(instance_id);
            Ok::<String, String>(fill(m::DestinationRoutesWindow_Routed, &[&ft_name, &inst_name]))
        });
        self.open_combo = None;
        match res {
            Ok(msg) => self.set_status(StatusKind::Success, msg, cx),
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    fn remove_destination_route(&mut self, ft: FileTypeRef, cx: &mut Context<Self>) {
        let res = AppState::get(cx).routes.update(|table| {
            let name = file_type_name(table, &ft);
            table.remove_destination_route(&ft)?;
            Ok::<String, String>(fill(m::DestinationRoutesWindow_RemovedFileTypeRoute, &[&name]))
        });
        self.open_combo = None;
        match res {
            Ok(msg) => self.set_status(StatusKind::Success, msg, cx),
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    fn add_file_type_route(&mut self, cx: &mut Context<Self>) {
        let Some(ft_key) = self.add_route_ft_key.clone() else {
            self.set_status(StatusKind::Error, tr(m::DestinationRoutesWindow_SelectFileType), cx);
            return;
        };
        let Some(inst_id) = self.add_route_inst_id.clone() else {
            self.set_status(StatusKind::Error, fill(m::DestinationRoutesWindow_SelectInstance, &[tr(m::DestinationRoutesWindow_DestinationInstances)]), cx);
            return;
        };
        let Some(ft) = FileTypeRef::from_key(&ft_key) else {
            self.set_status(StatusKind::Error, fill(m::DestinationRoutesWindow_UnknownFileType, &[&ft_key]), cx);
            return;
        };
        self.add_route_ft_key = None;
        self.add_route_inst_id = None;
        self.update_destination_route(ft, inst_id, cx);
    }

    fn add_custom_file_type(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.custom_name_input.read(cx).value().to_string();
        let raw_exts = self.custom_exts_input.read(cx).value().to_string();
        let exts = match parse_extension_list(&raw_exts) {
            Ok(v) => v,
            Err(e) => {
                self.set_status(StatusKind::Error, e, cx);
                return;
            }
        };
        let res = AppState::get(cx).routes.update(|table| {
            let refs: Vec<&str> = exts.iter().map(String::as_str).collect();
            let ct = table.add_custom_file_type(&name, &refs)?;
            Ok::<CustomFileType, String>(ct)
        });
        match res {
            Ok(ct) => {
                self.custom_name_input.set_text(String::new(), window, cx);
                self.custom_exts_input.set_text(String::new(), window, cx);
                self.set_status(
                    StatusKind::Success,
                    fill(m::DestinationRoutesWindow_AddedCustomFileType, &[&ct.name, &ct.extensions.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(", ")]),
                    cx,
                );
            }
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    fn remove_custom_file_type(&mut self, id: String, cx: &mut Context<Self>) {
        let res = AppState::get(cx).routes.update(|table| {
            let name = table.custom_file_types.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_else(|| id.clone());
            table.routes.retain(|r| r.file_type != FileTypeRef::Custom(id.clone()));
            table.custom_file_types.retain(|c| c.id != id);
            Ok::<String, String>(fill(m::DestinationRoutesWindow_RemovedCustomFileType, &[&name]))
        });
        match res {
            Ok(msg) => self.set_status(StatusKind::Success, msg, cx),
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    // ---- Destination instances and Migration tab actions ----

    fn add_instance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_inst_name_input.read(cx).value().to_string();
        let uploader = self.new_inst_uploader.clone();
        // The new instance starts from the current settings; its credentials go to the secret store, not the file.
        let (uploaders, secrets) = (AppState::get(cx).uploaders.clone(), AppState::get(cx).secrets.clone());
        let res = AppState::get(cx)
            .routes
            .update(|table| table.add_instance_from_config(&name, &uploader, &uploaders, None, Some(secrets.as_ref())));
        match res {
            Ok(inst) => {
                self.new_inst_name_input.set_text(String::new(), window, cx);
                self.select_instance(Some(inst.id.clone()), window, cx);
                self.set_status(StatusKind::Success, fill(m::DestinationRoutesWindow_AddedInstance, &[&inst.name, &inst.uploader]), cx);
            }
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    fn duplicate_selected_instance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected_instance_id.clone() else { return };
        let secrets = AppState::get(cx).secrets.clone();
        let res = AppState::get(cx).routes.update(|table| table.duplicate_instance(&id, None, Some(secrets.as_ref())));
        match res {
            Ok(copy) => {
                self.select_instance(Some(copy.id.clone()), window, cx);
                self.set_status(StatusKind::Success, fill(m::DestinationRoutesWindow_Duplicated, &[&copy.name]), cx);
            }
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    fn rename_selected_instance(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected_instance_id.clone() else { return };
        let new_name = self.rename_input.read(cx).value().to_string();
        let res = AppState::get(cx).routes.update(|table| table.rename_instance(&id, &new_name));
        match res {
            Ok(()) => self.set_status(StatusKind::Success, fill(m::DestinationRoutesWindow_Renamed, &[new_name.trim()]), cx),
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    fn toggle_selected_accepts(&mut self, ft: PremadeFileType, cx: &mut Context<Self>) {
        let Some(id) = self.selected_instance_id.clone() else { return };
        let res = AppState::get(cx).routes.update(|table| {
            let Some(inst) = table.instance_by_id(&id) else {
                return Err(tr(m::DestinationRoutesWindow_InstanceGone).into());
            };
            let mut next = inst.accepts.clone();
            if next.contains(&ft) {
                next.retain(|p| *p != ft);
            } else {
                next.push(ft);
            }
            table.set_instance_accepts(&id, next)?;
            Ok::<(), String>(())
        });
        match res {
            Ok(()) => self.set_status(StatusKind::Success, fill(m::DestinationRoutesWindow_UpdatedAccepts, &[premade_name(ft)]), cx),
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    /// Apply in the JSON view. After a save the editor is reloaded from the sealed instance, like the form path, so a
    /// credential typed into the text never stays in the unmasked box.
    fn save_selected_instance_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_instance_id.is_none() {
            return;
        }
        let raw = self.settings_json_input.read(cx).value().to_string();
        let parsed = match parse_instance_settings_json(&raw) {
            Ok(v) => v,
            Err(e) => {
                self.set_status(StatusKind::Error, e, cx);
                return;
            }
        };
        if self.commit_instance_settings(parsed, cx)
            && let Some(id) = self.selected_instance_id.clone()
        {
            self.select_instance(Some(id), window, cx);
        }
    }

    /// Stores `parsed` as the selected instance's settings: credentials typed in go to the secret store, a sealed
    /// marker keeps the stored one. Returns whether it was saved. Shared by the JSON and form Apply buttons.
    fn commit_instance_settings(&mut self, parsed: Value, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.selected_instance_id.clone() else { return false };
        // Settings the upload path could not read are refused here, not silently ignored at upload time.
        let uploader = AppState::get(cx).routes.snapshot().instance_by_id(&id).map(|i| i.uploader.clone());
        if let Some(uploader) = uploader
            && let Err(e) = sharex_uploaders::instances::validate_instance_settings(&uploader, &parsed)
        {
            self.set_status(StatusKind::Error, fill(m::DestinationRoutesWindow_SettingsNotSaved, &[&e.to_string()]), cx);
            return false;
        }
        let secrets = AppState::get(cx).secrets.clone();
        let res = AppState::get(cx).routes.update(|table| {
            let Some(inst) = table.instances.iter_mut().find(|i| i.id == id) else {
                return Err(tr(m::DestinationRoutesWindow_InstanceGone).into());
            };
            let name = inst.name.clone();
            // Seal a copy and replace the instance only when that worked, so a failing store never leaves a typed
            // credential in the table to be written inline by a later save.
            let mut candidate = inst.clone();
            candidate.settings = parsed.clone();
            // Credentials typed in the editor go to the secret store; unchanged ones stay as they are.
            sharex_uploaders::instances::seal_instance(secrets.as_ref(), &mut candidate, None)
                .map_err(|e| fill(m::DestinationRoutesWindow_CredentialsNotStored, &[&name, &e.to_string()]))?;
            let dropped = ftp_view::is_ftp(&candidate.uploader) && ftp_view::sealed_secret_dropped(&parsed, &candidate.settings);
            *inst = candidate;
            let mut msg = fill(m::DestinationRoutesWindow_SavedSettings, &[&name]);
            if dropped {
                msg.push(' ');
                msg.push_str(tr(m::DestinationSettingsFtp_SecretCleared));
            }
            Ok::<String, String>(msg)
        });
        self.account_cache = None;
        match res {
            Ok(msg) => {
                self.set_status(StatusKind::Success, msg, cx);
                true
            }
            Err(e) => {
                self.set_status(StatusKind::Error, e, cx);
                false
            }
        }
    }

    /// Starts the browser sign-in of the selected OAuth 2.0 or OAuth 1.0a instance. The wait runs on the background
    /// executor, so a closed browser tab never blocks the window: it ends on the timeout or on Cancel.
    fn start_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected_instance_id.clone() else { return };
        if self.sign_in.is_some() {
            return;
        }
        let table = AppState::get(cx).routes.snapshot();
        let Some(inst) = table.instance_by_id(&id).cloned() else { return };
        if instance_oauth::is_oauth1_uploader(&inst.uploader) {
            let (secrets, legacy) = {
                let state = AppState::get(cx);
                let legacy = instance_oauth::legacy_oauth1_consumer_for(&inst.uploader, &state.uploaders);
                // Else ShareX's own key, which C# signs every account in with.
                let built_in = || sharex_uploaders::api_keys::oauth1_consumer(&inst.uploader).map(|(k, s)| (k.to_string(), s.to_string()));
                (state.secrets.clone(), legacy.or_else(built_in))
            };
            let consumer = match instance_oauth::resolve_oauth1_consumer(secrets.as_ref(), &inst, legacy) {
                Ok(consumer) => consumer,
                Err(e) => return self.set_status(StatusKind::Error, e, cx),
            };
            self.pending_code = None;
            let job = sign_in_job(cx);
            self.sign_in = Some((id.clone(), job.cancel.clone()));
            self.set_status(StatusKind::Info, fill(m::DestinationRoutesWindow_RequestingAuthorization, &[&inst.name]), cx);
            let uploader = inst.uploader.clone();
            let inst_for_cb = inst.clone();
            cx.spawn_in(window, async move |this, cx| {
                let result = sharex_ui::large_stack::spawn_fallible("instance-oauth1-begin", move || {
                    instance_oauth::begin_oauth1(&job, &uploader, consumer).map(|p| PendingSignIn::OAuth1(Box::new(p)))
                })
                .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.sign_in = None;
                    this.start_pasted_code(&inst_for_cb, result, window, cx);
                });
            })
            .detach();
            return;
        }
        let (secrets, legacy) = {
            let state = AppState::get(cx);
            let legacy = instance_oauth::legacy_client_for(&inst.uploader, &state.uploaders);
            // Else ShareX's own client, which C# signs every account in with.
            let built_in = || sharex_uploaders::api_keys::oauth2_client(&inst.uploader).map(|(id, s)| (id.to_string(), s.to_string()));
            (state.secrets.clone(), legacy.or_else(built_in))
        };
        let client = match instance_oauth::resolve_client(secrets.as_ref(), &inst, legacy) {
            Ok(client) => client,
            Err(e) => return self.set_status(StatusKind::Error, e, cx),
        };
        let Some(config) = instance_oauth::oauth2_client_config_for(&inst.uploader) else { return };
        if instance_oauth::sign_in_method_for(&inst) == instance_oauth::SignInMethod::PastedCode {
            let pending = instance_oauth::begin_pasted_code(&inst.uploader, client, &config).map(|p| PendingSignIn::OAuth2(Box::new(p)));
            return self.start_pasted_code(&inst, pending, window, cx);
        }
        self.pending_code = None;
        let job = sign_in_job(cx);
        self.sign_in = Some((id.clone(), job.cancel.clone()));
        self.set_status(StatusKind::Info, fill(m::DestinationRoutesWindow_WaitingForBrowserSignIn, &[&inst.name]), cx);
        let uploader = inst.uploader.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = sharex_ui::large_stack::spawn_fallible("instance-oauth-authorize", move || {
                instance_oauth::authorize_instance(&job, &uploader, client, &config, sharex_core::shell::open_url, SIGN_IN_TIMEOUT)
                    .map(CompletedSignIn::OAuth2)
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| this.finish_sign_in(id, result, window, cx));
        })
        .detach();
    }

    /// The pasted-code mechanism (Dropbox, Box, OneDrive, Gist, Imgur, and OAuth 1.0a Flickr): opens the provider's
    /// page and waits for the user to paste the code/verifier it shows.
    fn start_pasted_code(&mut self, inst: &DestinationInstance, pending: Result<PendingSignIn, String>, window: &mut Window, cx: &mut Context<Self>) {
        let id = inst.id.clone();
        let pending = match pending {
            Ok(p) => p,
            Err(e) => return self.set_status(StatusKind::Error, e, cx),
        };
        sharex_core::shell::open_url(pending.url());
        self.pending_nonce += 1;
        self.pending_expired = false;
        let nonce = self.pending_nonce;
        self.pending_code = Some((id, pending));
        self.code_input.set_text(String::new(), window, cx);
        self.set_status(
            StatusKind::Info,
            fill(m::DestinationRoutesWindow_ApproveInBrowser, &[&inst.name]),
            cx,
        );
        // The wait is bounded: an unused sign-in is dropped and nothing changes.
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PASTE_CODE_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| {
                if this.pending_nonce != nonce || this.pending_code.is_none() {
                    return;
                }
                if this.sign_in.is_none() {
                    this.pending_code = None;
                    this.set_status(StatusKind::Error, tr(m::DestinationRoutesWindow_SignInTimedOut), cx);
                } else {
                    // A code is being checked: let that finish, and drop the sign-in if it fails.
                    this.pending_expired = true;
                }
            });
        })
        .detach();
    }

    /// Exchanges the pasted code on the background executor. A wrong code keeps the pending sign-in so the user can paste again.
    fn submit_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sign_in.is_some() {
            return;
        }
        let Some((id, pending)) = self.pending_code.clone() else { return };
        let text = self.code_input.read(cx).value().to_string();
        let job = sign_in_job(cx);
        self.sign_in = Some((id.clone(), job.cancel.clone()));
        self.set_status(StatusKind::Info, tr(m::DestinationRoutesWindow_CheckingCodeWithProvider), cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = sharex_ui::large_stack::spawn_fallible("instance-oauth-code", move || match pending {
                PendingSignIn::OAuth2(p) => instance_oauth::complete_pasted_code(&job, &p, &text).map(CompletedSignIn::OAuth2),
                PendingSignIn::OAuth1(p) => instance_oauth::complete_oauth1(&job, &p, &text).map(CompletedSignIn::OAuth1),
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let failed = result.is_err();
                if !failed {
                    this.pending_code = None;
                    this.code_input.set_text(String::new(), window, cx);
                }
                this.finish_sign_in(id, result, window, cx);
                if failed && this.pending_expired {
                    this.pending_code = None;
                    this.set_status(StatusKind::Error, tr(m::DestinationRoutesWindow_SignInTimedOut), cx);
                }
            });
        })
        .detach();
    }

    fn cancel_pasted_code(&mut self, cx: &mut Context<Self>) {
        if self.pending_code.take().is_some() {
            self.set_status(StatusKind::Info, tr(m::DestinationRoutesWindow_SignInCancelled), cx);
        }
    }

    fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some((_, cancel)) = &self.sign_in {
            cancel.store(true, Ordering::Relaxed);
            self.set_status(StatusKind::Info, tr(m::DestinationRoutesWindow_CancellingSignIn), cx);
        }
    }

    /// Stores a finished sign-in in the instance as it is now (an edit made while the browser was open is kept).
    fn finish_sign_in(&mut self, id: String, result: Result<CompletedSignIn, String>, window: &mut Window, cx: &mut Context<Self>) {
        self.sign_in = None;
        let signed = match result {
            Ok(signed) => signed,
            Err(e) => return self.set_status(StatusKind::Error, fill(m::DestinationRoutesWindow_NothingChanged, &[&e]), cx),
        };
        let secrets = AppState::get(cx).secrets.clone();
        let table_before = AppState::get(cx).routes.snapshot();
        let stored_before = table_before.instance_by_id(&id).map(|i| i.settings.clone()).unwrap_or(Value::Null);
        let snapshot = table_before.instance_by_id(&id).and_then(|i| instance_oauth::snapshot_entry(secrets.as_ref(), i).ok());
        let res = AppState::get(cx).routes.update_or_undo(
            |table| {
                let Some(inst) = table.instances.iter_mut().find(|i| i.id == id) else {
                    return Err(tr(m::DestinationRoutesWindow_RemovedWhileSigningIn).to_string());
                };
                match &signed {
                    CompletedSignIn::OAuth2(s) => instance_oauth::commit_sign_in(secrets.as_ref(), inst, s)?,
                    CompletedSignIn::OAuth1(s) => instance_oauth::commit_oauth1_sign_in(secrets.as_ref(), inst, s)?,
                }
                Ok::<String, String>(inst.name.clone())
            },
            // The table could not be written: put the secret entry back too, so memory, file and keyring agree.
            || {
                if let Some(snapshot) = &snapshot {
                    instance_oauth::restore_entry(secrets.as_ref(), snapshot);
                }
            },
        );
        self.account_cache = None;
        match res {
            Ok(name) => {
                let mut msg = if signed.who().is_empty() {
                    fill(m::DestinationRoutesWindow_SignedInInstance, &[&name])
                } else {
                    fill(m::DestinationRoutesWindow_SignedInInstanceAs, &[&name, signed.who()])
                };
                if self.selected_instance_id.as_deref() == Some(id.as_str()) {
                    let edited = self.settings_editor_dirty(&stored_before, cx);
                    if edited {
                        // Keep what the user typed; Apply settings with the old text would drop the stored account.
                        msg.push(' ');
                        msg.push_str(tr(m::DestinationRoutesWindow_UnsavedEditsAfterSignIn));
                    } else {
                        self.select_instance(Some(id), window, cx);
                    }
                }
                self.set_status(StatusKind::Success, msg, cx);
            }
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    /// Deletes the selected instance's own tokens. Other instances and UploadersConfig.json are not touched.
    fn sign_out_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected_instance_id.clone() else { return };
        let secrets = AppState::get(cx).secrets.clone();
        let snapshot = AppState::get(cx)
            .routes
            .snapshot()
            .instance_by_id(&id)
            .and_then(|i| instance_oauth::snapshot_entry(secrets.as_ref(), i).ok());
        let res = AppState::get(cx).routes.update_or_undo(
            |table| {
                let Some(inst) = table.instances.iter_mut().find(|i| i.id == id) else {
                    return Err(tr(m::DestinationRoutesWindow_InstanceGone).to_string());
                };
                instance_oauth::sign_out_instance(secrets.as_ref(), inst)?;
                Ok::<String, String>(fill(m::DestinationRoutesWindow_SignedOut, &[&inst.name]))
            },
            || {
                if let Some(snapshot) = &snapshot {
                    instance_oauth::restore_entry(secrets.as_ref(), snapshot);
                }
            },
        );
        match res {
            Ok(msg) => {
                self.select_instance(Some(id), window, cx);
                self.set_status(StatusKind::Success, msg, cx);
            }
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    /// The Account row of an OAuth 2.0 instance: state, Sign in / Cancel, Sign out. Never shows a token.
    fn account_row(&mut self, inst: &DestinationInstance, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let signed_in = match &self.account_cache {
            Some((id, v)) if *id == inst.id => *v,
            _ => {
                let v = instance_oauth::is_signed_in(AppState::get(cx).secrets.as_ref(), inst);
                self.account_cache = Some((inst.id.clone(), v));
                v
            }
        };
        let running_here = self.sign_in.as_ref().is_some_and(|(id, _)| *id == inst.id);
        let waiting_code = self.pending_code.as_ref().is_some_and(|(id, _)| *id == inst.id);
        let busy = self.sign_in.is_some();
        let state = tr(if running_here && waiting_code {
            m::DestinationRoutesWindow_CheckingCode
        } else if running_here {
            m::DestinationRoutesWindow_WaitingForBrowser
        } else if waiting_code {
            m::DestinationRoutesWindow_WaitingForCode
        } else if signed_in {
            m::DestinationRoutesWindow_SignedIn
        } else {
            m::DestinationRoutesWindow_NotSignedIn
        });
        let can_sign_in = !busy;
        let sign_in_text = tr(if signed_in { m::DestinationRoutesWindow_SignInAgain } else { m::DestinationRoutesWindow_SignIn });
        let row = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(field_label(tr(m::DestinationRoutesWindow_Account), p))
            .child(badge(state, signed_in && !running_here && !waiting_code, p))
            .child(div().flex_1())
            .child(
                sharex_ui::a11y::name(compact_btn("sign-in-inst", !signed_in, can_sign_in, p), sign_in_text)
                    .child(sign_in_text)
                    .when(can_sign_in, |d| d.on_click(cx.listener(|this, _, w, cx| this.start_sign_in(w, cx)))),
            )
            .when(running_here && !waiting_code, |d| {
                d.child(sharex_ui::a11y::name(compact_btn("cancel-sign-in", false, true, p), tr(m::DestinationRoutesWindow_Cancel)).child(tr(m::DestinationRoutesWindow_Cancel)).on_click(cx.listener(|this, _, _, cx| this.cancel_sign_in(cx))))
            })
            .when(waiting_code && !running_here, |d| {
                d.child(sharex_ui::a11y::name(compact_btn("cancel-paste-code", false, true, p), tr(m::DestinationRoutesWindow_Cancel)).child(tr(m::DestinationRoutesWindow_Cancel)).on_click(cx.listener(|this, _, _, cx| this.cancel_pasted_code(cx))))
            })
            .child(
                sharex_ui::a11y::name(compact_btn("sign-out-inst", false, signed_in && !busy, p), tr(m::DestinationRoutesWindow_SignOut))
                    .child(tr(m::DestinationRoutesWindow_SignOut))
                    .when(signed_in && !busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.sign_out_selected(w, cx)))),
            );
        // The code box of a pasted-code sign-in: one line, never shown back after it is accepted.
        let code_row = waiting_code.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(field_label(tr(m::DestinationRoutesWindow_CodeLabel), p))
                .child(div().flex_1().child(dense_input(&self.code_input, tr(m::DestinationRoutesWindow_CodeWatermark), tr(m::DestinationRoutesWindow_Code), p, cx)))
                .child(
                    sharex_ui::a11y::name(compact_btn("submit-code", true, !busy, p), tr(m::DestinationRoutesWindow_SubmitCode))
                        .child(tr(m::DestinationRoutesWindow_SubmitCode))
                        .when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.submit_code(w, cx)))),
                )
        });
        div().flex().flex_col().gap(px(6.0)).child(row).children(code_row)
    }

    fn remove_selected_instance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected_instance_id.clone() else { return };
        let rep = self.replacement_inst_id.clone();
        let secrets = AppState::get(cx).secrets.clone();
        let res = AppState::get(cx).routes.update(|table| {
            let name = table.instance_by_id(&id).map(|i| i.name.clone()).unwrap_or_else(|| id.clone());
            table.remove_instance(&id, rep.as_deref(), Some(secrets.as_ref()))?;
            Ok::<String, String>(fill(m::DestinationRoutesWindow_RemovedInstance, &[&name]))
        });
        match res {
            Ok(msg) => {
                let next_id = AppState::get(cx).routes.snapshot().instances.first().map(|i| i.id.clone());
                self.select_instance(next_id, window, cx);
                self.set_status(StatusKind::Success, msg, cx);
            }
            Err(e) => self.set_status(StatusKind::Error, e, cx),
        }
    }

    fn preview_legacy_migration(&mut self, cx: &mut Context<Self>) {
        let state = AppState::get(cx);
        let result = migrate_from_legacy(&state.config, &state.hotkeys, &state.uploaders);
        let msg = fill(
            m::DestinationRoutesWindow_MigrationPreview,
            &[
                &result.report.created_instances.len().to_string(),
                &result.report.created_routes.len().to_string(),
                &result.report.hotkey_overrides.len().to_string(),
                &result.report.unmapped.len().to_string(),
            ],
        );
        self.migration_preview = Some(result.report);
        self.set_status(StatusKind::Info, msg, cx);
    }

    fn apply_legacy_migration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Refuse before anything is stored: a migration moves credentials into the secret store.
        if let Err(e) = instances::check_table_is_unmigrated(&AppState::get(cx).routes.snapshot()) {
            // A table migrated by an older build has no hotkey overrides: say so when some are missing.
            let s = AppState::get(cx);
            let preview = instances::migrate_from_legacy(&s.config, &s.hotkeys, &s.uploaders);
            let mut probe = s.hotkeys.clone();
            let missing = instances::repair_hotkey_overrides(&mut probe, &preview, &s.routes.snapshot()).changed;
            let mut msg = e.to_string();
            if missing > 0 {
                msg.push(' ');
                msg.push_str(&fill(m::DestinationRoutesWindow_MissingHotkeyOverrides, &[&missing.to_string()]));
            }
            self.set_status(StatusKind::Error, msg, cx);
            return;
        }
        // Sandbox saves nothing: refuse before the migration stores credentials in the real keyring.
        if AppState::get(cx).paths.sandbox {
            self.set_status(StatusKind::Error, tr(m::DestinationRoutesWindow_SandboxNoMigration), cx);
            return;
        }
        let (migrated, mut hotkeys, hotkeys_path, backup, sandbox, secrets) = {
            let s = AppState::get(cx);
            // Credentials go to the secret store; UploadersConfig.json is not changed.
            let migrated = instances::migrate_from_legacy_with_secrets(&s.config, &s.hotkeys, &s.uploaders, Some(s.secrets.as_ref()));
            let path = s.paths.hotkeys_config_file(s.config.custom_hotkeys_config_path.as_deref().unwrap_or(""));
            // The in-memory hotkeys: stale if another process saved HotkeysConfig.json since this app loaded it.
            (migrated, s.hotkeys.clone(), path, s.paths.backup_folder(), s.paths.sandbox, s.secrets.clone())
        };
        let report = migrated.report.clone();
        // Only HotkeysConfig.json and the table are written (SC-01): not AppState::save(), which rewrites every
        // settings file and runs TaskSettings::cleanup() on all hotkeys. A failure undoes the table, the hotkeys file
        // and the stored secrets.
        let res = instances::apply_migration(&AppState::get(cx).routes, sandbox, &hotkeys_path, Some(&backup), &mut hotkeys, &migrated, secrets.as_ref());
        if res.is_ok() {
            AppState::get_mut(cx).hotkeys = hotkeys;
        }
        match res {
            Ok(changed) => {
                let first_id = AppState::get(cx).routes.snapshot().instances.first().map(|i| i.id.clone());
                self.migration_preview = Some(report.clone());
                self.select_instance(first_id, window, cx);
                // Show the instances the migration created: they are the next step in the setup order.
                self.tab = TAB_INSTANCES;
                self.set_status(
                    StatusKind::Success,
                    fill(
                        m::DestinationRoutesWindow_MigrationApplied,
                        &[
                            &report.created_instances.len().to_string(),
                            &report.created_routes.len().to_string(),
                            &changed.to_string(),
                        ],
                    ),
                    cx,
                );
                // The migration is applied and persisted, so show what it made in the Migration report
                // window (#134, R008 §3.7). The preview above stays inline; a failed apply never gets here.
                crate::migration_report::show_migration_report(&report, cx);
            }
            Err(e) => self.set_status(StatusKind::Error, fill(m::DestinationRoutesWindow_MigrationNotApplied, &[&e.to_string()]), cx),
        }
    }
}

// --- Shared visual helpers (matching CustomUploaderSettings Fluent style) ---

fn field_label(text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
    div().text_size(px(12.0)).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text.into())
}

/// A text box with its watermark, named `name` for screen readers: the label in front of it, or its watermark where
/// it has none (D034).
fn dense_input(state: &Entity<InputState>, mark: &'static str, name: &'static str, p: &Palette, cx: &App) -> gpui::Div {
    text_box_for(&gpui::Focusable::focus_handle(state, cx), true, p)
        .min_h(px(32.0))
        .h(px(32.0))
        .px(px(8.0))
        .child(div().flex_1().relative().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(input(state), name), state)).children(watermark(state, mark, 0.0, cx)))
}

/// `Button.compact` (height 32, padding 10,4) holding a string, optionally primary; its text takes the colour of each
/// state, and a disabled primary button keeps the accent foreground.
fn compact_btn(id: impl Into<gpui::ElementId>, primary: bool, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    text_button_frame(id, if primary { ButtonContent::Primary } else { ButtonContent::Text }, enabled, p)
        .h(px(32.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .font_weight(FontWeight::NORMAL)
}

fn badge(text: impl Into<SharedString>, accent: bool, p: &Palette) -> gpui::Div {
    let fg = if accent { p.accent_foreground } else { p.text };
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(if accent { p.accent_border } else { p.border }))
        .when(accent, |d| d.bg(accent_gradient(p)))
        .when(!accent, |d| d.bg(hsla(p.background_toolbar)))
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hsla(fg))
        .child(text.into())
}

/// A combo list's click handler, which also closes it.
type Select = combo::OnSelect;

/// The keyboard of the combo `which` (`sharex_ui::combo`), opening and closing it through `open_combo`.
fn combo_keys(which: OpenCombo, open: bool, labels: Vec<SharedString>, selected: usize, enabled: bool, select: Select, cx: &mut Context<DestinationSettingsWindow>) -> ComboKeys {
    let set_open = by_value(cx, move |this: &mut DestinationSettingsWindow, open: bool, _, cx| {
        if open {
            this.open_combo = Some(which.clone());
        } else if this.open_combo.as_ref() == Some(&which) {
            this.open_combo = None;
        }
        cx.notify();
    });
    ComboKeys::new(open, labels, Some(selected), set_open, move |i, w, cx| select(i, w, cx)).enabled(enabled)
}

/// A sign-in's requests, through the proxy the application settings name.
fn sign_in_job(cx: &App) -> Job {
    Job { proxy: crate::upload::job_proxy(&AppState::get(cx).config), ..Job::default() }
}

impl DestinationSettingsWindow {
    fn render_extension_routes_tab(&mut self, table: &FileTypeRouteTable, uploaders: &UploadersConfig, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();
        let options = build_target_options(table, uploaders);
        let selected = options.iter().position(|o| o.key.eq_ignore_ascii_case(&self.ext_target_key));
        let selected_idx = selected.unwrap_or(0);
        // A target that is gone shows none, as Save route would not take the first one either.
        let selected_label = selected.map(|i| SharedString::from(options[i].label.clone()));
        let combo_open = self.open_combo == Some(OpenCombo::ExtTarget);

        // Target combo box
        let labels: Vec<SharedString> = options.iter().map(|o| SharedString::from(o.label.clone())).collect();
        let select: Select = {
            let keys: Vec<String> = options.iter().map(|o| o.key.clone()).collect();
            let entity = cx.entity().downgrade();
            Rc::new(move |idx, _, cx| {
                if let Some(key) = keys.get(idx).cloned() {
                    let _ = entity.update(cx, |this, cx| {
                        this.ext_target_key = key;
                        this.open_combo = None;
                        cx.notify();
                    });
                }
            })
        };
        let keys = combo_keys(OpenCombo::ExtTarget, combo_open, labels.clone(), selected_idx, !options.is_empty(), select.clone(), cx);
        // Named after its placeholder: it has no label (D034).
        let trigger = sharex_ui::a11y::name(combo("ext-target-combo", selected_label, tr(m::DestinationRoutesWindow_SelectTarget), !options.is_empty(), &p), tr(m::DestinationRoutesWindow_SelectTarget)).h(px(32.0)).when(!options.is_empty(), |d| {
            d.on_click(cx.listener(|this, _, _, cx| {
                this.open_combo = if this.open_combo == Some(OpenCombo::ExtTarget) { None } else { Some(OpenCombo::ExtTarget) };
                cx.notify();
            }))
        });
        let (trigger, list_keys) = combo::attach("ext-target-combo", trigger, keys, &p, window, cx);
        let mut target_combo = div().relative().w(px(320.0)).child(trigger);
        if combo_open {
            let list = combo_list("ext-target-list", labels, selected_idx, 320.0, list_keys, &p, move |i, w, cx| select(i, w, cx));
            target_combo = combo::with_drop_down(target_combo, list, 3);
        }

        // Card 1: Add / Edit Extension Override
        let add_card = card(&p)
            .gap(px(8.0))
            .child(card_title(tr(m::DestinationRoutesWindow_AddExtensionRoute), &p))
            .child(field_label(tr(m::DestinationRoutesWindow_AddExtensionRouteHelp), &p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(dense_input(&self.ext_input, tr(m::DestinationRoutesWindow_ExtensionsWatermark), tr(m::DestinationRoutesWindow_ExtensionsWatermark), &p, cx)))
                    .child(target_combo)
                    .child(
                        sharex_ui::a11y::name(compact_btn("save-ext-route", true, true, &p), tr(m::DestinationRoutesWindow_SaveRoute))
                            .child(icon(i::PLUS, 14.0, p.accent_foreground))
                            .child(tr(m::DestinationRoutesWindow_SaveRoute))
                            .on_click(cx.listener(|this, _, w, cx| this.save_extension_route(w, cx))),
                    )
                    .child(
                        sharex_ui::a11y::name(compact_btn("clear-ext-route", false, true, &p), tr(m::DestinationRoutesWindow_Clear))
                            .child(tr(m::DestinationRoutesWindow_Clear))
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.ext_input.set_text(String::new(), w, cx);
                                cx.notify();
                            })),
                    ),
            );

        // Card 2: Active Extension Overrides List
        let query = self.ext_search.read(cx).value().trim().to_lowercase();
        let filtered: Vec<_> = table
            .file_type_overrides
            .iter()
            .filter(|r| {
                if query.is_empty() {
                    return true;
                }
                let (_, desc) = describe_route_target(&r.target, table, uploaders);
                r.extension.to_lowercase().contains(&query) || r.target.to_lowercase().contains(&query) || desc.to_lowercase().contains(&query)
            })
            .collect();

        let scroll = sharex_ui::focus::keyed_scroll("ext-routes-list", window, cx);
        let mut list = sharex_ui::focus::scroll_viewer(div(), &scroll).id("ext-routes-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&scroll).flex().flex_col().gap(px(4.0));
        for (idx, r) in filtered.iter().enumerate() {
            let (ok, desc) = describe_route_target(&r.target, table, uploaders);
            let ext_edit = r.extension.clone();
            let target_edit = r.target.clone();
            let ext_del = r.extension.clone();
            list = list.child(
                div()
                    .id(("ext-route-row", idx))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(4.0))
                    .bg(hsla(p.background_main))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(badge(format!(".{}", r.extension), ok, &p))
                    .child(icon(i::ARROW_RIGHT, 14.0, p.text_secondary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(hsla(if ok { p.text } else { p.text_secondary }))
                            .child(desc),
                    )
                    .when(!ok, |d| d.child(icon(i::WARNING, 15.0, p.text_secondary)))
                    .child(
                        sharex_ui::a11y::name(compact_btn(("edit-ext", idx), false, true, &p), tr(m::DestinationRoutesWindow_Edit))
                            .h(px(28.0))
                            .child(button_icon(i::EDIT, 13.0, false, true, &p))
                            .child(tr(m::DestinationRoutesWindow_Edit))
                            .on_click(cx.listener(move |this, _, w, cx| this.edit_extension_route(ext_edit.clone(), target_edit.clone(), w, cx))),
                    )
                    .child(
                        sharex_ui::a11y::name(compact_btn(("del-ext", idx), false, true, &p), tr(m::AccessibleName_Remove))
                            .h(px(28.0))
                            .child(button_icon(i::TRASH, 13.0, false, true, &p))
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_extension_route(ext_del.clone(), cx))),
                    ),
            );
        }

        let routes_card = card(&p)
            .flex_1()
            .min_h(px(200.0))
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(card_title(tr(m::DestinationRoutesWindow_ActiveExtensionOverrides), &p))
                            .child(badge(format!("{}", table.file_type_overrides.len()), false, &p)),
                    )
                    .child(
                        div()
                            .w(px(240.0))
                            .child(
                                text_box_for(&gpui::Focusable::focus_handle(&self.ext_search, cx), true, &p)
                                    .relative()
                                    .min_h(px(30.0))
                                    .h(px(30.0))
                                    .pl(px(28.0))
                                    .child(div().absolute().left(px(8.0)).top_0().bottom_0().flex().items_center().child(icon(i::SEARCH, 14.0, p.text_secondary)))
                                    // Named after its watermark: it has no label (D034).
                                    .child(div().flex_1().relative().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(input(&self.ext_search), tr(m::DestinationRoutesWindow_FilterWatermark)), &self.ext_search)).children(watermark(&self.ext_search, tr(m::DestinationRoutesWindow_FilterWatermark), 0.0, cx))),
                            ),
                    ),
            )
            .child(if filtered.is_empty() {
                let msg = tr(if table.file_type_overrides.is_empty() {
                    m::DestinationRoutesWindow_NoExtensionOverrides
                } else {
                    m::DestinationRoutesWindow_NoExtensionOverridesMatch
                });
                div().flex_1().min_h(px(90.0)).relative().child(empty_state(i::FILTER, 24.0, p.text_secondary, msg, &p).px(px(16.0)).text_center()).into_any_element()
            } else {
                list.vertical_scroll_bar(&scroll, cx).into_any_element()
            });

        // Card 3: Live Route Tester
        let test_name = self.test_file_input.read(cx).value().to_string();
        let state = AppState::get(cx);
        let default_task = &state.config.default_task_settings;
        let dests = crate::upload::destinations(default_task);
        let filters = &default_task.upload().uploader_filters;
        let (ok, headline, detail) = explain_filename_summary(&test_name, table, uploaders, &dests, filters);
        let test_card = card(&p)
            .gap(px(6.0))
            .child(card_title(tr(m::DestinationRoutesWindow_TestFileRouting), &p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(260.0)).child(dense_input(&self.test_file_input, tr(m::DestinationRoutesWindow_FileNameWatermark), tr(m::DestinationRoutesWindow_FileNameWatermark), &p, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(icon(if ok { i::CIRCLE_CHECK } else { i::WARNING }, 14.0, if ok { p.accent_icon } else { p.text_secondary }))
                                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(headline)),
                            )
                            .when(!detail.is_empty(), |d| d.child(field_label(detail, &p))),
                    ),
            );

        div().flex_1().min_h_0().flex().flex_col().gap(px(10.0)).child(add_card).child(routes_card).child(test_card).into_any_element()
    }

    fn render_file_type_routes_tab(&mut self, table: &FileTypeRouteTable, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();

        // Build unrouted file types for the "Add route" bar
        let mut unrouted: Vec<(String, String, FileTypeRef)> = Vec::new();
        for ct in &table.custom_file_types {
            let ft = FileTypeRef::Custom(ct.id.clone());
            if !table.routes.iter().any(|r| r.file_type == ft) {
                unrouted.push((ft.to_key(), fill(m::DestinationRoutesWindow_CustomFileTypeName, &[&ct.name]), ft));
            }
        }
        for pm in PremadeFileType::ALL {
            let ft = FileTypeRef::Premade(pm);
            if !table.routes.iter().any(|r| r.file_type == ft) {
                unrouted.push((ft.to_key(), premade_name(pm).to_string(), ft));
            }
        }

        let selected_ft_idx = self
            .add_route_ft_key
            .as_deref()
            .and_then(|k| unrouted.iter().position(|(key, _, _)| key == k))
            .unwrap_or(0);
        let active_add_ft = unrouted.get(selected_ft_idx).cloned();
        // Add route takes the type that shows, also when the one picked is no longer in the list.
        self.add_route_ft_key = active_add_ft.as_ref().map(|(k, _, _)| k.clone());

        let add_compat: Vec<&DestinationInstance> = active_add_ft
            .as_ref()
            .map(|(_, _, ft)| table.compatible_instances_for(ft))
            .unwrap_or_default();
        let add_inst_idx = self
            .add_route_inst_id
            .as_deref()
            .and_then(|id| add_compat.iter().position(|i| i.id == id))
            .unwrap_or(0);
        if (self.add_route_inst_id.is_none() || add_compat.iter().all(|i| Some(i.id.as_str()) != self.add_route_inst_id.as_deref()))
            && let Some(first) = add_compat.first()
        {
            self.add_route_inst_id = Some(first.id.clone());
        }

        let ft_open = self.open_combo == Some(OpenCombo::AddRouteFileType);
        let ft_labels: Vec<SharedString> = unrouted.iter().map(|(_, l, _)| SharedString::from(l.clone())).collect();
        let ft_select: Select = {
            let keys: Vec<String> = unrouted.iter().map(|(k, _, _)| k.clone()).collect();
            let entity = cx.entity().downgrade();
            Rc::new(move |idx, _, cx| {
                if let Some(k) = keys.get(idx).cloned() {
                    let _ = entity.update(cx, |this, cx| {
                        this.add_route_ft_key = Some(k);
                        this.add_route_inst_id = None;
                        this.open_combo = None;
                        cx.notify();
                    });
                }
            })
        };
        let keys = combo_keys(OpenCombo::AddRouteFileType, ft_open, ft_labels.clone(), selected_ft_idx, !unrouted.is_empty(), ft_select.clone(), cx);
        let trigger = combo(
            "add-route-ft-combo",
            active_add_ft.as_ref().map(|(_, label, _)| SharedString::from(label.clone())),
            tr(m::DestinationRoutesWindow_AllTypesRouted),
            !unrouted.is_empty(),
            &p,
        )
        .h(px(32.0))
        .when(!unrouted.is_empty(), |d| {
            d.on_click(cx.listener(|this, _, _, cx| {
                this.open_combo = if this.open_combo == Some(OpenCombo::AddRouteFileType) { None } else { Some(OpenCombo::AddRouteFileType) };
                cx.notify();
            }))
        });
        let (trigger, list_keys) = combo::attach("add-route-ft-combo", trigger, keys, &p, window, cx);
        let mut ft_combo = div().relative().w(px(210.0)).child(trigger);
        if ft_open {
            let list = combo_list("add-route-ft-list", ft_labels, selected_ft_idx, 210.0, list_keys, &p, move |i, w, cx| ft_select(i, w, cx));
            ft_combo = combo::with_drop_down(ft_combo, list, 3);
        }

        let inst_open = self.open_combo == Some(OpenCombo::AddRouteInstance);
        let inst_labels: Vec<SharedString> = add_compat.iter().map(|i| SharedString::from(format!("{} [{}]", i.name, i.uploader))).collect();
        let inst_select: Select = {
            let ids: Vec<String> = add_compat.iter().map(|i| i.id.clone()).collect();
            let entity = cx.entity().downgrade();
            Rc::new(move |idx, _, cx| {
                if let Some(id) = ids.get(idx).cloned() {
                    let _ = entity.update(cx, |this, cx| {
                        this.add_route_inst_id = Some(id);
                        this.open_combo = None;
                        cx.notify();
                    });
                }
            })
        };
        let keys = combo_keys(OpenCombo::AddRouteInstance, inst_open, inst_labels.clone(), add_inst_idx, !add_compat.is_empty(), inst_select.clone(), cx);
        let trigger = combo(
            "add-route-inst-combo",
            add_compat.get(add_inst_idx).map(|i| SharedString::from(format!("{} [{}]", i.name, i.uploader))),
            tr(m::DestinationRoutesWindow_NoCompatibleInstances),
            !add_compat.is_empty(),
            &p,
        )
        .h(px(32.0))
        .when(!add_compat.is_empty(), |d| {
            d.on_click(cx.listener(|this, _, _, cx| {
                this.open_combo = if this.open_combo == Some(OpenCombo::AddRouteInstance) { None } else { Some(OpenCombo::AddRouteInstance) };
                cx.notify();
            }))
        });
        let (trigger, list_keys) = combo::attach("add-route-inst-combo", trigger, keys, &p, window, cx);
        let mut inst_combo = div().relative().w(px(260.0)).child(trigger);
        if inst_open {
            let list = combo_list("add-route-inst-list", inst_labels, add_inst_idx, 260.0, list_keys, &p, move |i, w, cx| inst_select(i, w, cx));
            inst_combo = combo::with_drop_down(inst_combo, list, 3);
        }

        let scroll = sharex_ui::focus::keyed_scroll("dest-routes-list", window, cx);
        let mut route_rows = sharex_ui::focus::scroll_viewer(div(), &scroll).id("dest-routes-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&scroll).flex().flex_col().gap(px(5.0));
        for (idx, route) in table.routes.iter().enumerate() {
            let ft_key = route.file_type.to_key();
            let ft_name = file_type_name(table, &route.file_type);
            let exts_desc = match &route.file_type {
                FileTypeRef::Premade(pm) => premade_extension_preview(*pm),
                FileTypeRef::Custom(id) => table
                    .custom_file_types
                    .iter()
                    .find(|c| c.id == *id)
                    .map(|c| c.extensions.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(", "))
                    .unwrap_or_default(),
            };
            let compat = table.compatible_instances_for(&route.file_type);
            let cur_idx = compat.iter().position(|i| i.id == route.instance_id).unwrap_or(0);
            let cur_label = table
                .instance_by_id(&route.instance_id)
                .map(|i| SharedString::from(format!("{} [{}]", i.name, i.uploader)));
            let is_other = route.file_type == FileTypeRef::Premade(PremadeFileType::OtherFiles);
            let row_open = self.open_combo.as_ref() == Some(&OpenCombo::RouteRow(ft_key.clone()));

            let key_toggle = ft_key.clone();
            let row_labels: Vec<SharedString> = compat.iter().map(|i| SharedString::from(format!("{} [{}]", i.name, i.uploader))).collect();
            let row_select: Select = {
                let ids: Vec<String> = compat.iter().map(|i| i.id.clone()).collect();
                let ft_clone = route.file_type.clone();
                let entity = cx.entity().downgrade();
                Rc::new(move |sel, _, cx| {
                    if let Some(id) = ids.get(sel).cloned() {
                        let ft_inner = ft_clone.clone();
                        let _ = entity.update(cx, |this, cx| this.update_destination_route(ft_inner, id, cx));
                    }
                })
            };
            let keys = combo_keys(OpenCombo::RouteRow(ft_key.clone()), row_open, row_labels.clone(), cur_idx, !compat.is_empty(), row_select.clone(), cx);
            // Named after the file type in front of it (D034).
            let trigger = sharex_ui::a11y::name(combo(("route-inst-combo", idx), cur_label, tr(m::DestinationRoutesWindow_MissingInstance), !compat.is_empty(), &p), ft_name.clone()).h(px(30.0)).when(!compat.is_empty(), |d| {
                d.on_click(cx.listener(move |this, _, _, cx| {
                    let target = OpenCombo::RouteRow(key_toggle.clone());
                    this.open_combo = if this.open_combo.as_ref() == Some(&target) { None } else { Some(target) };
                    cx.notify();
                }))
            });
            let (trigger, list_keys) = combo::attach(("route-inst-combo", idx), trigger, keys, &p, window, cx);
            let mut row_combo = div().relative().w(px(260.0)).child(trigger);
            if row_open {
                let list = combo_list(("route-inst-list", idx), row_labels, cur_idx, 260.0, list_keys, &p, move |i, w, cx| row_select(i, w, cx));
                row_combo = combo::with_drop_down(row_combo, list, 3);
            }

            let ft_del = route.file_type.clone();
            route_rows = route_rows.child(
                div()
                    .id(("dest-route-row", idx))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(4.0))
                    .bg(hsla(p.background_main))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child(ft_name))
                                    .when(is_other, |d| d.child(badge(tr(m::DestinationRoutesWindow_CatchAll), false, &p))),
                            )
                            .child(field_label(exts_desc, &p)),
                    )
                    .child(row_combo)
                    .child(
                        sharex_ui::a11y::name(compact_btn(("remove-dest-route", idx), false, !is_other, &p), tr(m::AccessibleName_Remove))
                            .h(px(30.0))
                            .child(button_icon(i::TRASH, 13.0, false, !is_other, &p))
                            .when(!is_other, |d| d.on_click(cx.listener(move |this, _, _, cx| this.remove_destination_route(ft_del.clone(), cx)))),
                    ),
            );
        }

        let can_add = active_add_ft.is_some() && !add_compat.is_empty();
        let routing_card = card(&p)
            .flex_1()
            .min_h(px(220.0))
            .gap(px(8.0))
            .child(card_title(tr(m::DestinationRoutesWindow_FileTypeRoutes), &p))
            .child(field_label(fill(m::DestinationRoutesWindow_FileTypeRoutesHelp, &[premade_name(PremadeFileType::OtherFiles)]), &p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(ft_combo)
                    .child(inst_combo)
                    .child(
                        sharex_ui::a11y::name(compact_btn("add-dest-route", true, can_add, &p), tr(m::DestinationRoutesWindow_AddRoute))
                            .child(icon(i::PLUS, 14.0, p.accent_foreground))
                            .child(tr(m::DestinationRoutesWindow_AddRoute))
                            .when(can_add, |d| d.on_click(cx.listener(|this, _, _, cx| this.add_file_type_route(cx)))),
                    ),
            )
            .child(if table.routes.is_empty() {
                div()
                    .flex_1()
                    .min_h(px(100.0))
                    .relative()
                    .child(empty_state(
                        i::DESTINATIONS,
                        24.0,
                        p.text_secondary,
                        fill(m::DestinationRoutesWindow_NoFileTypeRoutes, &[tr(m::DestinationRoutesWindow_DestinationInstances), tr(m::DestinationRoutesWindow_Migration)]),
                        &p,
                    )
                    .px(px(16.0))
                    .text_center())
                    .into_any_element()
            } else {
                route_rows.vertical_scroll_bar(&scroll, cx).into_any_element()
            });

        // Custom file types card
        let mut custom_list = div().flex().flex_col().gap(px(4.0));
        for (idx, ct) in table.custom_file_types.iter().enumerate() {
            let ct_id = ct.id.clone();
            let exts = ct.extensions.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(", ");
            let kinds = ct.kind().into_iter().map(premade_name).collect::<Vec<_>>().join(", ");
            custom_list = custom_list.child(
                div()
                    .id(("custom-ft-row", idx))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .bg(hsla(p.background_main))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(badge(ct.name.clone(), true, &p))
                    .child(div().flex_1().font_weight(FontWeight::NORMAL).child(exts))
                    .child(field_label(fill(m::DestinationRoutesWindow_CustomFileTypeKind, &[&kinds]), &p))
                    .child(
                        sharex_ui::a11y::name(compact_btn(("del-custom-ft", idx), false, true, &p), tr(m::AccessibleName_Remove))
                            .h(px(28.0))
                            .child(button_icon(i::TRASH, 13.0, false, true, &p))
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_custom_file_type(ct_id.clone(), cx))),
                    ),
            );
        }

        let custom_card = card(&p)
            .gap(px(8.0))
            .child(card_title(tr(m::DestinationRoutesWindow_CustomFileTypes), &p))
            .child(field_label(tr(m::DestinationRoutesWindow_CustomFileTypesHelp), &p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(180.0)).child(dense_input(&self.custom_name_input, tr(m::DestinationRoutesWindow_CustomNameWatermark), tr(m::DestinationRoutesWindow_CustomNameWatermark), &p, cx)))
                    .child(div().flex_1().child(dense_input(&self.custom_exts_input, tr(m::DestinationRoutesWindow_CustomExtensionsWatermark), tr(m::DestinationRoutesWindow_CustomExtensionsWatermark), &p, cx)))
                    .child(
                        sharex_ui::a11y::name(compact_btn("add-custom-ft", true, true, &p), tr(m::DestinationRoutesWindow_AddCustomType))
                            .child(icon(i::PLUS, 14.0, p.accent_foreground))
                            .child(tr(m::DestinationRoutesWindow_AddCustomType))
                            .on_click(cx.listener(|this, _, w, cx| this.add_custom_file_type(w, cx))),
                    ),
            )
            .when(!table.custom_file_types.is_empty(), |d| d.child(custom_list));

        div().flex_1().min_h_0().flex().flex_col().gap(px(10.0)).child(routing_card).child(custom_card).into_any_element()
    }

    fn render_instances_tab(&mut self, table: &FileTypeRouteTable, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();
        let kinds = build_uploader_kind_options();
        let kind_idx = kinds.iter().position(|k| k.id.eq_ignore_ascii_case(&self.new_inst_uploader)).unwrap_or(0);

        // New instance uploader combo
        let kind_open = self.open_combo == Some(OpenCombo::NewInstanceUploader);
        let kind_labels: Vec<SharedString> = kinds.iter().map(|k| SharedString::from(k.label.clone())).collect();
        let kind_select: Select = {
            let ids: Vec<String> = kinds.iter().map(|k| k.id.clone()).collect();
            let entity = cx.entity().downgrade();
            Rc::new(move |sel, _, cx| {
                if let Some(id) = ids.get(sel).cloned() {
                    let _ = entity.update(cx, |this, cx| {
                        this.new_inst_uploader = id;
                        this.open_combo = None;
                        cx.notify();
                    });
                }
            })
        };
        let keys = combo_keys(OpenCombo::NewInstanceUploader, kind_open, kind_labels.clone(), kind_idx, true, kind_select.clone(), cx);
        // Named after its placeholder: it has no label (D034).
        let trigger = sharex_ui::a11y::name(combo("new-inst-uploader", kinds.get(kind_idx).map(|k| SharedString::from(k.label.clone())), tr(m::DestinationRoutesWindow_Uploader), true, &p), tr(m::DestinationRoutesWindow_Uploader)).h(px(32.0)).on_click(cx.listener(|this, _, _, cx| {
            this.open_combo = if this.open_combo == Some(OpenCombo::NewInstanceUploader) { None } else { Some(OpenCombo::NewInstanceUploader) };
            cx.notify();
        }));
        let (trigger, list_keys) = combo::attach("new-inst-uploader", trigger, keys, &p, window, cx);
        let mut kind_combo = div().relative().w_full().child(trigger);
        if kind_open {
            let list = combo_list("new-inst-uploader-list", kind_labels, kind_idx, 260.0, list_keys, &p, move |i, w, cx| kind_select(i, w, cx));
            kind_combo = combo::with_drop_down(kind_combo, list, 3);
        }

        // Left sidebar: instances list + create new
        // A list as the app's others (a `ListBox`): one tab stop, the arrow keys move the selection.
        let focus = sharex_ui::focus::list_focus("instances-list", window, cx);
        let scroll = sharex_ui::focus::keyed_scroll("instances-list", window, cx);
        let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
        let ids: Vec<String> = table.instances.iter().map(|i| i.id.clone()).collect();
        let current = sharex_ui::focus::keyboard_item(ids.iter().position(|id| self.selected_instance_id.as_deref() == Some(id.as_str())), ids.len());
        let view = cx.entity().downgrade();
        let to = scroll.clone();
        let count = ids.len();
        let select = move |idx: usize, window: &mut Window, cx: &mut gpui::App| {
            to.scroll_to_item(idx);
            let _ = view.update(cx, |this, cx| this.select_instance(Some(ids[idx].clone()), window, cx));
        };
        let inst_list = sharex_ui::a11y::list_box(div().id("instances-list"), count).track_scroll(&scroll);
        let mut inst_list = sharex_ui::focus::list_keys(inst_list, &focus, count, current, sharex_ui::focus::ListKind::Vertical, select).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(3.0));
        // Keyed by index, as the item elements are.
        let pointer = sharex_ui::list_item::pointer("instances-list", |k| k.parse::<usize>().is_ok_and(|i| i < count), window, cx);
        for (idx, inst) in table.instances.iter().enumerate() {
            let selected = self.selected_instance_id.as_deref() == Some(inst.id.as_str());
            let focus = focus.clone();
            let fg = if selected { p.accent_foreground } else { p.text };
            let sub_fg = if selected { p.accent_foreground } else { p.text_secondary };
            let id_click = inst.id.clone();
            inst_list = inst_list.child(
                sharex_ui::a11y::OptionA11y::new(inst.name.clone(), idx, selected, focus.is_focused(window) && current == Some(idx))
                    .apply(div().id(("inst-item", idx))).map(sharex_ui::focus::list_item)
                    .relative()
                    .rounded(px(4.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .when(selected, |d| d.bg(accent_gradient(&p)))
                    .map(|d| sharex_ui::list_item::hover_fill(d, SharedString::from(idx.to_string()), (!selected).then_some(p.control_background_hover), &pointer, window, cx))
                    .child(div().text_color(hsla(fg)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(inst.name.clone()))
                    .child(div().text_size(px(11.0)).font_weight(FontWeight::NORMAL).text_color(hsla(sub_fg)).child(inst.uploader.clone()))
                    .when(ring && current == Some(idx), |d| d.child(sharex_ui::combo::focus_ring(&p)))
                    // A list as the app's others: it selects as the button goes down (`ListBox`).
                    .map(|d| {
                        let view = cx.entity().downgrade();
                        sharex_ui::focus::select_on_press(d, &focus, idx, current, move |w, cx| {
                            let _ = view.update(cx, |this, cx| this.select_instance(Some(id_click.clone()), w, cx));
                        })
                    }),
            );
        }

        let sidebar = card(&p)
            .w(px(280.0))
            .flex_none()
            .gap(px(8.0))
            .child(card_title(tr(m::DestinationRoutesWindow_DestinationInstances), &p))
            .child(dense_input(&self.new_inst_name_input, tr(m::DestinationRoutesWindow_InstanceNameWatermark), tr(m::DestinationRoutesWindow_InstanceNameWatermark), &p, cx))
            .child(kind_combo)
            .child(
                sharex_ui::a11y::name(compact_btn("add-inst", true, true, &p), tr(m::DestinationRoutesWindow_AddInstance))
                    .w_full()
                    .child(icon(i::PLUS, 14.0, p.accent_foreground))
                    .child(tr(m::DestinationRoutesWindow_AddInstance))
                    .on_click(cx.listener(|this, _, w, cx| this.add_instance(w, cx))),
            )
            .child(if table.instances.is_empty() {
                div().flex_1().min_h(px(120.0)).relative().child(empty_state(i::SERVER, 22.0, p.text_secondary, tr(m::DestinationRoutesWindow_NoInstances), &p).px(px(16.0)).text_center()).into_any_element()
            } else {
                inst_list.child(sharex_ui::list_item::exit_tracker(&pointer)).vertical_scroll_bar(&scroll, cx).into_any_element()
            });

        // Right panel: selected instance editor
        let selected = self.selected_instance_id.as_deref().and_then(|id| table.instance_by_id(id));
        let editor_card = match selected {
            Some(inst) => {
                let max_accepts = instances::max_accepts_for_uploader(&inst.uploader, &inst.settings);
                let mut accepts_row = div().flex().flex_wrap().gap(px(6.0));
                for pm in PremadeFileType::ALL {
                    let supported = max_accepts.contains(&pm);
                    let active = inst.accepts.contains(&pm);
                    accepts_row = accepts_row.child(
                        sharex_ui::a11y::name(compact_btn(("accept-chip", pm as usize), active, supported, &p), premade_name(pm))
                            .h(px(28.0))
                            .px(px(8.0))
                            .child(premade_name(pm))
                            .when(supported, |d| d.on_click(cx.listener(move |this, _, _, cx| this.toggle_selected_accepts(pm, cx)))),
                    );
                }

                // Check if referenced by any route -> offer compatible replacement picker
                let uses = table.uses_of_instance(&inst.id);
                let replacements: Vec<&DestinationInstance> = table
                    .instances
                    .iter()
                    .filter(|cand| cand.id != inst.id && table.can_replace_in(cand, &uses).is_ok())
                    .collect();
                let rep_idx = self
                    .replacement_inst_id
                    .as_deref()
                    .and_then(|id| replacements.iter().position(|r| r.id == id))
                    .unwrap_or(0);
                // Remove takes the replacement that shows, also when the one picked can't be one any more.
                if !uses.is_empty() {
                    self.replacement_inst_id = replacements.get(rep_idx).map(|r| r.id.clone());
                }

                let rep_open = self.open_combo == Some(OpenCombo::RemoveReplacement);
                let rep_labels: Vec<SharedString> = replacements.iter().map(|r| SharedString::from(r.name.clone())).collect();
                let rep_select: Select = {
                    let ids: Vec<String> = replacements.iter().map(|r| r.id.clone()).collect();
                    let entity = cx.entity().downgrade();
                    Rc::new(move |sel, _, cx| {
                        if let Some(id) = ids.get(sel).cloned() {
                            let _ = entity.update(cx, |this, cx| {
                                this.replacement_inst_id = Some(id);
                                this.open_combo = None;
                                cx.notify();
                            });
                        }
                    })
                };
                let keys = combo_keys(OpenCombo::RemoveReplacement, rep_open, rep_labels.clone(), rep_idx, !replacements.is_empty(), rep_select.clone(), cx);
                // Named after the label in front of it (D034).
                let trigger = sharex_ui::a11y::name(
                    combo(
                        "rep-inst-combo",
                        replacements.get(rep_idx).map(|r| SharedString::from(r.name.clone())),
                        tr(m::DestinationRoutesWindow_NoCompatibleReplacement),
                        !replacements.is_empty(),
                        &p,
                    ),
                    tr(m::DestinationRoutesWindow_ReplaceRoutesWithName),
                )
                .h(px(30.0))
                .when(!replacements.is_empty(), |d| {
                    d.on_click(cx.listener(|this, _, _, cx| {
                        this.open_combo = if this.open_combo == Some(OpenCombo::RemoveReplacement) { None } else { Some(OpenCombo::RemoveReplacement) };
                        cx.notify();
                    }))
                });
                let (trigger, list_keys) = combo::attach("rep-inst-combo", trigger, keys, &p, window, cx);
                let mut rep_combo = div().relative().w(px(220.0)).child(trigger);
                if rep_open {
                    let list = combo_list("rep-inst-list", rep_labels, rep_idx, 220.0, list_keys, &p, move |i, w, cx| rep_select(i, w, cx));
                    rep_combo = combo::with_drop_down(rep_combo, list, 3);
                }

                let can_remove = uses.is_empty() || !replacements.is_empty();
                let json_toggle_text = tr(if self.json_view { m::DestinationRoutesWindow_EditAsForm } else { m::DestinationRoutesWindow_EditAsJson });
                let account_row = instance_oauth::account_key_for(&inst.uploader).is_some().then(|| self.account_row(inst, &p, cx));
                let settings_editor = if self.json_view || self.form.is_none() {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(field_label(tr(m::DestinationRoutesWindow_SettingsJsonLabel), &p))
                        .child(
                            text_box_for(&gpui::Focusable::focus_handle(&self.settings_json_input, cx), true, &p)
                                .flex_1()
                                .min_h(px(120.0))
                                .relative()
                                .text_font(sharex_ui::fonts::monospace())
                                .child(
                                    // Pinned to the box's edges: the box's own height is the text box's single-line
                                    // height, grown by flex, so a percentage height here would be one line tall.
                                    div()
                                        .absolute()
                                        .top(px(6.0))
                                        .left(px(6.0))
                                        .right(px(6.0))
                                        .bottom(px(6.0))
                                        // Named after the label above it (D034).
                                        .child(sharex_ui::text_area::wrap_room(&self.settings_json_input, sharex_ui::text_menu::textarea(Textarea::new(&self.settings_json_input).appearance(false).aria_label(tr(m::DestinationRoutesWindow_SettingsJsonName)).h_full(), &self.settings_json_input), cx))
                                        .children(textarea_watermark(&self.settings_json_input, "{ }", 0.0, 0.0, cx)),
                                ),
                        )
                } else {
                    let s3_open = match self.open_combo {
                        Some(OpenCombo::S3Endpoints) => Some(S3Combo::Endpoints),
                        Some(OpenCombo::S3StorageClass) => Some(S3Combo::StorageClass),
                        _ => None,
                    };
                    let s3_page = self.form.as_ref().is_some_and(|f| f.is_s3_page());
                    let ftp_page = self.form.as_ref().is_some_and(|f| f.is_ftp_page());
                    // A result describes the account as it was tested: any edit since makes it stale.
                    if self.ftp_test_result.is_some() && self.form.as_ref().is_some_and(|f| f.edit_stamp(cx) != self.ftp_test_stamp) {
                        self.ftp_test_result = None;
                    }
                    let ftp_open = match self.open_combo {
                        Some(OpenCombo::FtpProtocol) => Some(FtpCombo::Protocol),
                        Some(OpenCombo::FtpBrowserProtocol) => Some(FtpCombo::BrowserProtocol),
                        Some(OpenCombo::FtpEncryption) => Some(FtpCombo::Encryption),
                        _ => None,
                    };
                    let body = match &self.form {
                        Some(form) if ftp_page => ftp_view::render(
                            form,
                            &p,
                            "inst-field",
                            ftp_open,
                            TestUi {
                                running: self.ftp_test.is_some(),
                                result: self.ftp_test_result.as_ref().map(|(ok, line)| (*ok, line.as_str())),
                            },
                            FtpHooks {
                                on_check: |this: &mut Self, index, on, cx| {
                                    if let Some(form) = this.form.as_mut() {
                                        form.set_check(index, on);
                                    }
                                    cx.notify();
                                },
                                set_open: |this: &mut Self, which, open, cx| {
                                    let combo = match which {
                                        FtpCombo::Protocol => OpenCombo::FtpProtocol,
                                        FtpCombo::BrowserProtocol => OpenCombo::FtpBrowserProtocol,
                                        FtpCombo::Encryption => OpenCombo::FtpEncryption,
                                    };
                                    if open {
                                        this.open_combo = Some(combo);
                                    } else if this.open_combo.as_ref() == Some(&combo) {
                                        this.open_combo = None;
                                    }
                                    cx.notify();
                                },
                                on_test: |this: &mut Self, w, cx| this.start_ftp_test(w, cx),
                            },
                            window,
                            cx,
                        ),
                        Some(form) if s3_page => s3_view::render(
                            form,
                            &p,
                            "inst-field",
                            s3_open,
                            S3Hooks {
                                on_check: |this: &mut Self, index, on, cx| {
                                    if let Some(form) = this.form.as_mut() {
                                        form.set_check(index, on);
                                    }
                                    cx.notify();
                                },
                                set_open: |this: &mut Self, which, open, cx| {
                                    let combo = match which {
                                        S3Combo::Endpoints => OpenCombo::S3Endpoints,
                                        S3Combo::StorageClass => OpenCombo::S3StorageClass,
                                    };
                                    if open {
                                        this.open_combo = Some(combo);
                                    } else if this.open_combo.as_ref() == Some(&combo) {
                                        this.open_combo = None;
                                    }
                                    cx.notify();
                                },
                            },
                            window,
                            cx,
                        ),
                        Some(form) => {
                            let open_choice = match self.open_combo {
                                Some(OpenCombo::FormChoice(idx)) => Some(idx),
                                _ => None,
                            };
                            form.render(
                                &p,
                                "inst-field",
                                open_choice,
                                window,
                                cx,
                                |this: &mut Self, index, on, cx| {
                                    if let Some(form) = this.form.as_mut() {
                                        form.set_check(index, on);
                                    }
                                    cx.notify();
                                },
                                |this: &mut Self, index, open, cx| {
                                    let combo = OpenCombo::FormChoice(index);
                                    if open {
                                        this.open_combo = Some(combo);
                                    } else if this.open_combo.as_ref() == Some(&combo) {
                                        this.open_combo = None;
                                    }
                                    cx.notify();
                                },
                                |this: &mut Self, index, choice_idx, cx| {
                                    if let Some(form) = this.form.as_mut() {
                                        form.set_choice(index, choice_idx);
                                    }
                                    this.open_combo = None;
                                    cx.notify();
                                },
                            )
                        }
                        None => div(),
                    };
                    // The rows scroll inside the card; the action bar below stays on screen.
                    let viewer = sharex_ui::focus::keyed_scroll("inst-settings-scroll", window, cx);
                    let scroll = sharex_ui::focus::scroll_viewer(div(), &viewer).id("inst-settings-scroll").flex_1().min_h_0().overflow_y_scroll().track_scroll(&viewer).child(body).vertical_scroll_bar(&viewer, cx);
                    if s3_page || ftp_page {
                        // These pages bring their own title and cards.
                        div().flex_1().min_h_0().flex().flex_col().child(scroll)
                    } else {
                        card(&p).flex_1().min_h_0().gap(px(8.0)).child(card_title(tr(sharex_l10n::uploaders::DestinationSettings_Settings), &p)).child(scroll)
                    }
                };
                card(&p)
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_1().child(card_title(format!("{}  [{}]", inst.name, inst.uploader), &p)))
                            .child(
                                sharex_ui::a11y::name(compact_btn("dup-inst", false, true, &p), tr(m::DestinationRoutesWindow_Duplicate))
                                    .child(button_icon(i::COPY, 14.0, false, true, &p))
                                    .child(tr(m::DestinationRoutesWindow_Duplicate))
                                    .on_click(cx.listener(|this, _, w, cx| this.duplicate_selected_instance(w, cx))),
                            ),
                    )
                    .child(field_label(fill(m::DestinationRoutesWindow_StableId, &[&inst.id]), &p))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().flex_1().child(dense_input(&self.rename_input, tr(m::DestinationRoutesWindow_InstanceName), tr(m::DestinationRoutesWindow_InstanceName), &p, cx)))
                            .child(
                                sharex_ui::a11y::name(compact_btn("rename-inst", false, true, &p), tr(m::DestinationRoutesWindow_Rename))
                                    .child(tr(m::DestinationRoutesWindow_Rename))
                                    .on_click(cx.listener(|this, _, _, cx| this.rename_selected_instance(cx))),
                            ),
                    )
                    .child(field_label(tr(m::DestinationRoutesWindow_AcceptedFileTypes), &p))
                    .child(accepts_row)
                    .children(account_row)
                    .child(settings_editor)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                sharex_ui::a11y::name(compact_btn("save-inst-json", true, true, &p), tr(m::DestinationRoutesWindow_ApplySettings))
                                    .child(icon(i::SAVE, 14.0, p.accent_foreground).on_accent(true))
                                    .child(tr(m::DestinationRoutesWindow_ApplySettings))
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        if this.json_view {
                                            this.save_selected_instance_settings(w, cx)
                                        } else {
                                            this.save_selected_instance_form(w, cx)
                                        }
                                    })),
                            )
                            .child(
                                sharex_ui::a11y::name(compact_btn("toggle-inst-json", false, true, &p), json_toggle_text)
                                    .child(json_toggle_text)
                                    .on_click(cx.listener(|this, _, w, cx| this.toggle_json_view(w, cx))),
                            )
                            .child(div().flex_1())
                            .when(!uses.is_empty(), |d| d.child(field_label(tr(m::DestinationRoutesWindow_ReplaceRoutesWith), &p)).child(rep_combo))
                            .child(
                                sharex_ui::a11y::name(compact_btn("remove-inst", false, can_remove, &p), tr(m::DestinationRoutesWindow_Remove))
                                    .child(button_icon(i::TRASH, 14.0, false, can_remove, &p))
                                    .child(tr(m::DestinationRoutesWindow_Remove))
                                    .when(can_remove, |d| d.on_click(cx.listener(|this, _, w, cx| this.remove_selected_instance(w, cx)))),
                            ),
                    )
            }
            None => card(&p)
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(icon(i::SERVER, 28.0, p.text_secondary))
                .child(field_label(fill(m::DestinationRoutesWindow_SelectInstanceHint, &[tr(m::DestinationRoutesWindow_Migration)]), &p).text_center()),
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .gap(px(10.0))
            .child(sidebar)
            // No wider than the space left: a long hint (some translations) wraps instead of pushing the card out.
            .child(editor_card.min_w_0())
            .into_any_element()
    }

    fn render_migration_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();
        let mut mig_card = card(&p)
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(card_title(tr(m::DestinationRoutesWindow_MigrateTitle), &p)))
                    .child(
                        sharex_ui::a11y::name(compact_btn("preview-mig", false, true, &p), tr(m::DestinationRoutesWindow_PreviewMigration))
                            .child(button_icon(i::EYE, 14.0, false, true, &p))
                            .child(tr(m::DestinationRoutesWindow_PreviewMigration))
                            .on_click(cx.listener(|this, _, _, cx| this.preview_legacy_migration(cx))),
                    )
                    .child(
                        sharex_ui::a11y::name(compact_btn("apply-mig", true, true, &p), tr(m::DestinationRoutesWindow_ApplyMigration))
                            .child(icon(i::DOWNLOAD, 14.0, p.accent_foreground).on_accent(true))
                            .child(tr(m::DestinationRoutesWindow_ApplyMigration))
                            .on_click(cx.listener(|this, _, w, cx| this.apply_legacy_migration(w, cx))),
                    ),
            )
            .child(field_label(tr(m::DestinationRoutesWindow_MigrationHelp), &p));

        if let Some(rep) = &self.migration_preview {
            let mut summary = fill(
                m::DestinationRoutesWindow_MigrationSummary,
                &[
                    &rep.created_instances.len().to_string(),
                    &rep.created_routes.len().to_string(),
                    &rep.hotkey_overrides.len().to_string(),
                    &rep.unmapped.len().to_string(),
                ],
            );
            if !rep.created_routes.is_empty() {
                summary.push('\n');
                summary.push_str(&fill(m::DestinationRoutesWindow_MigrationRoutes, &[&rep.created_routes.join("  •  ")]));
            }
            if !rep.unmapped.is_empty() {
                summary.push('\n');
                summary.push_str(&fill(m::DestinationRoutesWindow_MigrationUnmapped, &[&rep.unmapped.join("; ")]));
            }
            mig_card = mig_card.child(
                div()
                    .p(px(8.0))
                    .rounded(px(4.0))
                    .bg(hsla(p.background_main))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(hsla(p.text))
                    .child(summary),
            );
        }

        div().flex_1().min_h_0().flex().flex_col().gap(px(10.0)).child(mig_card).into_any_element()
    }
}

impl Render for DestinationSettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let (font_family, line_height, p) = {
            let theme = Theme::get(cx);
            (theme.font_family, theme.line_height, theme.palette.clone())
        };
        let table = AppState::get(cx).routes.snapshot();

        // Tab headers as the app's other strips (a `ListBox`): one tab stop whose Left and Right keys switch tabs.
        let focus = sharex_ui::focus::list_focus("dest-tabs", window, cx);
        let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
        let current = Some(self.tab);
        let view = cx.entity().downgrade();
        let select = move |idx: usize, _: &mut Window, cx: &mut gpui::App| {
            let _ = view.update(cx, |this, cx| {
                this.tab = idx;
                this.open_combo = None;
                cx.notify();
            });
        };
        let tabs = sharex_ui::a11y::list_box(div().id("dest-tabs"), TABS.len());
        let mut tabs = sharex_ui::focus::list_keys(tabs, &focus, TABS.len(), current, sharex_ui::focus::ListKind::Horizontal, select).flex().gap(px(4.0));
        for (idx, (key, icon_key)) in TABS.iter().enumerate() {
            let label = tr(*key);
            let active = self.tab == idx;
            let focus = focus.clone();
            let fg = if active { p.accent_foreground } else { p.text };
            let hover = hsla(p.control_background_hover);
            tabs = tabs.child(
                sharex_ui::a11y::OptionA11y::new(label, idx, active, focus.is_focused(window) && active)
                    .apply(div().id(("dest-tab", idx))).map(sharex_ui::focus::list_item)
                    .relative()
                    .px(px(12.0))
                    .py(px(7.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .text_color(hsla(fg))
                    .when(active, |d| d.bg(accent_gradient(&p)))
                    .when(!active, |d| d.hover(move |s| s.bg(hover)))
                    .child(icon(icon_key, 15.0, fg))
                    .child(label)
                    .when(ring && active, |d| d.child(sharex_ui::combo::focus_ring(&p)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        sharex_ui::focus::list_clicked(&focus, idx, current, window, cx);
                        this.tab = idx;
                        this.open_combo = None;
                        cx.notify();
                    })),
            );
        }

        let body = match self.tab {
            TAB_FILE_TYPE_ROUTES => self.render_file_type_routes_tab(&table, window, cx),
            TAB_EXTENSION_ROUTES => {
                // Only this tab reads the uploader settings: copy them for it alone, not on every frame of the others.
                let uploaders = AppState::get(cx).uploaders.clone();
                self.render_extension_routes_tab(&table, &uploaders, window, cx)
            }
            TAB_MIGRATION => self.render_migration_tab(cx),
            _ => self.render_instances_tab(&table, window, cx),
        };

        let status_icon = match self.status.0 {
            StatusKind::Info => i::INFO,
            StatusKind::Success => i::CIRCLE_CHECK,
            StatusKind::Error => i::WARNING,
        };

        div()
            .id("destination-settings-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            // `OnWindowKeyDown`: Escape closes an open list, then the window.
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                use sharex_ui::escape::{self, Escape};
                match escape::route(&e.keystroke.key, escape::blocked(window, cx), this.open_combo.is_some(), false) {
                    Escape::ClosePopup => {
                        this.open_combo = None;
                        cx.notify();
                    }
                    Escape::CloseWindow => escape::close_window(window, cx, closing),
                    Escape::Ignore | Escape::CloseModal => return,
                }
                cx.stop_propagation();
            }))
            .size_full()
            .relative()
            .text_font(font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .size(px(38.0))
                            .rounded(px(6.0))
                            .bg(hsla(p.background_panel))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(i::DESTINATION_SETTINGS, 20.0, p.accent_icon)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).child(tr(m::DestinationRoutesWindow_Title)))
                            .child(field_label(tr(m::DestinationRoutesWindow_HeaderHelp), &p)),
                    )
                    .child(
                        sharex_ui::a11y::name(compact_btn("open-custom-uploaders", false, true, &p), tr(m::DestinationRoutesWindow_CustomUploaders))
                            .child(button_icon(i::CUSTOM_UPLOADER_SETTINGS, 14.0, false, true, &p))
                            .child(tr(m::DestinationRoutesWindow_CustomUploaders))
                            .on_click(|_, _, cx| crate::custom_uploader_settings::open(cx)),
                    ),
            )
            .child(div().bg(hsla(p.background_toolbar)).rounded(px(6.0)).p(px(4.0)).child(tabs))
            .child(body)
            .child(
                div()
                    .scaled_border_t(1.0)
                    .border_color(hsla(p.border))
                    .pt(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(icon(status_icon, 14.0, if self.status.0 == StatusKind::Error { p.text_secondary } else { p.accent_icon }))
                    .child(field_label(self.status.1.clone(), &p).text_color(hsla(p.text))),
            )
            .when(self.open_combo.is_some(), |d| {
                let entity = cx.entity().downgrade();
                d.child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |_, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.open_combo = None;
                        cx.notify();
                    });
                }))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_uploaders::CustomUploaderItem;

    #[test]
    fn fill_replaces_each_placeholder_once() {
        sharex_l10n::set_language("en");
        // An argument holding a placeholder stays as typed.
        assert_eq!(fill(m::DestinationRoutesWindow_Routed, &["{1}", "Imgur"]), "Routed {1} -> Imgur.");
        // Braces that are not a placeholder are kept.
        assert_eq!(tr(m::DestinationRoutesWindow_SettingsNotObject), fill(m::DestinationRoutesWindow_SettingsNotObject, &[]));
        assert_eq!(fill(m::DestinationRoutesWindow_MoreExtensions, &[".a, .b", "3"]), ".a, .b (+3 more)");
    }

    #[test]
    fn parse_extension_list_normalizes_and_deduplicates() {
        let exts = parse_extension_list(" .PNG, jpg ; .TAR.GZ  png ").unwrap();
        assert_eq!(exts, vec!["png", "jpg", "tar.gz"]);
        assert!(parse_extension_list("   , ; ").is_err());
        assert!(parse_extension_list("bad/ext").is_err());
    }

    #[test]
    fn build_target_options_lists_instances_builtins_and_custom_uploaders() {
        let mut table = FileTypeRouteTable::default();
        let inst = table.add_instance("S3 Media", "AmazonS3", serde_json::json!({}), None).unwrap();
        let mut cfg = UploadersConfig::default();
        cfg.custom_uploaders_list.push(CustomUploaderItem {
            name: "My Host".into(),
            request_url: "https://example.invalid/upload".into(),
            ..Default::default()
        });

        let opts = build_target_options(&table, &cfg);
        assert_eq!(opts[0].key, format!("{INSTANCE_TARGET_PREFIX}{}", inst.id));
        assert!(opts[0].label.contains("S3 Media"));
        assert!(opts.iter().any(|o| o.key == "Imgur"));
        assert!(opts.iter().any(|o| o.key == "Gist"));
        assert!(opts.iter().any(|o| o.key == format!("{CUSTOM_TARGET_PREFIX}My Host")));
    }

    #[test]
    fn explain_filename_summary_reports_override_and_broken_route() {
        sharex_l10n::set_language("en");
        let cfg = UploadersConfig::default();
        let dests = Destinations {
            image: "Imgur".into(),
            image_file: "Dropbox".into(),
            text: "Hastebin".into(),
            text_file: "Dropbox".into(),
            file: "Dropbox".into(),
            url_shortener: "Isgd".into(),
        };
        let mut table = FileTypeRouteTable::default();
        let gist = RouteTarget::resolve("Gist", &cfg).unwrap();
        table.set("md", &gist).unwrap();

        let (ok, headline, detail) = explain_filename_summary("notes.MD", &table, &cfg, &dests, &[]);
        assert!(ok);
        assert!(headline.contains("GitHub Gist"));
        assert!(detail.contains("Extension override (.md)"));

        table.file_type_overrides.push(sharex_uploaders::FileTypeRoute {
            extension: "log".into(),
            target: "custom:Deleted Host".into(),
        });
        let (ok_broken, broken_head, _) = explain_filename_summary("app.log", &table, &cfg, &dests, &[]);
        assert!(!ok_broken);
        assert!(broken_head.contains("Broken route"));
    }

    #[test]
    fn parse_instance_settings_json_requires_object() {
        assert_eq!(parse_instance_settings_json("").unwrap(), serde_json::json!({}));
        assert_eq!(parse_instance_settings_json(r#"{"Bucket":"media"}"#).unwrap()["Bucket"], "media");
        assert!(parse_instance_settings_json("[1, 2]").is_err());
        assert!(parse_instance_settings_json("{bad").is_err());
    }

    #[test]
    fn destination_routes_window_opens_for_disable_upload_setting_but_not_system_policy() {
        for (policy, setting, expected) in [
            (false, true, &["Destination instances and routes"][..]),
            (true, false, &[][..]),
        ] {
            crate::upload::with_disable_upload_policy_for_test(policy, || {
                let dir = sharex_test_support::temp_path(format!("routes-disable-upload-{policy}-{setting}"));
                let mut state = AppState::load(sharex_core::paths::AppPaths { personal_folder: dir, portable: false, sandbox: true });
                state.config.disable_upload = setting;
                let (platform, opened_titles) = crate::sys::test_platform::SilentStartupPlatform::new();
                gpui::Application::with_platform(platform).run(move |cx| {
                    cx.set_global(state);
                    crate::theme::apply(cx);
                    sharex_l10n::set_language("en");
                    open(cx);
                });
                assert_eq!(opened_titles.borrow().as_slice(), expected);
            });
        }
    }
}
