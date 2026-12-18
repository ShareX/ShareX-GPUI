//! The Amazon S3 page of the Destination settings window's Instances tab (issue #80): the same field model as the
//! generic form ([`crate::destination_settings_form_view::SettingsForm`]), arranged like the legacy page
//! (`DestinationSettingsPageBuilder.BuildAmazonS3Cards`) into a "Settings" card and an "Advanced" card, with the
//! Endpoints and Storage Class combo boxes, the `...` and `?` link buttons, the Multipart Concurrency number box, the
//! Remove File Extension check boxes and the URL preview.
//!
//! The top half of this file is the pure model (which keys sit in which card, the enable rules, the endpoint fill,
//! the preview inputs, the concurrency clamp, the seeding of absent members); it has unit tests and needs no window.
//! The bottom half only draws it. Every control is one of the form's own controls, so Apply, the dirty check, the
//! validation and the sealed-credential handling are the generic form's, unchanged.

use sharex_ui::border::ScaledBorder;
use crate::destination_form::{FieldKind, FormField, RawInput, format_label, raw_input_of};
use crate::destination_ftp_view::{check_of, labeled, state_of, text_editor, text_of};
use crate::destination_settings_form_view::{RowControl, SettingsForm};
use gpui::component::input::{Input, InputState};
use gpui::{
    App, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use serde_json::Value;
use sharex_theme::Palette;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::fields::by_value;
use sharex_ui::form::{check_box, combo_box, combo_list, compact_button, text_box_frame};
use sharex_ui::hsla;
use sharex_uploaders::config::{AmazonS3Settings, AmazonS3StorageClass};
use sharex_uploaders::s3::{S3_ENDPOINTS, s3_endpoint_for, s3_preview_url_at};
use std::rc::Rc;
use sharex_ui::text_undo::SetText as _;

/// The uploader id of an Amazon S3 instance.
pub(crate) const UPLOADER_ID: &str = "AmazonS3";
/// The page title (the destination's display name).
pub(crate) const PAGE_TITLE: &str = "Amazon S3";
/// `AmazonS3Settings.MinMultipartConcurrency` and `MaxMultipartConcurrency` (legacy `AmazonS3Settings`).
pub(crate) const MIN_MULTIPART_CONCURRENCY: i64 = 1;
pub(crate) const MAX_MULTIPART_CONCURRENCY: i64 = 16;

const IAM_URL: &str = "https://console.aws.amazon.com/iam/home?#security_credential";
const S3_CONSOLE_URL: &str = "https://console.aws.amazon.com/s3/home";
const STORAGE_CLASSES_URL: &str = "https://aws.amazon.com/s3/storage-classes/";

/// Whether an instance of `uploader` gets this page.
pub(crate) fn is_s3(uploader: &str) -> bool {
    uploader.eq_ignore_ascii_case(UPLOADER_ID)
}

// ---- Layout model ----

/// What one row of a card holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowKind {
    /// A text or password box bound to the member `key`.
    Text,
    /// The Endpoints drop-down: choosing an entry fills Endpoint and Region. It has no member of its own.
    Endpoints,
    /// The Storage Class drop-down, bound to the member `key`.
    StorageClass,
    /// A check box bound to the member `key`.
    Check,
    /// A number box bound to the member `key`, clamped to the multipart concurrency range.
    Concurrency,
    /// The three Remove File Extension On check boxes ([`REMOVE_EXTENSION_KEYS`]).
    RemoveExtensions,
    /// The read-only URL preview. It has no member.
    Preview,
}

/// A button beside a row's editor (`EditorWithButton`) that opens a web page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Link {
    pub text: &'static str,
    pub url: &'static str,
}

/// One row of a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RowSpec {
    pub kind: RowKind,
    /// The settings member the row edits (empty for rows without one).
    pub key: &'static str,
    /// The text `format_label` turns into the row's label.
    pub label: &'static str,
    pub link: Option<Link>,
    /// The check box member that must be on for the row to accept input.
    pub enabled_by: Option<&'static str>,
}

const fn row(kind: RowKind, key: &'static str, label: &'static str) -> RowSpec {
    RowSpec {
        kind,
        key,
        label,
        link: None,
        enabled_by: None,
    }
}

/// The Remove File Extension On check boxes: member, label source.
pub(crate) const REMOVE_EXTENSION_KEYS: [(&str, &str); 3] = [
    ("RemoveExtensionImage", "Image"),
    ("RemoveExtensionVideo", "Video"),
    ("RemoveExtensionText", "Text"),
];

/// The "Settings" card, in the legacy order.
pub(crate) const SETTINGS_CARD: &[RowSpec] = &[
    RowSpec {
        link: Some(Link {
            text: "...",
            url: IAM_URL,
        }),
        ..row(RowKind::Text, "AccessKeyID", "AccessKeyID")
    },
    row(RowKind::Text, "SecretAccessKey", "SecretAccessKey"),
    row(RowKind::Endpoints, "", "Endpoints"),
    row(RowKind::Text, "Endpoint", "Endpoint"),
    row(RowKind::Text, "Region", "Region"),
    RowSpec {
        link: Some(Link {
            text: "...",
            url: S3_CONSOLE_URL,
        }),
        ..row(RowKind::Text, "Bucket", "Bucket")
    },
    row(RowKind::Text, "ObjectPrefix", "ObjectPrefix"),
    row(RowKind::Check, "UseCustomCNAME", "UseCustomCNAME"),
    RowSpec {
        enabled_by: Some("UseCustomCNAME"),
        ..row(RowKind::Text, "CustomDomain", "CustomDomain")
    },
    row(RowKind::Preview, "", "URLPreview"),
];

/// The "Advanced" card, in the legacy order.
pub(crate) const ADVANCED_CARD: &[RowSpec] = &[
    RowSpec {
        link: Some(Link {
            text: "?",
            url: STORAGE_CLASSES_URL,
        }),
        ..row(RowKind::StorageClass, "StorageClass", "StorageClass")
    },
    row(RowKind::Check, "SignedPayload", "SignedPayload"),
    row(RowKind::Check, "UseMultipartUpload", "UseMultipartUpload"),
    RowSpec {
        enabled_by: Some("UseMultipartUpload"),
        ..row(
            RowKind::Concurrency,
            "MultipartConcurrency",
            "MultipartConcurrency",
        )
    },
    row(RowKind::Check, "SetPublicACL", "SetPublicACL"),
    row(RowKind::Check, "UsePathStyle", "UsePathStyle"),
    row(RowKind::RemoveExtensions, "", "RemoveFileExtensionOn"),
];

/// Every settings member the page shows, in page order: the keys the form lists first.
pub(crate) fn page_keys() -> Vec<&'static str> {
    let mut keys = Vec::new();
    for spec in SETTINGS_CARD.iter().chain(ADVANCED_CARD) {
        match spec.kind {
            RowKind::RemoveExtensions => keys.extend(REMOVE_EXTENSION_KEYS.iter().map(|(k, _)| *k)),
            RowKind::Endpoints | RowKind::Preview => {}
            _ => keys.push(spec.key),
        }
    }
    keys
}

/// Whether a row accepts input, given how the gating check box is set (Custom Domain follows Use Custom CNAME, Multipart
/// Concurrency follows Use Multipart Upload).
pub(crate) fn row_enabled(spec: &RowSpec, checked: impl Fn(&str) -> bool) -> bool {
    spec.enabled_by.is_none_or(checked)
}

/// Whether the form's fields fit the page: every page member exists with the editor kind its row needs. A member of
/// another type (a hand-edited file) keeps the generic form.
pub(crate) fn layout_supported(fields: &[FormField]) -> bool {
    let kind_of = |key: &str| fields.iter().find(|f| f.key == key).map(|f| f.kind);
    SETTINGS_CARD
        .iter()
        .chain(ADVANCED_CARD)
        .all(|spec| match spec.kind {
            RowKind::Text => matches!(kind_of(spec.key), Some(FieldKind::Text | FieldKind::Secret)),
            RowKind::Check => kind_of(spec.key) == Some(FieldKind::Bool),
            RowKind::StorageClass => matches!(
                kind_of(spec.key),
                Some(FieldKind::Text | FieldKind::Integer)
            ),
            RowKind::Concurrency => kind_of(spec.key) == Some(FieldKind::Integer),
            RowKind::RemoveExtensions => REMOVE_EXTENSION_KEYS
                .iter()
                .all(|(k, _)| kind_of(k) == Some(FieldKind::Bool)),
            RowKind::Endpoints | RowKind::Preview => true,
        })
}

// ---- Absent members ----

/// `settings` with every member of [`AmazonS3Settings`] the object lacks added with its default value, and the list of
/// what was added. An instance made with `{}` (or by an older build) stores only some members; the page needs all of
/// them, and `AmazonS3` replaces its whole settings struct, so an absent member already means its default.
pub(crate) fn seed(settings: &Value) -> (Value, Vec<(String, Value)>) {
    let mut seeded = settings.clone();
    let mut added = Vec::new();
    let defaults = serde_json::to_value(AmazonS3Settings::default()).unwrap_or(Value::Null);
    if let (Some(obj), Some(defaults)) = (seeded.as_object_mut(), defaults.as_object()) {
        for (key, value) in defaults {
            if !obj.contains_key(key) {
                obj.insert(key.clone(), value.clone());
                added.push((key.clone(), value.clone()));
            }
        }
    }
    (seeded, added)
}

/// Removes the seeded members the edit left at their default: the page shows an absent member as its default, and
/// only an edit may make it part of the stored settings.
pub(crate) fn strip_seeded(settings: &mut Value, added: &[(String, Value)]) {
    if let Some(obj) = settings.as_object_mut() {
        for (key, default) in added {
            if obj.get(key) == Some(default) {
                obj.remove(key);
            }
        }
    }
}

// ---- Concurrency ----

/// A multipart concurrency inside `MIN_MULTIPART_CONCURRENCY..=MAX_MULTIPART_CONCURRENCY`.
pub(crate) fn clamp_concurrency(n: i64) -> i64 {
    n.clamp(MIN_MULTIPART_CONCURRENCY, MAX_MULTIPART_CONCURRENCY)
}

/// The text of the number box after a spinner step of `delta`: a number is stepped from and clamped; text that is
/// not a number steps from the minimum.
pub(crate) fn step_concurrency(text: &str, delta: i64) -> String {
    let current = text
        .trim()
        .parse::<i64>()
        .unwrap_or(MIN_MULTIPART_CONCURRENCY);
    clamp_concurrency(current.saturating_add(delta)).to_string()
}

/// The raw inputs with the number box clamped (`NumericUpDown` keeps its value inside Minimum..Maximum): only a box the
/// user changed, so a stored out-of-range value is not an edit by itself. Text that is not a number is left for the
/// form's own error.
pub(crate) fn normalize_raw(fields: &[FormField], raw: &mut [RawInput]) {
    for (field, now) in fields.iter().zip(raw.iter_mut()) {
        if field.key != "MultipartConcurrency" || *now == raw_input_of(field) {
            continue;
        }
        if let RawInput::Text(text) = now
            && let Ok(n) = text.trim().parse::<i64>()
        {
            *text = clamp_concurrency(n).to_string();
        }
    }
}

// ---- Endpoints ----

/// The Endpoints drop-down entries (the endpoints' display names).
pub(crate) fn endpoint_names() -> Vec<SharedString> {
    S3_ENDPOINTS
        .iter()
        .map(|e| SharedString::from(e.name))
        .collect()
}

/// The entry the Endpoints drop-down preselects for the Endpoint text.
pub(crate) fn endpoint_index(endpoint: &str) -> Option<usize> {
    let found = s3_endpoint_for(endpoint)?;
    S3_ENDPOINTS
        .iter()
        .position(|e| e.endpoint == found.endpoint)
}

/// The Endpoint and Region texts choosing entry `index` writes.
pub(crate) fn endpoint_fill(index: usize) -> Option<(&'static str, &'static str)> {
    S3_ENDPOINTS.get(index).map(|e| (e.endpoint, e.region))
}

// ---- Storage class ----

/// The Storage Class drop-down entries: the localized description of each class (`AmazonS3StorageClass_*`).
pub(crate) fn storage_class_labels() -> Vec<SharedString> {
    AmazonS3StorageClass::ALL
        .iter()
        .map(|c| {
            SharedString::from(sharex_l10n::enum_description(
                "AmazonS3StorageClass",
                c.name(),
                c.name(),
            ))
        })
        .collect()
}

/// The drop-down entry for the stored value: a name (any case) for a text member, an index for an integer one.
pub(crate) fn storage_class_index(kind: FieldKind, text: &str) -> Option<usize> {
    match kind {
        FieldKind::Integer => text
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|i| *i < AmazonS3StorageClass::ALL.len()),
        _ => AmazonS3StorageClass::from_name(text).map(AmazonS3StorageClass::index),
    }
}

/// The text choosing entry `index` writes, in the member's own type: the name, or the index for an integer member.
pub(crate) fn storage_class_text(kind: FieldKind, index: usize) -> Option<String> {
    let class = AmazonS3StorageClass::ALL.get(index)?;
    Some(match kind {
        FieldKind::Integer => index.to_string(),
        _ => class.name().to_string(),
    })
}

// ---- Preview ----

/// What the URL preview reads from the form.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PreviewInputs {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub object_prefix: String,
    pub custom_domain: String,
    pub use_custom_cname: bool,
    pub use_path_style: bool,
    pub remove_extension_image: bool,
    pub remove_extension_video: bool,
    pub remove_extension_text: bool,
}

impl PreviewInputs {
    /// Reads the inputs through `text` and `check`, which answer by settings member.
    pub(crate) fn read(text: impl Fn(&str) -> String, check: impl Fn(&str) -> bool) -> Self {
        Self {
            endpoint: text("Endpoint"),
            region: text("Region"),
            bucket: text("Bucket"),
            object_prefix: text("ObjectPrefix"),
            custom_domain: text("CustomDomain"),
            use_custom_cname: check("UseCustomCNAME"),
            use_path_style: check("UsePathStyle"),
            remove_extension_image: check("RemoveExtensionImage"),
            remove_extension_video: check("RemoveExtensionVideo"),
            remove_extension_text: check("RemoveExtensionText"),
        }
    }

    fn settings(&self) -> AmazonS3Settings {
        AmazonS3Settings {
            endpoint: Some(self.endpoint.clone()),
            region: Some(self.region.clone()),
            bucket: Some(self.bucket.clone()),
            object_prefix: Some(self.object_prefix.clone()),
            custom_domain: Some(self.custom_domain.clone()),
            use_custom_cname: self.use_custom_cname,
            use_path_style: self.use_path_style,
            remove_extension_image: self.remove_extension_image,
            remove_extension_video: self.remove_extension_video,
            remove_extension_text: self.remove_extension_text,
            ..AmazonS3Settings::default()
        }
    }

    /// The preview URL at `instant` (`AmazonS3.GetPreviewURL`).
    pub(crate) fn url_at(&self, instant: chrono::DateTime<chrono::Local>) -> String {
        s3_preview_url_at(&self.settings(), instant)
    }
}

// ---- Drawing ----

/// A combo box of the page; the window keeps which one is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum S3Combo {
    Endpoints,
    StorageClass,
}

/// The window's callbacks into the page.
pub(crate) struct S3Hooks<V> {
    /// A check box (by field index) was clicked.
    pub on_check: fn(&mut V, usize, bool, &mut Context<V>),
    /// A combo box asks to open (`true`) or close (`false`).
    pub set_open: fn(&mut V, S3Combo, bool, &mut Context<V>),
}

impl<V> Clone for S3Hooks<V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<V> Copy for S3Hooks<V> {}

/// The page: the title, the Settings card and the Advanced card, then a note naming the members only the JSON view edits.
pub(crate) fn render<V: 'static>(
    form: &SettingsForm,
    p: &Palette,
    id_prefix: &str,
    open: Option<S3Combo>,
    hooks: S3Hooks<V>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> gpui::Div {
    let settings_title = SharedString::from(sharex_l10n::tr(
        sharex_l10n::uploaders::DestinationSettings_Settings,
    ));
    let advanced_title = SharedString::from(format_label("Advanced"));
    let mut page = div().flex().flex_col().gap(px(10.0)).child(
        div()
            .text_size(px(18.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .child(PAGE_TITLE),
    );
    for (title, specs) in [
        (settings_title, SETTINGS_CARD),
        (advanced_title, ADVANCED_CARD),
    ] {
        let mut card = div()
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
                    .child(title),
            );
        for spec in specs {
            card = card.child(render_row(
                form, spec, p, id_prefix, open, hooks, window, cx,
            ));
        }
        page = page.child(card);
    }
    let page_keys = page_keys();
    let mut hidden: Vec<String> = form
        .field_keys()
        .filter(|k| !page_keys.contains(k))
        .map(str::to_string)
        .collect();
    hidden.extend(form.unsupported().iter().cloned());
    if !hidden.is_empty() {
        page = page.child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(p.text_secondary))
                .child(
                    sharex_l10n::tr(sharex_l10n::main::DestinationSettingsFtp_NotShown)
                        .replace("{0}", &hidden.join(", ")),
                ),
        );
    }
    page
}

#[allow(clippy::too_many_arguments)]
fn render_row<V: 'static>(
    form: &SettingsForm,
    spec: &RowSpec,
    p: &Palette,
    id_prefix: &str,
    open: Option<S3Combo>,
    hooks: S3Hooks<V>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> gpui::AnyElement {
    let enabled = row_enabled(spec, |key| check_of(form, key));
    let label = format_label(spec.label);
    match spec.kind {
        RowKind::Check => {
            check_row(form, spec.key, None, id_prefix, p, hooks, cx).into_any_element()
        }
        RowKind::RemoveExtensions => {
            let mut boxes = div().flex().items_center().gap(px(12.0));
            for (key, text) in REMOVE_EXTENSION_KEYS {
                boxes = boxes.child(check_row(
                    form,
                    key,
                    Some(format_label(text)),
                    id_prefix,
                    p,
                    hooks,
                    cx,
                ));
            }
            labeled(&label, boxes, p).into_any_element()
        }
        RowKind::Preview => {
            let inputs = PreviewInputs::read(|k| text_of(form, k, cx), |k| check_of(form, k));
            let url = inputs.url_at(chrono::Local::now());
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
            let Some(state) = state_of(form, spec.key) else {
                return div().into_any_element();
            };
            let editor = text_editor(state, &label, enabled, p, cx);
            labeled(&label, with_link(editor, spec.link, spec.key, p), p).into_any_element()
        }
        RowKind::Concurrency => {
            let Some(state) = state_of(form, spec.key) else {
                return div().into_any_element();
            };
            labeled(&label, number_editor(state, spec.key, &label, enabled, p, cx), p).into_any_element()
        }
        RowKind::Endpoints => {
            let (Some(endpoint), Some(region)) = (
                state_of(form, "Endpoint").cloned(),
                state_of(form, "Region").cloned(),
            ) else {
                return div().into_any_element();
            };
            let current = endpoint.read(cx).value().to_string();
            let selected = endpoint_index(&current);
            let pick: combo::OnSelect = Rc::new(move |index, window, cx| {
                if let Some((ep, rg)) = endpoint_fill(index) {
                    endpoint.set_text(ep.to_string(), window, cx);
                    region.set_text(rg.to_string(), window, cx);
                }
            });
            let editor = combo_control(
                format!("{id_prefix}-s3-endpoints"),
                &label,
                S3Combo::Endpoints,
                endpoint_names(),
                selected,
                open,
                pick,
                hooks,
                p,
                window,
                cx,
            );
            labeled(&label, editor, p).into_any_element()
        }
        RowKind::StorageClass => {
            let Some(index) = form.index_of(spec.key) else {
                return div().into_any_element();
            };
            let (RowControl::Text(state), Some(kind)) =
                (form.control_at(index), form.field_at(index).map(|f| f.kind))
            else {
                return div().into_any_element();
            };
            let state = state.clone();
            let selected = storage_class_index(kind, state.read(cx).value().as_ref());
            let pick: combo::OnSelect = Rc::new(move |index, window, cx| {
                if let Some(text) = storage_class_text(kind, index) {
                    state.set_text(text, window, cx);
                }
            });
            let editor = combo_control(
                format!("{id_prefix}-s3-storage-class"),
                &label,
                S3Combo::StorageClass,
                storage_class_labels(),
                // Legacy `EnumCombo` shows the first entry when the value matches none.
                Some(selected.unwrap_or(0)),
                open,
                pick,
                hooks,
                p,
                window,
                cx,
            );
            labeled(&label, with_link(editor, spec.link, spec.key, p), p).into_any_element()
        }
    }
}

/// A check box with the same ids and callback as the generic form's; `label` overrides the field's own label.
fn check_row<V: 'static>(
    form: &SettingsForm,
    key: &str,
    label: Option<String>,
    id_prefix: &str,
    p: &Palette,
    hooks: S3Hooks<V>,
    cx: &mut Context<V>,
) -> gpui::Stateful<gpui::Div> {
    let index = form.index_of(key).unwrap_or(usize::MAX);
    let on = check_of(form, key);
    let label = label.unwrap_or_else(|| format_label(key));
    let on_check = hooks.on_check;
    check_box(
        SharedString::from(format!("{id_prefix}-check-{index}")),
        label,
        on,
        true,
        p,
        by_value(cx, move |this: &mut V, v: bool, _, cx| {
            on_check(this, index, v, cx)
        }),
    )
    .font_weight(FontWeight::NORMAL)
}

/// `EditorWithButton`: the editor, then a compact button that opens `link`.
fn with_link(editor: gpui::Div, link: Option<Link>, key: &str, p: &Palette) -> gpui::Div {
    let Some(link) = link else { return editor };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(editor)
        .child(compact_button(
            SharedString::from(format!("s3-link-{key}")),
            link.text,
            true,
            p,
            move |_, _| sharex_core::shell::open_url(link.url),
        ))
}

/// A `NumericUpDown`: the number box with two 34px spinner buttons on the right. The number box is named `name`
/// (the row's label) for screen readers (D034).
fn number_editor(
    state: &Entity<InputState>,
    key: &str,
    name: &str,
    enabled: bool,
    p: &Palette,
    cx: &App,
) -> gpui::Div {
    sharex_ui::focus::skip_input(state, !enabled, cx);
    // A button stops at its end of the range (`SetValidSpinDirection`); with no number in the box both step.
    let value = state.read(cx).value().trim().parse::<i64>().ok();
    let can = |up: bool| enabled && value.is_none_or(|v| if up { v < MAX_MULTIPART_CONCURRENCY } else { v > MIN_MULTIPART_CONCURRENCY });
    let spin = |suffix: &str, up: bool, delta: i64| {
        let state = state.clone();
        sharex_ui::form::spin_button(SharedString::from(format!("s3-{key}-{suffix}")), up, can(up), p, move |_, window, cx| {
            let next = step_concurrency(state.read(cx).value().as_ref(), delta);
            state.set_text(next, window, cx);
        })
    };
    div().flex().items_center().child(
        text_box_frame(enabled, p)
            .w(px(130.0))
            .pr(px(0.0))
            .child(
                div().flex_1().min_w_0().child(
                    sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state)
                        .appearance(false)
                        .px_0(), name.to_string())
                        .disabled(!enabled), state),
                ),
            )
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(spin("up", true, 1))
                    .child(spin("down", false, -1)),
            ),
    )
}

/// A combo box (`ComboBox.form-control`) whose list the window opens and closes through the hooks, named `name` (the
/// row's label) for screen readers (D034).
#[allow(clippy::too_many_arguments)]
fn combo_control<V: 'static>(
    id: String,
    name: &str,
    which: S3Combo,
    items: Vec<SharedString>,
    selected: Option<usize>,
    open: Option<S3Combo>,
    pick: combo::OnSelect,
    hooks: S3Hooks<V>,
    p: &Palette,
    window: &mut Window,
    cx: &mut Context<V>,
) -> gpui::Div {
    let is_open = open == Some(which);
    let entity = cx.entity().downgrade();
    let set_open = hooks.set_open;
    let select: combo::OnSelect = {
        let entity = entity.clone();
        Rc::new(move |index, window, cx| {
            pick(index, window, cx);
            let _ = entity.update(cx, |this, cx| set_open(this, which, false, cx));
        })
    };
    let open_cb = by_value(cx, move |this: &mut V, open: bool, _, cx| {
        set_open(this, which, open, cx)
    });
    let keys = ComboKeys::new(is_open, items.clone(), selected, open_cb, {
        let select = select.clone();
        move |i, w, cx| select(i, w, cx)
    });
    let text = selected
        .and_then(|i| items.get(i).cloned())
        .unwrap_or_default();
    let trigger = sharex_ui::a11y::name(combo_box(SharedString::from(id.clone()), text, 0.0, true, is_open, p), name.to_string())
        .w_full()
        .on_click(cx.listener(move |this, _, _, cx| set_open(this, which, !is_open, cx)));
    let (trigger, list_keys) =
        combo::attach(SharedString::from(id.clone()), trigger, keys, p, window, cx);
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

/// The settings member names of [`AmazonS3Settings`], as JSON writes them (for the layout test).
#[cfg(test)]
fn default_member_names() -> std::collections::BTreeSet<String> {
    match serde_json::to_value(AmazonS3Settings::default()) {
        Ok(Value::Object(map)) => map.keys().cloned().collect(),
        _ => Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::destination_form::{apply_form, form_fields};
    use chrono::TimeZone;
    use serde_json::json;

    fn noon() -> chrono::DateTime<chrono::Local> {
        chrono::Local
            .with_ymd_and_hms(2026, 3, 9, 12, 0, 0)
            .unwrap()
    }

    fn fields_of(settings: &Value) -> Vec<FormField> {
        form_fields(settings, &page_keys()).0
    }

    /// Applies untouched controls the way `SettingsForm::edited_settings` does, with the seeding around it.
    fn untouched(stored: &Value) -> Value {
        let (seeded, added) = seed(stored);
        let fields = fields_of(&seeded);
        let mut raw: Vec<RawInput> = fields.iter().map(raw_input_of).collect();
        normalize_raw(&fields, &mut raw);
        let mut out = apply_form(&seeded, &fields, &raw).unwrap();
        strip_seeded(&mut out, &added);
        out
    }

    #[test]
    fn layout_keys_are_exactly_the_s3_settings_members() {
        let mut keys: Vec<String> = page_keys().into_iter().map(str::to_string).collect();
        keys.sort();
        let mut unique = keys.clone();
        unique.dedup();
        assert_eq!(keys, unique, "a member sits in one row only");
        assert_eq!(
            keys.into_iter().collect::<std::collections::BTreeSet<_>>(),
            default_member_names()
        );
    }

    #[test]
    fn cards_hold_the_legacy_rows_in_order() {
        let settings: Vec<_> = SETTINGS_CARD.iter().map(|r| (r.kind, r.key)).collect();
        assert_eq!(
            settings,
            [
                (RowKind::Text, "AccessKeyID"),
                (RowKind::Text, "SecretAccessKey"),
                (RowKind::Endpoints, ""),
                (RowKind::Text, "Endpoint"),
                (RowKind::Text, "Region"),
                (RowKind::Text, "Bucket"),
                (RowKind::Text, "ObjectPrefix"),
                (RowKind::Check, "UseCustomCNAME"),
                (RowKind::Text, "CustomDomain"),
                (RowKind::Preview, ""),
            ]
        );
        let advanced: Vec<_> = ADVANCED_CARD.iter().map(|r| (r.kind, r.key)).collect();
        assert_eq!(
            advanced,
            [
                (RowKind::StorageClass, "StorageClass"),
                (RowKind::Check, "SignedPayload"),
                (RowKind::Check, "UseMultipartUpload"),
                (RowKind::Concurrency, "MultipartConcurrency"),
                (RowKind::Check, "SetPublicACL"),
                (RowKind::Check, "UsePathStyle"),
                (RowKind::RemoveExtensions, ""),
            ]
        );
        assert_eq!(
            REMOVE_EXTENSION_KEYS.map(|(_, label)| label),
            ["Image", "Video", "Text"]
        );
    }

    #[test]
    fn link_buttons_open_the_legacy_pages() {
        let link = |key: &str| {
            SETTINGS_CARD
                .iter()
                .chain(ADVANCED_CARD)
                .find(|r| r.key == key)
                .and_then(|r| r.link)
        };
        assert_eq!(
            link("AccessKeyID"),
            Some(Link {
                text: "...",
                url: "https://console.aws.amazon.com/iam/home?#security_credential"
            })
        );
        assert_eq!(
            link("Bucket"),
            Some(Link {
                text: "...",
                url: "https://console.aws.amazon.com/s3/home"
            })
        );
        assert_eq!(
            link("StorageClass"),
            Some(Link {
                text: "?",
                url: "https://aws.amazon.com/s3/storage-classes/"
            })
        );
        assert_eq!(
            SETTINGS_CARD
                .iter()
                .chain(ADVANCED_CARD)
                .filter(|r| r.link.is_some())
                .count(),
            3
        );
    }

    #[test]
    fn rows_are_gated_by_their_check_boxes() {
        let spec = |key: &str| {
            *SETTINGS_CARD
                .iter()
                .chain(ADVANCED_CARD)
                .find(|r| r.key == key)
                .unwrap()
        };
        let on = |k: &str| k == "UseCustomCNAME";
        assert!(row_enabled(&spec("CustomDomain"), on));
        assert!(!row_enabled(&spec("CustomDomain"), |_| false));
        let multipart = |k: &str| k == "UseMultipartUpload";
        assert!(row_enabled(&spec("MultipartConcurrency"), multipart));
        assert!(!row_enabled(&spec("MultipartConcurrency"), on));
        // Nothing else is gated.
        let gated: Vec<_> = SETTINGS_CARD
            .iter()
            .chain(ADVANCED_CARD)
            .filter(|r| r.enabled_by.is_some())
            .map(|r| r.key)
            .collect();
        assert_eq!(gated, ["CustomDomain", "MultipartConcurrency"]);
    }

    #[test]
    fn a_full_default_settings_object_fits_the_page() {
        let stored = serde_json::to_value(AmazonS3Settings::default()).unwrap();
        assert!(layout_supported(&fields_of(&stored)));
        // Absent members are seeded, so a sparse object fits too.
        let (seeded, added) = seed(&json!({}));
        assert!(layout_supported(&fields_of(&seeded)));
        assert_eq!(added.len(), page_keys().len());
        // A member of another type does not.
        let odd = json!({ "UseMultipartUpload": "yes" });
        let (seeded, _) = seed(&odd);
        assert!(!layout_supported(&fields_of(&seeded)));
    }

    #[test]
    fn untouched_controls_leave_the_stored_settings_exactly() {
        let full = serde_json::to_value(AmazonS3Settings::default()).unwrap();
        let mut sealed = full.clone();
        sealed["SecretAccessKey"] = json!("<stored securely>");
        sealed["Bucket"] = json!("media");
        let mut extra = full.clone();
        extra["SomethingNew"] = json!({ "a": 1 });
        extra["Another"] = json!("kept");
        let mut out_of_range = full.clone();
        out_of_range["MultipartConcurrency"] = json!(99);
        let mut numeric_class = full.clone();
        numeric_class["StorageClass"] = json!(2);
        for stored in [
            json!({}),
            json!({ "StorageClass": "STANDARD_IA" }),
            full,
            sealed,
            extra,
            out_of_range,
            numeric_class,
        ] {
            assert_eq!(untouched(&stored), stored);
        }
    }

    #[test]
    fn an_edit_of_a_seeded_member_is_stored_and_the_rest_stays_absent() {
        let (seeded, added) = seed(&json!({ "Bucket": "b" }));
        let fields = fields_of(&seeded);
        let mut raw: Vec<RawInput> = fields.iter().map(raw_input_of).collect();
        let at = |key: &str| fields.iter().position(|f| f.key == key).unwrap();
        raw[at("Region")] = RawInput::Text("eu-west-1".into());
        raw[at("UsePathStyle")] = RawInput::Bool(true);
        let mut out = apply_form(&seeded, &fields, &raw).unwrap();
        strip_seeded(&mut out, &added);
        assert_eq!(
            out,
            json!({ "Bucket": "b", "Region": "eu-west-1", "UsePathStyle": true })
        );
    }

    #[test]
    fn a_typed_secret_replaces_the_sealed_marker_and_an_emptied_one_clears() {
        let stored = json!({ "SecretAccessKey": "<stored securely>" });
        let (seeded, added) = seed(&stored);
        let fields = fields_of(&seeded);
        let at = fields
            .iter()
            .position(|f| f.key == "SecretAccessKey")
            .unwrap();
        assert_eq!(fields[at].kind, FieldKind::Secret);
        assert_eq!(
            raw_input_of(&fields[at]),
            RawInput::Text("<stored securely>".into())
        );
        assert!(crate::destination_form::secret_edited(&fields, &{
            let mut raw: Vec<RawInput> = fields.iter().map(raw_input_of).collect();
            raw[at] = RawInput::Text("new-secret".into());
            raw
        }));
        for (typed, expect) in [("new-secret", "new-secret"), ("", "")] {
            let mut raw: Vec<RawInput> = fields.iter().map(raw_input_of).collect();
            raw[at] = RawInput::Text(typed.into());
            let mut out = apply_form(&seeded, &fields, &raw).unwrap();
            strip_seeded(&mut out, &added);
            assert_eq!(out["SecretAccessKey"], json!(expect));
        }
    }

    #[test]
    fn concurrency_is_clamped_to_one_to_sixteen() {
        assert_eq!(
            (MIN_MULTIPART_CONCURRENCY, MAX_MULTIPART_CONCURRENCY),
            (1, 16)
        );
        assert_eq!(clamp_concurrency(0), 1);
        assert_eq!(clamp_concurrency(-5), 1);
        assert_eq!(clamp_concurrency(8), 8);
        assert_eq!(clamp_concurrency(17), 16);
        assert_eq!(step_concurrency("4", 1), "5");
        assert_eq!(step_concurrency("16", 1), "16");
        assert_eq!(step_concurrency("1", -1), "1");
        assert_eq!(step_concurrency("abc", 1), "2");
        // A typed value is clamped on its way to the settings; text that is no number is left for the form's error.
        let (seeded, _) = seed(&json!({}));
        let fields = fields_of(&seeded);
        let at = fields
            .iter()
            .position(|f| f.key == "MultipartConcurrency")
            .unwrap();
        for (typed, expect) in [("99", "16"), ("0", "1"), (" 7 ", "7"), ("x", "x")] {
            let mut raw: Vec<RawInput> = fields.iter().map(raw_input_of).collect();
            raw[at] = RawInput::Text(typed.into());
            normalize_raw(&fields, &mut raw);
            assert_eq!(raw[at], RawInput::Text(expect.into()));
        }
    }

    #[test]
    fn choosing_an_endpoint_fills_endpoint_and_region() {
        let ohio = S3_ENDPOINTS
            .iter()
            .position(|e| e.name == "US East (Ohio)")
            .unwrap();
        assert_eq!(
            endpoint_fill(ohio),
            Some(("s3.us-east-2.amazonaws.com", "us-east-2"))
        );
        // DreamObjects has no region: choosing it empties Region, as legacy does.
        let dream = S3_ENDPOINTS
            .iter()
            .position(|e| e.name == "DreamObjects")
            .unwrap();
        assert_eq!(
            endpoint_fill(dream),
            Some(("objects-us-east-1.dream.io", ""))
        );
        assert_eq!(endpoint_fill(S3_ENDPOINTS.len()), None);
        assert_eq!(endpoint_names().len(), S3_ENDPOINTS.len());
        assert_eq!(endpoint_names()[ohio].as_ref(), "US East (Ohio)");
    }

    #[test]
    fn the_endpoint_text_preselects_its_entry() {
        let ohio = S3_ENDPOINTS
            .iter()
            .position(|e| e.name == "US East (Ohio)")
            .unwrap();
        assert_eq!(endpoint_index("s3.us-east-2.amazonaws.com"), Some(ohio));
        assert_eq!(endpoint_index("S3.US-EAST-2.AMAZONAWS.COM"), Some(ohio));
        assert_eq!(
            endpoint_index("https://s3.us-east-2.amazonaws.com/"),
            Some(ohio)
        );
        assert_eq!(endpoint_index("minio.example.com"), None);
        assert_eq!(endpoint_index(""), None);
        // Every entry selects itself.
        for (i, e) in S3_ENDPOINTS.iter().enumerate() {
            assert_eq!(endpoint_index(e.endpoint), Some(i), "{}", e.name);
        }
    }

    #[test]
    fn storage_class_choice_keeps_the_member_type() {
        assert_eq!(
            storage_class_labels().len(),
            AmazonS3StorageClass::ALL.len()
        );
        assert_eq!(storage_class_labels()[0].as_ref(), "Amazon S3 Standard");
        assert_eq!(storage_class_index(FieldKind::Text, "STANDARD_IA"), Some(1));
        assert_eq!(storage_class_index(FieldKind::Text, "standard_ia"), Some(1));
        assert_eq!(storage_class_index(FieldKind::Text, "nonsense"), None);
        assert_eq!(storage_class_index(FieldKind::Integer, "3"), Some(3));
        assert_eq!(storage_class_index(FieldKind::Integer, "9"), None);
        assert_eq!(
            storage_class_text(FieldKind::Text, 2).as_deref(),
            Some("ONEZONE_IA")
        );
        assert_eq!(
            storage_class_text(FieldKind::Integer, 2).as_deref(),
            Some("2")
        );
        assert_eq!(storage_class_text(FieldKind::Text, 9), None);
        // The chosen text writes through the generic path without a type error.
        for stored in [json!("STANDARD"), json!(0)] {
            let (seeded, added) = seed(&json!({ "StorageClass": stored }));
            let fields = fields_of(&seeded);
            let at = fields.iter().position(|f| f.key == "StorageClass").unwrap();
            let mut raw: Vec<RawInput> = fields.iter().map(raw_input_of).collect();
            raw[at] = RawInput::Text(storage_class_text(fields[at].kind, 1).unwrap());
            let mut out = apply_form(&seeded, &fields, &raw).unwrap();
            strip_seeded(&mut out, &added);
            let want = if stored.is_number() {
                json!(1)
            } else {
                json!("STANDARD_IA")
            };
            assert_eq!(out["StorageClass"], want);
        }
    }

    #[test]
    fn the_preview_follows_its_inputs() {
        let base = PreviewInputs {
            endpoint: "s3.us-east-2.amazonaws.com".into(),
            region: "us-east-2".into(),
            bucket: "media".into(),
            object_prefix: "ShareX/%y/%mo".into(),
            ..PreviewInputs::default()
        };
        assert_eq!(
            base.url_at(noon()),
            "https://s3.us-east-2.amazonaws.com/media/ShareX/2026/03/example.png"
        );
        // No bucket or endpoint: the preview is empty.
        assert_eq!(
            PreviewInputs {
                bucket: String::new(),
                ..base.clone()
            }
            .url_at(noon()),
            ""
        );
        assert_eq!(
            PreviewInputs {
                endpoint: String::new(),
                ..base.clone()
            }
            .url_at(noon()),
            ""
        );
        // The prefix, the custom domain (only with Use Custom CNAME) and Remove Extension (image) change it.
        assert_eq!(
            PreviewInputs {
                object_prefix: "x".into(),
                ..base.clone()
            }
            .url_at(noon()),
            "https://s3.us-east-2.amazonaws.com/media/x/example.png"
        );
        let domain = PreviewInputs {
            custom_domain: "cdn.example.com".into(),
            ..base.clone()
        };
        assert_eq!(domain.url_at(noon()), base.url_at(noon()));
        let cname = PreviewInputs {
            use_custom_cname: true,
            ..domain
        };
        assert_eq!(
            cname.url_at(noon()),
            "https://cdn.example.com/ShareX/2026/03/example.png"
        );
        let bare = PreviewInputs {
            remove_extension_image: true,
            ..base.clone()
        };
        assert_eq!(
            bare.url_at(noon()),
            "https://s3.us-east-2.amazonaws.com/media/ShareX/2026/03/example"
        );
        // Video and Text only strip their own file types, so example.png keeps its extension.
        let other = PreviewInputs {
            remove_extension_video: true,
            remove_extension_text: true,
            ..base.clone()
        };
        assert_eq!(other.url_at(noon()), base.url_at(noon()));
    }

    #[test]
    fn the_preview_reads_the_page_members() {
        let text = |k: &str| match k {
            "Endpoint" => "e".to_string(),
            "Region" => "r".to_string(),
            "Bucket" => "b".to_string(),
            "ObjectPrefix" => "p".to_string(),
            "CustomDomain" => "d".to_string(),
            other => panic!("unexpected {other}"),
        };
        let inputs = PreviewInputs::read(text, |k| {
            matches!(k, "UseCustomCNAME" | "RemoveExtensionVideo")
        });
        assert_eq!(
            inputs,
            PreviewInputs {
                endpoint: "e".into(),
                region: "r".into(),
                bucket: "b".into(),
                object_prefix: "p".into(),
                custom_domain: "d".into(),
                use_custom_cname: true,
                use_path_style: false,
                remove_extension_image: false,
                remove_extension_video: true,
                remove_extension_text: false,
            }
        );
    }

    #[test]
    fn only_amazon_s3_gets_the_page() {
        assert!(is_s3("AmazonS3"));
        assert!(is_s3("amazons3"));
        assert!(!is_s3("Lambda"));
        assert!(!is_s3("BackblazeB2"));
    }

    #[test]
    fn labels_use_the_catalog_and_fall_back_like_legacy() {
        assert_eq!(format_label("AccessKeyID"), "Access Key ID");
        assert_eq!(format_label("SecretAccessKey"), "Secret Access Key");
        assert_eq!(format_label("UseCustomCNAME"), "Use Custom CNAME");
        assert_eq!(format_label("URLPreview"), "URL Preview");
        assert_eq!(
            format_label("RemoveFileExtensionOn"),
            "Remove File Extension On"
        );
        assert_eq!(
            format_label("MultipartConcurrency"),
            "Multipart Concurrency"
        );
        assert_eq!(format_label("Advanced"), "Advanced");
        assert_eq!(
            sharex_l10n::tr(sharex_l10n::uploaders::DestinationSettings_Settings),
            "Settings"
        );
    }
}
