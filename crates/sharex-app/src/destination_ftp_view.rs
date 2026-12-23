//! The FTP / FTPS / SFTP page of the Destination settings window's Instances tab (issue #67, part 2b): the same field
//! model as the generic form ([`crate::destination_settings_form_view::SettingsForm`]), arranged by the legacy
//! `FTPAccount` property categories into an "FTP", an "FTPS" and an "SFTP" card, with the Protocol, Browser Protocol and
//! FTPS Encryption drop-downs, the enable rules, a URL preview and a Test connection button.
//!
//! An FTP destination instance holds exactly one account, as `FTPAccountList` of one (`remote::instance_settings`), so
//! the instance IS the account and there is no account list. The form is built over that one account object (a flat
//! object like every other uploader's settings) and the Apply path wraps the edited account back into the stored
//! settings, other members and all.
//!
//! The top half of this file is the pure model (layout, enable rules, seeding, URL preview, the account the Test
//! connection button connects with, the result line); it has unit tests and needs no window or server. The bottom half
//! only draws it. Every control is one of the form's own controls, so Apply, the dirty check, the validation and the
//! sealed-credential handling are the generic form's, unchanged.
//!
//! Credentials: the password and the key passphrase are never logged, shown or written into text. A typed one lives
//! in its masked box and, for a test, in memory only. A sealed one (shown as the marker) is read back from the secret
//! store the way an upload reads it, on the test's own thread.

use sharex_ui::border::ScaledBorder;
use crate::destination_form::{FormField, format_label};
use crate::destination_settings_form_view::{RowControl, SettingsForm};
use gpui::component::input::{Input, InputState};
use gpui::{
    App, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use serde_json::{Map, Value};
use sharex_l10n::{main as m, tr};
use sharex_theme::Palette;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::fields::by_value;
use sharex_ui::form::{check_box, combo_box, combo_list, compact_button, text_box_frame_for};
use sharex_ui::hsla;
use sharex_uploaders::config::UploadersConfig;
use sharex_uploaders::ftp::{BrowserProtocol, FtpAccount, FtpProtocol, FtpsEncryption};
use sharex_uploaders::instance_secrets::SEALED_MARKER;
use sharex_uploaders::instances::DestinationInstance;
use sharex_uploaders::oauth::secrets::SecretStore;
use sharex_uploaders::remote::{self, ConnectionTest, TransferOptions};
use std::path::PathBuf;
use std::rc::Rc;
use sharex_ui::text_undo::SetText as _;

/// The uploader id of an FTP instance.
pub(crate) const UPLOADER_ID: &str = "FTP";
/// The page title.
pub(crate) const PAGE_TITLE: &str = "FTP";
/// The file name the legacy preview uses (`FTPAccount.exampleFileName`).
const EXAMPLE_FILE_NAME: &str = "example.png";
/// The longest result line shown, in characters.
const MAX_RESULT_CHARS: usize = 240;

/// Whether an instance of `uploader` gets this page.
pub(crate) fn is_ftp(uploader: &str) -> bool {
    uploader.eq_ignore_ascii_case(UPLOADER_ID)
}

// ---- Layout model ----

/// The drop-downs of the page; each is bound to one text member holding the enum's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FtpCombo {
    Protocol,
    BrowserProtocol,
    Encryption,
}

impl FtpCombo {
    /// The member the drop-down edits.
    pub(crate) fn key(self) -> &'static str {
        match self {
            FtpCombo::Protocol => "Protocol",
            FtpCombo::BrowserProtocol => "BrowserProtocol",
            FtpCombo::Encryption => "FTPSEncryption",
        }
    }

    /// The enum's value names, in the enum's order.
    pub(crate) fn names(self) -> Vec<&'static str> {
        match self {
            FtpCombo::Protocol => FtpProtocol::ALL.iter().map(|v| v.name()).collect(),
            FtpCombo::BrowserProtocol => BrowserProtocol::ALL.iter().map(|v| v.name()).collect(),
            FtpCombo::Encryption => FtpsEncryption::ALL.iter().map(|v| v.name()).collect(),
        }
    }

    fn type_name(self) -> &'static str {
        match self {
            FtpCombo::Protocol => "FTPProtocol",
            FtpCombo::BrowserProtocol => "BrowserProtocol",
            FtpCombo::Encryption => "FTPSEncryption",
        }
    }

    /// The drop-down entries: the localized description of each value (`FTPProtocol_*` and so on), or its name.
    pub(crate) fn labels(self) -> Vec<SharedString> {
        self.names()
            .into_iter()
            .map(|n| SharedString::from(sharex_l10n::enum_description(self.type_name(), n, n)))
            .collect()
    }

    /// The entry the stored text selects (a name in any case), `None` when it names none.
    pub(crate) fn index_of(self, text: &str) -> Option<usize> {
        let text = text.trim();
        self.names().iter().position(|n| n.eq_ignore_ascii_case(text))
    }

    /// The text choosing entry `index` writes: the enum's name.
    pub(crate) fn text_at(self, index: usize) -> Option<&'static str> {
        self.names().get(index).copied()
    }
}

/// For which protocols a row accepts input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Applies {
    Always,
    /// FTP and FTPS (the mode is not a thing of SFTP).
    FtpFtps,
    Ftps,
    Sftp,
}

/// What one row of a card holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowKind {
    /// A text, number or password box bound to the member `key`.
    Text,
    Combo(FtpCombo),
    /// A check box bound to the member `key`.
    Check,
    /// The read-only URL preview.
    Preview,
}

/// One row of a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RowSpec {
    pub kind: RowKind,
    pub key: &'static str,
    /// The text `format_label` turns into the row's label.
    pub label: &'static str,
    pub applies: Applies,
}

const fn row(kind: RowKind, key: &'static str) -> RowSpec {
    RowSpec { kind, key, label: key, applies: Applies::Always }
}

const fn row_for(kind: RowKind, key: &'static str, applies: Applies) -> RowSpec {
    RowSpec { kind, key, label: key, applies }
}

/// The "FTP" card, in the order of `FTPAccount`'s properties (the instance name is the account's name: no row).
pub(crate) const FTP_CARD: &[RowSpec] = &[
    row(RowKind::Combo(FtpCombo::Protocol), "Protocol"),
    row(RowKind::Text, "Host"),
    row(RowKind::Text, "Port"),
    row(RowKind::Text, "Username"),
    row(RowKind::Text, "Password"),
    row_for(RowKind::Check, "IsActive", Applies::FtpFtps),
    row(RowKind::Text, "SubFolderPath"),
    row(RowKind::Combo(FtpCombo::BrowserProtocol), "BrowserProtocol"),
    row(RowKind::Text, "HttpHomePath"),
    row(RowKind::Check, "HttpHomePathAutoAddSubFolderPath"),
    row(RowKind::Check, "HttpHomePathNoExtension"),
    RowSpec { kind: RowKind::Preview, key: "", label: "PreviewHttpPath", applies: Applies::Always },
];

/// The "FTPS" card.
pub(crate) const FTPS_CARD: &[RowSpec] = &[
    row_for(RowKind::Combo(FtpCombo::Encryption), "FTPSEncryption", Applies::Ftps),
    row_for(RowKind::Text, "FTPSCertificateLocation", Applies::Ftps),
    row_for(RowKind::Check, "FTPSAcceptInvalidCertificate", Applies::Ftps),
];

/// The "SFTP" card.
pub(crate) const SFTP_CARD: &[RowSpec] = &[
    row_for(RowKind::Text, "Keypath", Applies::Sftp),
    row_for(RowKind::Text, "Passphrase", Applies::Sftp),
];

/// The cards with their titles (the legacy property categories).
pub(crate) const CARDS: [(&str, &[RowSpec]); 3] = [("FTP", FTP_CARD), ("FTPS", FTPS_CARD), ("SFTP", SFTP_CARD)];

/// The account members the page never shows: the instance's own name is the account's name.
pub(crate) const HIDDEN_KEYS: [&str; 1] = ["Name"];

/// Every member the page shows, in page order: the keys the form lists first.
pub(crate) fn page_keys() -> Vec<&'static str> {
    CARDS
        .iter()
        .flat_map(|(_, rows)| rows.iter())
        .filter(|r| r.kind != RowKind::Preview)
        .map(|r| r.key)
        .collect()
}

/// Whether a row accepts input under `protocol`.
pub(crate) fn row_enabled(spec: &RowSpec, protocol: FtpProtocol) -> bool {
    match spec.applies {
        Applies::Always => true,
        Applies::FtpFtps => protocol != FtpProtocol::SFTP,
        Applies::Ftps => protocol == FtpProtocol::FTPS,
        Applies::Sftp => protocol == FtpProtocol::SFTP,
    }
}

/// The protocol a Protocol box's text names (the default, FTP, when it names none).
pub(crate) fn protocol_of(text: &str) -> FtpProtocol {
    FtpProtocol::from_name(text).unwrap_or_default()
}

/// Whether the warning under the Accept invalid certificate box shows.
pub(crate) fn warning_visible(accept_invalid: bool) -> bool {
    accept_invalid
}

/// Whether the form's fields fit the page: every page member exists with the editor kind its row needs. A member of
/// another type (a hand-edited file) keeps the generic form.
pub(crate) fn layout_supported(fields: &[FormField]) -> bool {
    use crate::destination_form::FieldKind::{Bool, Integer, Secret, Text};
    let kind_of = |key: &str| fields.iter().find(|f| f.key == key).map(|f| f.kind);
    CARDS.iter().flat_map(|(_, rows)| rows.iter()).all(|spec| match spec.kind {
        RowKind::Preview => true,
        RowKind::Check => kind_of(spec.key) == Some(Bool),
        RowKind::Combo(_) => kind_of(spec.key) == Some(Text),
        RowKind::Text => match spec.key {
            "Port" => kind_of(spec.key) == Some(Integer),
            "Password" | "Passphrase" => kind_of(spec.key) == Some(Secret),
            _ => kind_of(spec.key) == Some(Text),
        },
    })
}

// ---- The account object ----

/// The members `FtpAccount` has, with their constructor values, as the settings JSON writes them (the optional
/// `FTPSAcceptInvalidCertificate` is only written when on, so it is added here).
fn defaults() -> Map<String, Value> {
    let mut map = match serde_json::to_value(FtpAccount::default()) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    map.entry("FTPSAcceptInvalidCertificate").or_insert(Value::Bool(false));
    map
}

/// The instance settings' one account as a flat object with every member the page needs (absent ones added with their
/// default), and the list of what was added. `None` when the settings are not `FTPAccountList` of exactly one object:
/// that keeps the generic form.
pub(crate) fn flatten(settings: &Value) -> Option<(Value, Vec<(String, Value)>)> {
    let list = settings.get("FTPAccountList")?.as_array()?;
    let [account] = list.as_slice() else { return None };
    let mut flat = account.as_object()?.clone();
    let mut added = Vec::new();
    for (key, value) in defaults() {
        if !flat.contains_key(&key) {
            flat.insert(key.clone(), value.clone());
            added.push((key, value));
        }
    }
    Some((Value::Object(flat), added))
}

/// The stored settings `outer` with its one account replaced by `account`; every other member stays as it is.
pub(crate) fn wrap(outer: &Value, account: Value) -> Value {
    let mut out = outer.clone();
    if let Some(slot) = out.get_mut("FTPAccountList").and_then(|l| l.get_mut(0)) {
        *slot = account;
    }
    out
}

// ---- Preview ----

/// What the URL preview reads from the form.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PreviewInputs {
    pub host: String,
    pub sub_folder: String,
    pub http_home: String,
    pub browser_protocol: String,
    pub auto_add_sub_folder: bool,
    pub no_extension: bool,
}

impl PreviewInputs {
    /// Reads the inputs through `text` and `check`, which answer by settings member.
    pub(crate) fn read(text: impl Fn(&str) -> String, check: impl Fn(&str) -> bool) -> Self {
        Self {
            host: text("Host"),
            sub_folder: text("SubFolderPath"),
            http_home: text("HttpHomePath"),
            browser_protocol: text("BrowserProtocol"),
            auto_add_sub_folder: check("HttpHomePathAutoAddSubFolderPath"),
            no_extension: check("HttpHomePathNoExtension"),
        }
    }

    /// The URL of the example file (`FTPAccount.PreviewHttpPath`); empty when it cannot be built.
    pub(crate) fn url(&self) -> String {
        let account = FtpAccount {
            host: Some(self.host.clone()),
            sub_folder_path: Some(self.sub_folder.clone()),
            http_home_path: Some(self.http_home.clone()),
            browser_protocol: BrowserProtocol::from_name(&self.browser_protocol).unwrap_or_default(),
            http_home_path_auto_add_sub_folder_path: self.auto_add_sub_folder,
            http_home_path_no_extension: self.no_extension,
            ..FtpAccount::default()
        };
        account.uri_path(EXAMPLE_FILE_NAME, None).unwrap_or_default()
    }
}

// ---- Apply ----

/// Whether Apply dropped a sealed credential the edited settings still showed as the marker: the account's host,
/// port, user name or protocol changed, so the store entry no longer belongs to it (`seal_walk`'s fingerprint rule).
/// A credential the user emptied or replaced is not a drop.
pub(crate) fn sealed_secret_dropped(edited: &Value, saved: &Value) -> bool {
    let marker = |v: &Value, key: &str| v.pointer("/FTPAccountList/0").and_then(|a| a.get(key)).and_then(Value::as_str) == Some(SEALED_MARKER);
    ["Password", "Passphrase"].iter().any(|k| marker(edited, k) && !marker(saved, k))
}

// ---- Test connection ----

/// Everything a test connection needs, gathered on the window thread and moved to the test's thread.
pub(crate) struct TestRequest {
    /// The account as edited, unapplied edits included. Its password and passphrase hold a typed value, or the sealed
    /// marker when untouched. Never formatted into text.
    pub account: FtpAccount,
    /// The stored instance with the edited settings: what the upload path would hydrate if the edits were applied.
    pub candidate: DestinationInstance,
    /// The uploaders config the hydration merges over (the upload path's).
    pub base: UploadersConfig,
    /// Where SFTP remembers host keys; `None` in sandbox mode.
    pub known_hosts: Option<PathBuf>,
}

impl TestRequest {
    /// The request for `stored` (the instance as stored) with the form's `edited` settings.
    pub(crate) fn new(
        stored: &DestinationInstance,
        edited: Value,
        base: UploadersConfig,
        known_hosts: Option<PathBuf>,
    ) -> Result<Self, String> {
        let account = remote::instance_account(&edited).ok_or_else(|| tr(m::DestinationSettingsFtp_InvalidAccount).to_string())?;
        let mut candidate = stored.clone();
        candidate.settings = edited;
        Ok(Self { account, candidate, base, known_hosts })
    }
}

fn has_text(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|s| !s.trim().is_empty())
}

/// Which credentials the account's protocol uses: `(password, passphrase)`. The password is used by FTP, FTPS and
/// SFTP, except a key-only SFTP account (a key file is set); the passphrase only by SFTP.
pub(crate) fn credentials_used(account: &FtpAccount) -> (bool, bool) {
    match account.protocol {
        FtpProtocol::SFTP => (!has_text(&account.keypath), true),
        _ => (true, false),
    }
}

/// Whether a credential the account's protocol uses is still the sealed marker (so the store must be read to test).
pub(crate) fn needs_store(account: &FtpAccount) -> bool {
    let (pw, pp) = credentials_used(account);
    (pw && account.password.as_deref() == Some(SEALED_MARKER)) || (pp && account.passphrase.as_deref() == Some(SEALED_MARKER))
}

/// Checks that need no connection: SFTP without a known hosts file is refused, as an upload refuses it.
pub(crate) fn precheck(account: &FtpAccount, known_hosts: &Option<PathBuf>) -> Result<(), String> {
    if account.protocol == FtpProtocol::SFTP && known_hosts.is_none() {
        return Err(tr(m::DestinationSettingsFtp_NoKnownHosts).to_string());
    }
    Ok(())
}

/// `edited` with each credential that is still the marker replaced by the one `hydrated` (the account the upload path
/// would use) holds. A typed credential is kept as typed. A marker whose credential did not come back (the host,
/// port, user name or protocol changed so the stored one is not restored, or the store has none) refuses the test:
/// the marker is never sent and a stored password never goes to another server.
pub(crate) fn resolve_secrets(edited: &FtpAccount, hydrated: Option<&FtpAccount>) -> Result<FtpAccount, String> {
    let mut out = edited.clone();
    let (pw, pp) = credentials_used(edited);
    for (own, restored, used) in [
        (&mut out.password, hydrated.and_then(|h| h.password.as_deref()), pw),
        (&mut out.passphrase, hydrated.and_then(|h| h.passphrase.as_deref()), pp),
    ] {
        if !used {
            // Not used by this protocol: a marker is never sent, and never blocks the test.
            if own.as_deref() == Some(SEALED_MARKER) {
                *own = None;
            }
            continue;
        }
        if own.as_deref() == Some(SEALED_MARKER) {
            match restored.filter(|r| !r.is_empty() && *r != SEALED_MARKER) {
                Some(secret) => *own = Some(secret.to_string()),
                None => return Err(tr(m::DestinationSettingsFtp_SecretNeedsApply).to_string()),
            }
        }
    }
    Ok(out)
}

/// The account the upload path would build from the candidate (stored credentials restored by the same fingerprint
/// rule), read through `store`.
fn hydrate(request: &TestRequest, store: &dyn SecretStore) -> Result<FtpAccount, String> {
    let (config, _) =
        sharex_uploaders::instance_secrets::try_apply_instance_to_config_with_secrets(&request.base, &request.candidate, Some(store))?;
    remote::selected_account(&config)
        .cloned()
        .ok_or_else(|| tr(m::DestinationSettingsFtp_InvalidAccount).to_string())
}

/// The account to connect with: the edited one, its sealed credentials restored when (and only when) it still matches
/// the stored account's identity.
pub(crate) fn account_for_test(request: &TestRequest, store: &dyn SecretStore) -> Result<FtpAccount, String> {
    precheck(&request.account, &request.known_hosts)?;
    let hydrated = if needs_store(&request.account) { Some(hydrate(request, store)?) } else { None };
    resolve_secrets(&request.account, hydrated.as_ref())
}

/// The one line a test result shows: the message, then the SSH host key status. Without a credential (every secret in
/// `secrets` is replaced), on one line and not longer than [`MAX_RESULT_CHARS`].
pub(crate) fn format_test_result(test: &ConnectionTest, secrets: &[&str]) -> String {
    let mut line = test.message.clone();
    if let Some(key) = &test.host_key {
        let status = if key.newly_trusted {
            tr(m::DestinationSettingsFtp_HostKeyRemembered)
        } else {
            tr(m::DestinationSettingsFtp_HostKeyMatches)
        };
        line = format!("{line} {}", status.replace("{0}", &key.fingerprint));
    }
    for secret in secrets.iter().filter(|s| s.len() >= 3) {
        line = line.replace(secret, "***");
    }
    let line: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > MAX_RESULT_CHARS {
        let cut: String = line.chars().take(MAX_RESULT_CHARS).collect();
        return format!("{cut}...");
    }
    line
}

/// Runs the test on the calling thread (the window calls it on a background thread, never the UI thread): the account
/// to connect with, the connection, the result line. `(ok, line)`.
pub(crate) fn run_test(request: TestRequest, store: &dyn SecretStore, cancel: std::sync::Arc<std::sync::atomic::AtomicBool>) -> (bool, String) {
    let account = match account_for_test(&request, store) {
        Ok(a) => a,
        Err(e) => return (false, e),
    };
    let job = sharex_uploaders::Job { cancel, known_hosts: request.known_hosts.clone(), ..Default::default() };
    let options = TransferOptions { known_hosts: request.known_hosts.clone(), ..TransferOptions::default() };
    let result = remote::test_connection(&job, &account, &options);
    let secrets: Vec<&str> = [&account.password, &account.passphrase].into_iter().flatten().map(String::as_str).collect();
    (result.ok, format_test_result(&result, &secrets))
}

// ---- Drawing ----

/// The state of the Test connection row.
pub(crate) struct TestUi<'a> {
    pub running: bool,
    /// The last result: whether it worked, and its line.
    pub result: Option<(bool, &'a str)>,
}

/// The window's callbacks into the page.
pub(crate) struct FtpHooks<V> {
    /// A check box (by field index) was clicked.
    pub on_check: fn(&mut V, usize, bool, &mut Context<V>),
    /// A combo box asks to open (`true`) or close (`false`).
    pub set_open: fn(&mut V, FtpCombo, bool, &mut Context<V>),
    /// The Test connection button was clicked.
    pub on_test: fn(&mut V, &mut Window, &mut Context<V>),
}

impl<V> Clone for FtpHooks<V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<V> Copy for FtpHooks<V> {}

/// The width of a row's label column, shared with the S3 page.
pub(crate) const LABEL_WIDTH: f32 = 210.0;

pub(crate) fn state_of<'a>(form: &'a SettingsForm, key: &str) -> Option<&'a Entity<InputState>> {
    match form.control_at(form.index_of(key)?) {
        RowControl::Text(state) => Some(state),
        _ => None,
    }
}

pub(crate) fn text_of(form: &SettingsForm, key: &str, cx: &App) -> String {
    state_of(form, key).map(|s| s.read(cx).value().to_string()).unwrap_or_default()
}

pub(crate) fn check_of(form: &SettingsForm, key: &str) -> bool {
    matches!(form.index_of(key).map(|i| form.control_at(i)), Some(RowControl::Check(true)))
}

/// The page: the title, the three cards, the Test connection row, then a note naming the members only the JSON view edits.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render<V: 'static>(
    form: &SettingsForm,
    p: &Palette,
    id_prefix: &str,
    open: Option<FtpCombo>,
    test: TestUi<'_>,
    hooks: FtpHooks<V>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> gpui::Div {
    let protocol = protocol_of(&text_of(form, "Protocol", cx));
    let mut page = div().flex().flex_col().gap(px(10.0)).child(
        div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(PAGE_TITLE),
    );
    for (title, specs) in CARDS {
        let mut card = card(title, p);
        for spec in specs {
            card = card.child(render_row(form, spec, protocol, p, id_prefix, open, hooks, window, cx));
            if spec.key == "FTPSAcceptInvalidCertificate" && warning_visible(check_of(form, spec.key)) {
                card = card.child(
                    div()
                        .pl(px(LABEL_WIDTH + 8.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hsla(p.status_error))
                        .child(SharedString::from(tr(m::DestinationSettingsFtp_AcceptInvalidWarning))),
                );
            }
        }
        page = page.child(card);
    }
    page = page.child(test_row(test, p, hooks, cx));
    let shown = page_keys();
    let mut hidden: Vec<String> = form
        .field_keys()
        .filter(|k| !shown.contains(k) && !HIDDEN_KEYS.contains(k))
        .map(str::to_string)
        .collect();
    hidden.extend(form.unsupported().iter().cloned());
    if !hidden.is_empty() {
        page = page.child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(p.text_secondary))
                .child(tr(m::DestinationSettingsFtp_NotShown).replace("{0}", &hidden.join(", "))),
        );
    }
    page
}

fn card(title: &str, p: &Palette) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .p(px(12.0))
        .rounded(px(6.0))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .bg(hsla(p.background_main))
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla(p.text))
                .mb(px(4.0))
                .child(SharedString::from(title.to_string())),
        )
}

fn test_row<V: 'static>(test: TestUi<'_>, p: &Palette, hooks: FtpHooks<V>, cx: &mut Context<V>) -> gpui::Div {
    let on_test = hooks.on_test;
    let click = by_value(cx, move |this: &mut V, _: (), w, cx| on_test(this, w, cx));
    let label = if test.running {
        tr(m::DestinationSettingsFtp_Testing)
    } else {
        tr(m::DestinationSettingsFtp_TestConnection)
    };
    let button = compact_button("ftp-test-connection", label, !test.running, p, move |w, cx| click((), w, cx));
    let mut row = div().flex().items_center().gap(px(12.0)).child(button);
    if let Some((ok, line)) = test.result {
        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(if ok { p.status_success } else { p.status_error }))
                .child(SharedString::from(line.to_string())),
        );
    }
    row
}

#[allow(clippy::too_many_arguments)]
fn render_row<V: 'static>(
    form: &SettingsForm,
    spec: &RowSpec,
    protocol: FtpProtocol,
    p: &Palette,
    id_prefix: &str,
    open: Option<FtpCombo>,
    hooks: FtpHooks<V>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> gpui::AnyElement {
    let enabled = row_enabled(spec, protocol);
    let label = format_label(spec.label);
    match spec.kind {
        RowKind::Check => {
            let index = form.index_of(spec.key).unwrap_or(usize::MAX);
            let on = check_of(form, spec.key);
            let on_check = hooks.on_check;
            check_box(
                SharedString::from(format!("{id_prefix}-check-{index}")),
                label,
                on,
                enabled,
                p,
                by_value(cx, move |this: &mut V, v: bool, _, cx| on_check(this, index, v, cx)),
            )
            .font_weight(FontWeight::NORMAL)
            .into_any_element()
        }
        RowKind::Preview => {
            let url = PreviewInputs::read(|k| text_of(form, k, cx), |k| check_of(form, k)).url();
            let line = div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(p.text_secondary))
                .child(SharedString::from(url));
            labeled(&label, line, p).into_any_element()
        }
        RowKind::Text => {
            let Some(state) = state_of(form, spec.key) else { return div().into_any_element() };
            labeled(&label, text_editor(state, &label, enabled, p, cx), p).into_any_element()
        }
        RowKind::Combo(which) => {
            let Some(state) = state_of(form, which.key()).cloned() else { return div().into_any_element() };
            let selected = which.index_of(state.read(cx).value().as_ref());
            let pick: combo::OnSelect = Rc::new(move |index, window, cx| {
                if let Some(text) = which.text_at(index) {
                    state.set_text(text.to_string(), window, cx);
                }
            });
            let editor = combo_control(
                format!("{id_prefix}-ftp-{}", spec.key),
                &label,
                which,
                which.labels(),
                // Legacy `EnumCombo` shows the first entry when the value matches none.
                Some(selected.unwrap_or(0)),
                enabled,
                open,
                pick,
                hooks,
                p,
                window,
                cx,
            );
            labeled(&label, editor, p).into_any_element()
        }
    }
}

/// A `Row`: the label column (left-aligned) and the editor beside it.
pub(crate) fn labeled(label: &str, editor: impl IntoElement, p: &Palette) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(sharex_ui::settings::row_label(LABEL_WIDTH, hsla(p.text)).child(SharedString::from(format!("{label}:"))))
        .child(editor)
}

/// A text box, named `name` (the row's label) for screen readers (D034).
pub(crate) fn text_editor(state: &Entity<InputState>, name: &str, enabled: bool, p: &Palette, cx: &App) -> gpui::Div {
    // Drawn on every render, so it follows the protocol or the check box that gates it.
    sharex_ui::focus::skip_input(state, !enabled, cx);
    text_box_frame_for(&gpui::Focusable::focus_handle(state, cx), enabled, p).flex_1().min_w_0().child(
        div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0(), name.to_string()).disabled(!enabled), state)),
    )
}

/// A combo box whose list the window opens and closes through the hooks, named `name` (the row's label) for screen
/// readers (D034).
#[allow(clippy::too_many_arguments)]
fn combo_control<V: 'static>(
    id: String,
    name: &str,
    which: FtpCombo,
    items: Vec<SharedString>,
    selected: Option<usize>,
    enabled: bool,
    open: Option<FtpCombo>,
    pick: combo::OnSelect,
    hooks: FtpHooks<V>,
    p: &Palette,
    window: &mut Window,
    cx: &mut Context<V>,
) -> gpui::Div {
    let is_open = enabled && open == Some(which);
    let entity = cx.entity().downgrade();
    let set_open = hooks.set_open;
    let select: combo::OnSelect = {
        let entity = entity.clone();
        Rc::new(move |index, window, cx| {
            pick(index, window, cx);
            let _ = entity.update(cx, |this, cx| set_open(this, which, false, cx));
        })
    };
    let open_cb = by_value(cx, move |this: &mut V, open: bool, _, cx| set_open(this, which, open, cx));
    let keys = ComboKeys::new(is_open, items.clone(), selected, open_cb, {
        let select = select.clone();
        move |i, w, cx| select(i, w, cx)
    });
    let text = selected.and_then(|i| items.get(i).cloned()).unwrap_or_default();
    let trigger = sharex_ui::a11y::name(combo_box(SharedString::from(id.clone()), text, 0.0, enabled, is_open, p), name.to_string())
        .w_full()
        .when(enabled, |d| d.on_click(cx.listener(move |this, _, _, cx| set_open(this, which, !is_open, cx))));
    let (trigger, list_keys) = combo::attach(SharedString::from(id.clone()), trigger, keys, p, window, cx);
    let mut control = div().relative().flex_1().min_w_0().child(trigger);
    if is_open {
        let list = combo_list(
            SharedString::from(format!("{id}-list")),
            items,
            selected.unwrap_or(usize::MAX),
            250.0,
            list_keys,
            p,
            move |i, w, cx| select(i, w, cx),
        );
        control = sharex_ui::combo::with_drop_down(control, list, 3);
    }
    control
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::destination_form::{FieldKind, RawInput, apply_form, form_fields, raw_input_of, secret_edited};
    use serde_json::json;
    use sharex_uploaders::instance_secrets::seal_instance;
    use sharex_uploaders::oauth::secrets::MemorySecretStore;
    use sharex_uploaders::remote::HostKeyInfo;

    fn account(protocol: FtpProtocol, host: &str) -> FtpAccount {
        FtpAccount {
            protocol,
            host: Some(host.into()),
            port: if protocol == FtpProtocol::SFTP { 22 } else { 21 },
            username: Some("mike".into()),
            ..FtpAccount::default()
        }
    }

    fn instance_of(account: &FtpAccount) -> DestinationInstance {
        DestinationInstance {
            id: "id-1".into(),
            name: "My FTP".into(),
            uploader: "FTP".into(),
            settings: remote::instance_settings(account),
            accepts: Vec::new(),
            secret_ref: None,
        }
    }

    /// The form's own view of `settings`, as `SettingsForm::build` makes it.
    fn page_fields(settings: &Value) -> (Value, Vec<(String, Value)>, Vec<FormField>) {
        let (flat, added) = flatten(settings).unwrap();
        let (fields, _) = form_fields(&flat, &page_keys());
        (flat, added, fields)
    }

    /// Untouched controls, the way `SettingsForm::edited_settings` applies them.
    fn untouched(stored: &Value) -> Value {
        let (flat, added, fields) = page_fields(stored);
        let raw: Vec<RawInput> = fields.iter().map(raw_input_of).collect();
        let mut out = apply_form(&flat, &fields, &raw).unwrap();
        crate::destination_s3_view::strip_seeded(&mut out, &added);
        wrap(stored, out)
    }

    #[test]
    fn the_cards_hold_the_legacy_members_in_order() {
        assert_eq!(
            page_keys(),
            [
                "Protocol", "Host", "Port", "Username", "Password", "IsActive", "SubFolderPath", "BrowserProtocol",
                "HttpHomePath", "HttpHomePathAutoAddSubFolderPath", "HttpHomePathNoExtension", "FTPSEncryption",
                "FTPSCertificateLocation", "FTPSAcceptInvalidCertificate", "Keypath", "Passphrase",
            ]
        );
        assert_eq!(CARDS.map(|(title, _)| title), ["FTP", "FTPS", "SFTP"]);
        // The page members and the hidden Name are exactly the account's members.
        let mut all: Vec<String> = page_keys().into_iter().chain(HIDDEN_KEYS).map(str::to_string).collect();
        all.sort();
        let mut members: Vec<String> = defaults().keys().cloned().collect();
        members.sort();
        assert_eq!(all, members);
    }

    #[test]
    fn rows_follow_the_protocol() {
        let spec = |key: &str| *CARDS.iter().flat_map(|(_, r)| r.iter()).find(|r| r.key == key).unwrap();
        for (key, ftp, ftps, sftp) in [
            ("Host", true, true, true),
            ("Port", true, true, true),
            ("Password", true, true, true),
            ("IsActive", true, true, false),
            ("FTPSEncryption", false, true, false),
            ("FTPSCertificateLocation", false, true, false),
            ("FTPSAcceptInvalidCertificate", false, true, false),
            ("Keypath", false, false, true),
            ("Passphrase", false, false, true),
        ] {
            let s = spec(key);
            assert_eq!(
                [FtpProtocol::FTP, FtpProtocol::FTPS, FtpProtocol::SFTP].map(|p| row_enabled(&s, p)),
                [ftp, ftps, sftp],
                "{key}"
            );
        }
        assert_eq!(protocol_of("sftp"), FtpProtocol::SFTP);
        assert_eq!(protocol_of("nonsense"), FtpProtocol::FTP);
        assert!(warning_visible(true));
        assert!(!warning_visible(false));
    }

    #[test]
    fn the_combos_list_the_enums_without_a_none_entry() {
        assert_eq!(FtpCombo::Protocol.names(), ["FTP", "FTPS", "SFTP"]);
        assert_eq!(FtpCombo::Encryption.names(), ["Explicit", "Implicit"]);
        assert_eq!(FtpCombo::BrowserProtocol.names(), ["http", "https", "ftp", "ftps", "file", "sftp"]);
        assert_eq!(FtpCombo::Protocol.index_of("ftps"), Some(1));
        assert_eq!(FtpCombo::Protocol.index_of("x"), None);
        assert_eq!(FtpCombo::Encryption.text_at(1), Some("Implicit"));
        assert_eq!(FtpCombo::Encryption.text_at(2), None);
        assert_eq!(FtpCombo::Protocol.key(), "Protocol");
        assert_eq!(FtpCombo::Encryption.key(), "FTPSEncryption");
        assert_eq!(FtpCombo::Protocol.labels().len(), 3);
    }

    #[test]
    fn only_ftp_gets_the_page() {
        assert!(is_ftp("FTP"));
        assert!(is_ftp("ftp"));
        assert!(!is_ftp("SharedFolder"));
        assert!(!is_ftp("AmazonS3"));
    }

    #[test]
    fn a_stored_account_fits_the_page_and_only_one_account_does() {
        let stored = remote::instance_settings(&account(FtpProtocol::FTP, "example.com"));
        let (flat, added, fields) = page_fields(&stored);
        assert!(layout_supported(&fields));
        // `FTPSAcceptInvalidCertificate` is written only when on, so it is seeded.
        assert_eq!(added, [("FTPSAcceptInvalidCertificate".to_string(), json!(false))]);
        assert_eq!(flat["Host"], "example.com");
        // Not exactly one account: the generic form.
        assert!(flatten(&json!({})).is_none());
        assert!(flatten(&json!({ "FTPAccountList": [] })).is_none());
        let two = json!({ "FTPAccountList": [stored["FTPAccountList"][0].clone(), stored["FTPAccountList"][0].clone()] });
        assert!(flatten(&two).is_none());
        assert!(flatten(&json!({ "FTPAccountList": ["x"] })).is_none());
        // A member of another type does not fit.
        let odd = json!({ "FTPAccountList": [{ "Host": "h", "IsActive": "yes" }] });
        let (_, _, fields) = page_fields(&odd);
        assert!(!layout_supported(&fields));
    }

    #[test]
    fn untouched_controls_leave_the_stored_settings_exactly() {
        let mut sealed = account(FtpProtocol::SFTP, "example.com");
        sealed.password = Some(SEALED_MARKER.into());
        sealed.passphrase = Some(SEALED_MARKER.into());
        sealed.keypath = Some("/home/mike/.ssh/id_ed25519".into());
        sealed.other.insert("SomethingNew".into(), json!({ "a": 1 }));
        let mut accept = account(FtpProtocol::FTPS, "example.com");
        accept.ftps_accept_invalid_certificate = true;
        let no_username = FtpAccount { username: None, ..FtpAccount::default() };
        let mut with_selected = remote::instance_settings(&account(FtpProtocol::FTP, "h"));
        with_selected["FTPSelectedImage"] = json!(0);
        with_selected["Extra"] = json!("kept");
        for stored in [
            remote::instance_settings(&account(FtpProtocol::FTP, "example.com")),
            remote::instance_settings(&sealed),
            remote::instance_settings(&accept),
            remote::instance_settings(&no_username),
            with_selected,
            json!({ "FTPAccountList": [{ "Host": "h" }] }),
        ] {
            assert_eq!(untouched(&stored), stored);
        }
    }

    #[test]
    fn an_edit_replaces_only_the_account_and_a_secret_edit_is_noticed() {
        let mut a = account(FtpProtocol::FTP, "example.com");
        a.password = Some(SEALED_MARKER.into());
        let stored = remote::instance_settings(&a);
        let (flat, added, fields) = page_fields(&stored);
        assert!(!secret_edited(&fields, &fields.iter().map(raw_input_of).collect::<Vec<_>>()));
        let at = |key: &str| fields.iter().position(|f| f.key == key).unwrap();
        assert_eq!(fields[at("Password")].kind, FieldKind::Secret);
        let mut raw: Vec<RawInput> = fields.iter().map(raw_input_of).collect();
        raw[at("Host")] = RawInput::Text("other.example.com".into());
        raw[at("Port")] = RawInput::Text("2121".into());
        raw[at("IsActive")] = RawInput::Bool(true);
        assert!(!secret_edited(&fields, &raw));
        raw[at("Password")] = RawInput::Text("typed".into());
        assert!(secret_edited(&fields, &raw));
        let mut out = apply_form(&flat, &fields, &raw).unwrap();
        crate::destination_s3_view::strip_seeded(&mut out, &added);
        let out = wrap(&stored, out);
        let got = remote::instance_account(&out).unwrap();
        assert_eq!((got.host(), got.port, got.is_active), ("other.example.com", 2121, true));
        assert_eq!(got.password.as_deref(), Some("typed"));
        assert_eq!(out["FTPSelectedFile"], 0);
        // A port that is no number is the form's own error, and names the label, never the value.
        let mut bad = raw.clone();
        bad[at("Port")] = RawInput::Text("abc".into());
        let err = apply_form(&flat, &fields, &bad).unwrap_err();
        assert!(err.contains("Port") && !err.contains("typed"));
    }

    #[test]
    fn the_preview_follows_its_inputs() {
        let base = PreviewInputs {
            host: "ftp.example.com".into(),
            sub_folder: "shots".into(),
            browser_protocol: "http".into(),
            auto_add_sub_folder: true,
            ..PreviewInputs::default()
        };
        assert_eq!(base.url(), "http://example.com/shots/example.png");
        assert_eq!(PreviewInputs { browser_protocol: "https".into(), ..base.clone() }.url(), "https://example.com/shots/example.png");
        assert_eq!(
            PreviewInputs { http_home: "cdn.example.com/pub".into(), ..base.clone() }.url(),
            "http://cdn.example.com/pub/shots/example.png"
        );
        assert_eq!(
            PreviewInputs { http_home: "cdn.example.com/pub".into(), auto_add_sub_folder: false, ..base.clone() }.url(),
            "http://cdn.example.com/pub/example.png"
        );
        assert_eq!(PreviewInputs { no_extension: true, ..base.clone() }.url(), "http://example.com/shots/example");
        // No host: no preview.
        assert_eq!(PreviewInputs { host: String::new(), ..base.clone() }.url(), "");
        let read = PreviewInputs::read(
            |k| match k {
                "Host" => "h".into(),
                "SubFolderPath" => "s".into(),
                "HttpHomePath" => "x".into(),
                "BrowserProtocol" => "https".into(),
                other => panic!("unexpected {other}"),
            },
            |k| k == "HttpHomePathNoExtension",
        );
        assert_eq!(
            read,
            PreviewInputs {
                host: "h".into(),
                sub_folder: "s".into(),
                http_home: "x".into(),
                browser_protocol: "https".into(),
                auto_add_sub_folder: false,
                no_extension: true,
            }
        );
    }

    #[test]
    fn labels_use_the_catalog_and_fall_back_like_legacy() {
        assert_eq!(format_label("Host"), "Host");
        assert_eq!(format_label("Username"), "Username");
        assert_eq!(format_label("Password"), "Password");
        assert_eq!(format_label("IsActive"), "Is Active");
        assert_eq!(format_label("SubFolderPath"), "Sub Folder Path");
        assert_eq!(format_label("FTPSEncryption"), "FTPS Encryption");
        assert_eq!(format_label("PreviewHttpPath"), "Preview Http Path");
    }

    // ---- Test connection ----

    fn sealed_setup() -> (MemorySecretStore, DestinationInstance, UploadersConfig) {
        let store = MemorySecretStore::new();
        let mut a = account(FtpProtocol::FTP, "example.com");
        a.password = Some("hunter2-secret".into());
        let mut inst = instance_of(&a);
        seal_instance(&store, &mut inst, None).unwrap();
        assert_eq!(inst.settings["FTPAccountList"][0]["Password"], SEALED_MARKER);
        (store, inst, UploadersConfig::default())
    }

    /// The request the window builds when the form shows `edited` over the stored `inst`.
    fn request(inst: &DestinationInstance, edited: Value, known: Option<PathBuf>) -> TestRequest {
        TestRequest::new(inst, edited, UploadersConfig::default(), known).unwrap()
    }

    fn edited_with(inst: &DestinationInstance, f: impl Fn(&mut Value)) -> Value {
        let mut v = inst.settings.clone();
        f(&mut v["FTPAccountList"][0]);
        v
    }

    #[test]
    fn an_untouched_sealed_password_is_restored_from_the_store() {
        let (store, inst, _) = sealed_setup();
        let req = request(&inst, inst.settings.clone(), None);
        assert!(needs_store(&req.account));
        let got = account_for_test(&req, &store).unwrap();
        assert_eq!(got.password.as_deref(), Some("hunter2-secret"));
        assert_eq!(got.host(), "example.com");
    }

    #[test]
    fn an_unapplied_change_of_identity_does_not_receive_the_stored_password() {
        let (store, inst, _) = sealed_setup();
        for edit in [
            (|a: &mut Value| a["Host"] = json!("evil.example.net")) as fn(&mut Value),
            |a| a["Port"] = json!(2121),
            |a| a["Username"] = json!("someone"),
            |a| a["Protocol"] = json!("FTPS"),
        ] {
            let req = request(&inst, edited_with(&inst, edit), None);
            let err = account_for_test(&req, &store).unwrap_err();
            assert_eq!(err, tr(m::DestinationSettingsFtp_SecretNeedsApply));
            assert!(!err.contains("hunter2"));
        }
        // A change that is not identity (the sub folder) keeps the stored password.
        let req = request(&inst, edited_with(&inst, |a| a["SubFolderPath"] = json!("shots")), None);
        assert_eq!(account_for_test(&req, &store).unwrap().password.as_deref(), Some("hunter2-secret"));
    }

    #[test]
    fn a_typed_password_wins_and_needs_no_store() {
        let (store, inst, _) = sealed_setup();
        let req = request(&inst, edited_with(&inst, |a| a["Password"] = json!("typed-one")), None);
        assert!(!needs_store(&req.account));
        assert_eq!(account_for_test(&req, &store).unwrap().password.as_deref(), Some("typed-one"));
        // Typed, with the host changed: the typed one is still the one used.
        let req = request(
            &inst,
            edited_with(&inst, |a| {
                a["Password"] = json!("typed-one");
                a["Host"] = json!("new.example.com");
            }),
            None,
        );
        let got = account_for_test(&req, &MemorySecretStore::new()).unwrap();
        assert_eq!((got.password.as_deref(), got.host()), (Some("typed-one"), "new.example.com"));
        // An emptied password stays empty (no password).
        let req = request(&inst, edited_with(&inst, |a| a["Password"] = json!("")), None);
        assert_eq!(account_for_test(&req, &store).unwrap().password.as_deref(), Some(""));
    }

    #[test]
    fn a_marker_whose_credential_is_missing_is_refused() {
        let (_, inst, _) = sealed_setup();
        // The entry is gone from the store.
        let req = request(&inst, inst.settings.clone(), None);
        assert!(account_for_test(&req, &MemorySecretStore::new()).is_err());
        // A marker with no secret reference at all.
        let mut unsealed = inst.clone();
        unsealed.secret_ref = None;
        let req = request(&unsealed, unsealed.settings.clone(), None);
        assert_eq!(
            account_for_test(&req, &MemorySecretStore::new()).unwrap_err(),
            tr(m::DestinationSettingsFtp_SecretNeedsApply)
        );
    }

    #[test]
    fn a_sealed_passphrase_is_restored_like_the_password() {
        let store = MemorySecretStore::new();
        let mut a = account(FtpProtocol::SFTP, "example.com");
        a.keypath = Some("/k".into());
        a.passphrase = Some("phrase-secret".into());
        let mut inst = instance_of(&a);
        seal_instance(&store, &mut inst, None).unwrap();
        let known = Some(PathBuf::from("/known"));
        let got = account_for_test(&request(&inst, inst.settings.clone(), known.clone()), &store).unwrap();
        assert_eq!(got.passphrase.as_deref(), Some("phrase-secret"));
        assert_ne!(got.password.as_deref(), Some(SEALED_MARKER));
    }

    #[test]
    fn sftp_without_a_known_hosts_file_is_refused_before_connecting() {
        let a = account(FtpProtocol::SFTP, "example.com");
        let inst = instance_of(&a);
        let req = request(&inst, inst.settings.clone(), None);
        assert_eq!(
            account_for_test(&req, &MemorySecretStore::new()).unwrap_err(),
            tr(m::DestinationSettingsFtp_NoKnownHosts)
        );
        assert!(precheck(&a, &Some(PathBuf::from("/known"))).is_ok());
        assert!(precheck(&account(FtpProtocol::FTP, "h"), &None).is_ok());
        assert!(precheck(&account(FtpProtocol::FTPS, "h"), &None).is_ok());
    }

    #[test]
    fn only_the_credentials_the_protocol_uses_are_needed() {
        let marked = |protocol, keypath: Option<&str>| FtpAccount {
            protocol,
            keypath: keypath.map(str::to_string),
            password: Some(SEALED_MARKER.into()),
            passphrase: Some(SEALED_MARKER.into()),
            host: Some("h".into()),
            ..FtpAccount::default()
        };
        assert_eq!(credentials_used(&marked(FtpProtocol::FTP, None)), (true, false));
        assert_eq!(credentials_used(&marked(FtpProtocol::SFTP, None)), (true, true));
        assert_eq!(credentials_used(&marked(FtpProtocol::SFTP, Some("/k"))), (false, true));
        // FTP: a stale passphrase marker neither needs the store nor blocks; it is dropped, not sent.
        let mut ftp = marked(FtpProtocol::FTP, None);
        ftp.password = Some("pw".into());
        assert!(!needs_store(&ftp));
        let got = resolve_secrets(&ftp, None).unwrap();
        assert_eq!((got.password.as_deref(), got.passphrase.as_deref()), (Some("pw"), None));
        // Key-only SFTP: the password marker is ignored, the passphrase one is restored.
        let key_only = marked(FtpProtocol::SFTP, Some("/k"));
        assert!(needs_store(&key_only));
        let hydrated = FtpAccount { passphrase: Some("phrase".into()), ..FtpAccount::default() };
        let got = resolve_secrets(&key_only, Some(&hydrated)).unwrap();
        assert_eq!((got.password, got.passphrase.as_deref()), (None, Some("phrase")));
        // SFTP with a password marker and no stored one is refused.
        assert!(resolve_secrets(&marked(FtpProtocol::SFTP, None), Some(&hydrated)).is_err());
    }

    #[test]
    fn a_dropped_sealed_password_is_told() {
        let mut a = account(FtpProtocol::FTP, "example.com");
        a.password = Some(SEALED_MARKER.into());
        let edited = remote::instance_settings(&a);
        let mut saved = edited.clone();
        assert!(!sealed_secret_dropped(&edited, &saved));
        saved["FTPAccountList"][0]["Password"] = json!("");
        assert!(sealed_secret_dropped(&edited, &saved));
        // Emptied or replaced by the user: not a drop.
        let mut typed = edited.clone();
        typed["FTPAccountList"][0]["Password"] = json!("new");
        assert!(!sealed_secret_dropped(&typed, &saved));
        assert!(!sealed_secret_dropped(&json!({}), &json!({})));
    }

    #[test]
    fn an_unreadable_account_is_an_error_not_a_panic() {
        let inst = instance_of(&account(FtpProtocol::FTP, "h"));
        assert!(TestRequest::new(&inst, json!({}), UploadersConfig::default(), None).is_err());
    }

    #[test]
    fn the_result_line_is_one_short_line_without_credentials() {
        let ok = ConnectionTest { ok: true, message: "Connected to example.com over FTP.".into(), host_key: None };
        assert_eq!(format_test_result(&ok, &[]), "Connected to example.com over FTP.");
        // The SSH host key's status follows the message.
        let bare = ConnectionTest {
            ok: true,
            message: "Connected to example.com over SFTP.".into(),
            host_key: Some(HostKeyInfo { algorithm: "ssh-ed25519".into(), fingerprint: "SHA256:abc".into(), newly_trusted: true }),
        };
        assert_eq!(
            format_test_result(&bare, &[]),
            "Connected to example.com over SFTP. SSH host key SHA256:abc was not known before and is now remembered."
        );
        let known = ConnectionTest { host_key: Some(HostKeyInfo { newly_trusted: false, ..bare.host_key.clone().unwrap() }), ..bare };
        assert!(format_test_result(&known, &[]).ends_with("SSH host key SHA256:abc matches the remembered one."));
        // A credential in a message is replaced, newlines collapse and a long message is cut.
        let leaky = ConnectionTest { ok: false, message: "530 bad password hunter2-secret\r\nfor mike".into(), host_key: None };
        let line = format_test_result(&leaky, &["hunter2-secret", "xy"]);
        assert_eq!(line, "530 bad password *** for mike");
        let long = ConnectionTest { ok: false, message: "x".repeat(1000), host_key: None };
        let line = format_test_result(&long, &[]);
        assert_eq!(line.chars().count(), MAX_RESULT_CHARS + 3);
        assert!(line.ends_with("..."));
    }
}
