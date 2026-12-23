//! File extension based uploader routing (ported from XerahS's `InstanceManager.FileTypeOverrides.cs`
//! and R008 §3.3 / §3.10 / §3.12).
//!
//! One routing table sends every file with a matching extension to a chosen uploader — built-in or named
//! custom uploader — regardless of whether the upload entered as Image, Text, or File. Longest matching
//! extension wins (`tar.gz` before `gz`), matching is case-insensitive on every OS, and a route whose
//! target is missing stops before sending any bytes rather than silently redirecting.

use sharex_l10n::{tr, uploaders as s};
use crate::UploadData;
use crate::config::UploadersConfig;
use crate::crypto;
use crate::custom::{CustomUploaderDestinationType, CustomUploaderItem, Interaction};
use crate::http::Job;
use crate::instances::{
    self, CustomFileType, DestinationInstance, DestinationRoute, FileTypeRef, PremadeFileType,
};
use crate::oauth::secrets::SecretStore;
use crate::result::UploadResult;
use crate::sys::lock::FileLock;
use crate::url;
use crate::{DataKind, Destinations, UploaderService};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sharex_core::files::{IMAGE_EXTENSIONS, VIDEO_EXTENSIONS, file_name_extension};
use sharex_core::settings::{TaskRouteOverride, UploaderFilter};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Extra modern image extensions accepted by Image uploaders (matching XerahS `OverrideImageExtensions`).
const EXTRA_IMAGE_EXTENSIONS: &[&str] = &["tif", "tiff", "webp", "avif", "heic", "heif", "jxl", "svg"];

/// Text extensions accepted by Text uploaders (matching XerahS `FileTypeScope.TextFileExtensions`).
pub const TEXT_FILE_EXTENSIONS: &[&str] = &[
    "txt", "text", "log", "nfo", "md", "markdown", "mdown", "mkd", "rst", "adoc", "org", "tex",
    "json", "jsonc", "json5", "yaml", "yml", "toml", "xml", "csv", "tsv", "ini", "cfg", "conf", "env", "properties",
    "html", "htm", "xhtml", "xht", "css", "scss", "less", "js", "mjs", "cjs", "ts", "tsx", "jsx",
    "c", "cpp", "cc", "cxx", "h", "hpp", "hxx", "cs", "vb", "fs", "java", "kt", "kts", "swift", "go", "gohtml",
    "rs", "py", "rb", "php", "pl", "lua", "dart", "r", "sql", "sh", "bash", "zsh", "fish", "ps1", "bat", "cmd",
    "diff", "patch", "srt", "vtt",
];

/// Prefix identifying a specific custom uploader by name in `FileTypeRoute.target`.
pub const CUSTOM_TARGET_PREFIX: &str = "custom:";
/// Prefix identifying a named destination instance by UUID in `FileTypeRoute.target`.
pub const INSTANCE_TARGET_PREFIX: &str = "instance:";

/// One extension-to-uploader route (`FileTypeOverride`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct FileTypeRoute {
    /// Lowercase extension without the leading dot (e.g. `"md"` or `"tar.gz"`).
    pub extension: String,
    /// Target uploader identifier (e.g. `"AmazonS3"`, `"Gist"`, `"custom:My Docs"`, or `"instance:<uuid>"`).
    pub target: String,
}

/// Persistent container saved in `FileTypeRoutes.json` (sidecar to `UploadersConfig.json`, keeping
/// legacy C# Avalonia `UploadersConfig.json` strictly untouched).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct FileTypeRouteTable {
    /// XerahS-style direct extension overrides (`.ext` -> uploader / custom uploader / instance).
    pub file_type_overrides: Vec<FileTypeRoute>,
    /// Named destination instances (ShareX#8868 §1, R008 §3.1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instances: Vec<DestinationInstance>,
    /// User-defined custom file types grouping extensions (ShareX#8868 §2, R008 §3.2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_file_types: Vec<CustomFileType>,
    /// Default file-type routes mapping premade/custom file types to instance UUIDs (ShareX#8868 §3, R008 §3.3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<DestinationRoute>,
}

/// A resolved uploader target for a route or upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteTarget {
    BuiltIn(UploaderService),
    CustomUploader {
        name: String,
        index: usize,
        destination_type: CustomUploaderDestinationType,
    },
    /// A named [`DestinationInstance`] resolved by its stable UUID (ShareX#8868).
    Instance {
        id: String,
        name: String,
        uploader: String,
    },
}

/// Errors resolving a user-supplied target string (from CLI or settings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteTargetError {
    NotFound(String),
    Ambiguous { query: String, matches: Vec<String> },
}

impl std::fmt::Display for RouteTargetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(q) => write!(f, "No uploader matches '{q}'."),
            Self::Ambiguous { query, matches } => {
                write!(f, "'{query}' matches several uploaders: {}.", matches.join(", "))
            }
        }
    }
}

impl std::error::Error for RouteTargetError {}

impl RouteTarget {
    /// Resolves a target query against built-in uploaders and legacy custom uploaders.
    pub fn resolve(query: &str, config: &UploadersConfig) -> Result<Self, RouteTargetError> {
        Self::resolve_with_table(query, config, &FileTypeRouteTable::default())
    }

    /// Resolves a target query against named [`DestinationInstance`]s in `table` first, then built-in
    /// uploaders and legacy custom uploaders.
    pub fn resolve_with_table(query: &str, config: &UploadersConfig, table: &FileTypeRouteTable) -> Result<Self, RouteTargetError> {
        let q = query.trim();
        if q.is_empty() {
            return Err(RouteTargetError::NotFound(String::new()));
        }

        // Explicit `instance:<id-or-name>` prefix matches `table.instances`.
        if let Some(rest) = strip_prefix_ignore_ascii_case(q, INSTANCE_TARGET_PREFIX) {
            return find_destination_instance(rest.trim(), table);
        }

        // Explicit `custom:<name>` prefix matches `UploadersConfig.custom_uploaders_list`.
        if let Some(rest) = strip_prefix_ignore_ascii_case(q, CUSTOM_TARGET_PREFIX) {
            return find_custom_uploader(rest.trim(), config);
        }

        // Named destination instance by exact UUID, exact name, or 6+ char UUID prefix.
        match find_destination_instance(q, table) {
            Ok(inst) => return Ok(inst),
            Err(e @ RouteTargetError::Ambiguous { .. }) => return Err(e),
            Err(RouteTargetError::NotFound(_)) => {}
        }

        // Built-in service identifier (e.g. "AmazonS3", "Dropbox", "Gist", "Imgur").
        if let Some(svc) = UploaderService::from_identifier(q) {
            return Ok(Self::BuiltIn(svc));
        }

        // Built-in localized display name (e.g. "Amazon S3", "GitHub Gist", "Backblaze B2").
        let built_in_by_name: Vec<UploaderService> = UploaderService::all()
            .into_iter()
            .filter(|svc| svc.service_name().eq_ignore_ascii_case(q))
            .collect();
        if built_in_by_name.len() == 1 {
            return Ok(Self::BuiltIn(built_in_by_name[0]));
        }
        if built_in_by_name.len() > 1 {
            return Err(RouteTargetError::Ambiguous {
                query: q.into(),
                matches: built_in_by_name.iter().map(|s| s.identifier().to_string()).collect(),
            });
        }

        // Custom uploader by display name (or request URL host if unnamed).
        if let Ok(custom) = find_custom_uploader(q, config) {
            return Ok(custom);
        } else if let Err(e @ RouteTargetError::Ambiguous { .. }) = find_custom_uploader(q, config) {
            return Err(e);
        }

        Err(RouteTargetError::NotFound(q.into()))
    }

    /// Canonical string stored in `FileTypeRoute.target`.
    pub fn canonical_target(&self) -> String {
        match self {
            Self::BuiltIn(svc) => svc.identifier().to_string(),
            Self::CustomUploader { name, .. } => format!("{CUSTOM_TARGET_PREFIX}{name}"),
            Self::Instance { id, .. } => format!("{INSTANCE_TARGET_PREFIX}{id}"),
        }
    }

    /// User-visible name of the uploader (for task host column, history, and CLI output).
    pub fn display_name(&self) -> String {
        match self {
            Self::BuiltIn(svc) => svc.service_name().to_string(),
            Self::CustomUploader { name, .. } | Self::Instance { name, .. } => name.clone(),
        }
    }

    /// Primary category label (`"Image"`, `"Text"`, or `"File"`).
    pub fn category_label(&self) -> &'static str {
        match self {
            Self::BuiltIn(UploaderService::Image(_)) => "Image",
            Self::BuiltIn(UploaderService::Text(_)) => "Text",
            Self::BuiltIn(UploaderService::File(_)) => "File",
            Self::CustomUploader { destination_type, .. } => {
                if destination_type.contains(CustomUploaderDestinationType::FileUploader) || destination_type.is_empty() {
                    "File"
                } else if destination_type.contains(CustomUploaderDestinationType::ImageUploader) {
                    "Image"
                } else if destination_type.contains(CustomUploaderDestinationType::TextUploader) {
                    "Text"
                } else {
                    "File"
                }
            }
            Self::Instance { uploader, .. } => match UploaderService::from_identifier(uploader) {
                Some(UploaderService::Image(_)) => "Image",
                Some(UploaderService::Text(_)) => "Text",
                _ => "File",
            },
        }
    }

    /// Display name with its category, without repeating the category when already present
    /// (matching XerahS `InstanceManager.DescribeInstance`).
    pub fn describe(&self) -> String {
        describe_with_category(&self.display_name(), self.category_label())
    }
}

/// Formats `display_name` with `(category)`, unless `display_name` already contains `(category)` (case-insensitive).
pub fn describe_with_category(display_name: &str, category: &str) -> String {
    let tag = format!("({category})");
    if display_name.to_ascii_lowercase().contains(&tag.to_ascii_lowercase()) {
        display_name.to_string()
    } else {
        format!("{display_name} ({category})")
    }
}

fn custom_uploader_display_name(item: &CustomUploaderItem) -> String {
    if !item.name.trim().is_empty() {
        item.name.trim().to_string()
    } else {
        url::host_name(&item.request_url)
    }
}

fn find_destination_instance(query: &str, table: &FileTypeRouteTable) -> Result<RouteTarget, RouteTargetError> {
    let exact: Vec<&DestinationInstance> = table
        .instances
        .iter()
        .filter(|i| i.id.eq_ignore_ascii_case(query) || i.name.eq_ignore_ascii_case(query))
        .collect();
    if exact.len() == 1 {
        let i = exact[0];
        return Ok(RouteTarget::Instance { id: i.id.clone(), name: i.name.clone(), uploader: i.uploader.clone() });
    }
    if exact.len() > 1 {
        return Err(RouteTargetError::Ambiguous {
            query: query.into(),
            matches: exact.iter().map(|i| format!("{} ({})", i.name, i.id)).collect(),
        });
    }
    if query.len() >= 6 {
        let prefix: Vec<&DestinationInstance> = table
            .instances
            .iter()
            .filter(|i| i.id.to_ascii_lowercase().starts_with(&query.to_ascii_lowercase()))
            .collect();
        if prefix.len() == 1 {
            let i = prefix[0];
            return Ok(RouteTarget::Instance { id: i.id.clone(), name: i.name.clone(), uploader: i.uploader.clone() });
        }
        if prefix.len() > 1 {
            return Err(RouteTargetError::Ambiguous {
                query: query.into(),
                matches: prefix.iter().map(|i| format!("{} ({})", i.name, i.id)).collect(),
            });
        }
    }
    Err(RouteTargetError::NotFound(query.into()))
}

fn find_custom_uploader(query: &str, config: &UploadersConfig) -> Result<RouteTarget, RouteTargetError> {
    let matches: Vec<(usize, &CustomUploaderItem, String)> = config
        .custom_uploaders_list
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let name = custom_uploader_display_name(item);
            (!name.is_empty() && name.eq_ignore_ascii_case(query)).then_some((idx, item, name))
        })
        .collect();
    match matches.len() {
        0 => Err(RouteTargetError::NotFound(query.into())),
        1 => {
            let (index, item, name) = &matches[0];
            Ok(RouteTarget::CustomUploader {
                name: name.clone(),
                index: *index,
                destination_type: item.destination_type,
            })
        }
        _ => Err(RouteTargetError::Ambiguous {
            query: query.into(),
            matches: matches.iter().map(|(i, _, n)| format!("{n} (#{i})")).collect(),
        }),
    }
}

/// Normalizes a file extension per XerahS (`InstanceManager.NormalizeOverrideExtension`):
/// lowercase, trimmed, no leading dot, preserves inner dots (`"tar.gz"`), rejects empty input or
/// input containing path separators, wildcards, whitespace, or a trailing dot.
pub fn normalize_extension(raw: &str) -> Option<String> {
    let ext = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    if ext.is_empty()
        || ext.ends_with('.')
        || ext.contains(['/', '\\', '*', '?', ' ', '\t', '\r', '\n'])
        || ext.contains("..")
    {
        return None;
    }
    Some(ext)
}

/// The routes that use an instance ([`FileTypeRouteTable::uses_of_instance`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstanceUses {
    pub file_types: Vec<FileTypeRef>,
    /// The extensions with a route of their own, without the dot.
    pub extensions: Vec<String>,
}

impl InstanceUses {
    pub fn is_empty(&self) -> bool {
        self.file_types.is_empty() && self.extensions.is_empty()
    }
}

/// Whether a [`FileTypeRoute::target`] is the instance `id`.
fn targets_instance(target: &str, id: &str) -> bool {
    strip_prefix_ignore_ascii_case(target.trim(), INSTANCE_TARGET_PREFIX).is_some_and(|rest| rest.trim().eq_ignore_ascii_case(id))
}

/// Checks whether `target` can accept files with `extension` (matching XerahS `InstanceManager.CanTakeExtension`).
///
/// File uploaders accept any extension; Image uploaders accept image formats (plus video formats on Imgur);
/// Text uploaders accept [`TEXT_FILE_EXTENSIONS`]. Custom uploaders accept whatever categories their
/// `DestinationType` enables (`FileUploader` or unset accepts everything).
pub fn can_take_extension(target: &RouteTarget, extension: &str) -> Result<(), String> {
    let Some(ext) = normalize_extension(extension) else {
        return Err(format!("'{extension}' is not a valid file extension."));
    };
    let last = ext.rsplit('.').next().unwrap_or(&ext);

    let fits = match target {
        RouteTarget::BuiltIn(UploaderService::File(_)) => true,
        RouteTarget::BuiltIn(UploaderService::Image(id)) => {
            is_override_image_ext(last) || (id.eq_ignore_ascii_case("Imgur") && is_video_ext(last))
        }
        RouteTarget::BuiltIn(UploaderService::Text(_)) => is_override_text_ext(last),
        RouteTarget::CustomUploader { destination_type, .. } => {
            if destination_type.is_empty() || destination_type.contains(CustomUploaderDestinationType::FileUploader) {
                true
            } else {
                let img_ok = destination_type.contains(CustomUploaderDestinationType::ImageUploader) && is_override_image_ext(last);
                let txt_ok = destination_type.contains(CustomUploaderDestinationType::TextUploader) && is_override_text_ext(last);
                img_ok || txt_ok
            }
        }
        RouteTarget::Instance { uploader, .. } => match UploaderService::from_identifier(uploader) {
            Some(UploaderService::Image(id)) => {
                is_override_image_ext(last) || (id.eq_ignore_ascii_case("Imgur") && is_video_ext(last))
            }
            Some(UploaderService::Text(_)) => is_override_text_ext(last),
            _ => true,
        },
    };

    if fits {
        Ok(())
    } else {
        Err(tr(s::Route_Cannot_take_files).replace("{0}", &target.describe()).replace("{1}", &ext))
    }
}

pub fn is_override_image_ext(ext: &str) -> bool {
    let ext = ext.trim().trim_start_matches('.');
    IMAGE_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext))
        || EXTRA_IMAGE_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

pub fn is_override_text_ext(ext: &str) -> bool {
    let ext = ext.trim().trim_start_matches('.');
    TEXT_FILE_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

fn is_video_ext(ext: &str) -> bool {
    let ext = ext.trim().trim_start_matches('.');
    VIDEO_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)) || ext.eq_ignore_ascii_case("gifv")
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    url::strip_prefix_ignore_ascii_case(s, prefix)
}

fn base_file_name(file_name: &str) -> &str {
    file_name.trim().rsplit(['/', '\\']).next().unwrap_or("")
}

impl FileTypeRouteTable {
    /// Normalizes extensions, deduplicates (last entry wins), and sorts alphabetically by extension.
    pub fn normalize(&mut self) {
        let mut deduped: Vec<FileTypeRoute> = Vec::with_capacity(self.file_type_overrides.len());
        for route in self.file_type_overrides.drain(..) {
            let Some(ext) = normalize_extension(&route.extension) else { continue };
            let target = route.target.trim().to_string();
            if target.is_empty() {
                continue;
            }
            deduped.retain(|r| r.extension != ext);
            deduped.push(FileTypeRoute { extension: ext, target });
        }
        deduped.sort_by(|a, b| a.extension.cmp(&b.extension));
        self.file_type_overrides = deduped;
    }

    /// Sets or replaces the route for `extension` after validating compatibility with `target`.
    pub fn set(&mut self, extension: &str, target: &RouteTarget) -> Result<String, String> {
        let ext = normalize_extension(extension).ok_or_else(|| format!("'{extension}' is not a valid file extension."))?;
        can_take_extension(target, &ext)?;
        self.file_type_overrides.retain(|r| r.extension != ext);
        self.file_type_overrides.push(FileTypeRoute { extension: ext.clone(), target: target.canonical_target() });
        self.file_type_overrides.sort_by(|a, b| a.extension.cmp(&b.extension));
        Ok(ext)
    }

    /// Removes the route for `extension`. Returns `true` if a route existed and was removed.
    pub fn remove(&mut self, extension: &str) -> bool {
        let Some(ext) = normalize_extension(extension) else { return false };
        let before = self.file_type_overrides.len();
        self.file_type_overrides.retain(|r| r.extension != ext);
        self.file_type_overrides.len() != before
    }

    /// Returns the longest matching route for `file_name` (case-insensitive, stripping directory path).
    /// Bare names without a preceding stem (e.g. `"md"` or `".md"`) do not match `"md"`.
    pub fn find_route(&self, file_name: &str) -> Option<&FileTypeRoute> {
        let name = base_file_name(file_name).to_ascii_lowercase();
        if name.is_empty() {
            return None;
        }
        self.file_type_overrides
            .iter()
            .filter(|r| {
                !r.extension.is_empty()
                    && name.len() > r.extension.len() + 1
                    && name.as_bytes()[name.len() - r.extension.len() - 1] == b'.'
                    && name.ends_with(&r.extension)
            })
            .max_by_key(|r| r.extension.len())
    }

    /// Returns the extension (without leading dot) to keep when renaming `file_name` with a name pattern,
    /// preserving any matching multi-part route extension (such as `TAR.GZ`) in its original casing
    /// (matching XerahS `InstanceManager.GetExtensionToKeep`).
    pub fn extension_to_keep(&self, file_name: &str) -> String {
        let name = base_file_name(file_name);
        if name.is_empty() {
            return String::new();
        }
        let multi = self
            .file_type_overrides
            .iter()
            .filter(|r| {
                r.extension.contains('.')
                    && name.len() > r.extension.len() + 1
                    && name.as_bytes()[name.len() - r.extension.len() - 1] == b'.'
                    && name[name.len() - r.extension.len()..].eq_ignore_ascii_case(&r.extension)
            })
            .max_by_key(|r| r.extension.len());
        if let Some(r) = multi {
            return name[name.len() - r.extension.len()..].to_string();
        }
        // Also preserve multi-part extensions declared in `#8868` custom file types (e.g. `tar.gz`).
        let custom_multi = self
            .custom_file_types
            .iter()
            .flat_map(|c| c.extensions.iter())
            .filter(|ext| {
                ext.contains('.')
                    && name.len() > ext.len() + 1
                    && name.as_bytes()[name.len() - ext.len() - 1] == b'.'
                    && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
            })
            .max_by_key(|ext| ext.len());
        if let Some(ext) = custom_multi {
            name[name.len() - ext.len()..].to_string()
        } else {
            file_name_extension(name)
        }
    }

    // ---- ShareX#8868 / R008 instance, custom file type, and route operations ----

    pub fn instance_by_id(&self, id: &str) -> Option<&DestinationInstance> {
        self.instances.iter().find(|i| i.id.eq_ignore_ascii_case(id))
    }

    pub fn find_instance(&self, query: &str) -> Option<&DestinationInstance> {
        self.instances
            .iter()
            .find(|i| i.id.eq_ignore_ascii_case(query) || i.name.eq_ignore_ascii_case(query))
            .or_else(|| {
                (query.len() >= 6).then(|| {
                    let q = query.to_ascii_lowercase();
                    let matches: Vec<&DestinationInstance> =
                        self.instances.iter().filter(|i| i.id.to_ascii_lowercase().starts_with(&q)).collect();
                    (matches.len() == 1).then_some(matches[0])
                })?
            })
    }

    /// Adds a new named destination instance (ShareX#8868 §1). Enforces unique name and valid `accepts`.
    pub fn add_instance(
        &mut self,
        name: &str,
        uploader: &str,
        settings: Value,
        accepts: Option<Vec<PremadeFileType>>,
    ) -> Result<DestinationInstance, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(tr(s::Route_Name_empty).into());
        }
        if self.instances.iter().any(|i| i.name.eq_ignore_ascii_case(name)) {
            return Err(tr(s::Route_Instance_exists).replace("{0}", name));
        }
        let accepts = match accepts {
            Some(req) => instances::validate_accepts(uploader, &settings, &req)?,
            None => instances::max_accepts_for_uploader(uploader, &settings),
        };
        let inst = DestinationInstance {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
            uploader: uploader.to_string(),
            settings,
            accepts,
            secret_ref: None,
        };
        self.instances.push(inst.clone());
        Ok(inst)
    }

    /// Adds an instance that starts from the current settings of `uploader` in `config`, moving every credential into
    /// `secrets` first (R008 §3.9). With no store, an instance whose settings hold credentials is refused rather than
    /// written to `FileTypeRoutes.json` with the keys inline.
    pub fn add_instance_from_config(
        &mut self,
        name: &str,
        uploader: &str,
        config: &UploadersConfig,
        accepts: Option<Vec<PremadeFileType>>,
        secrets: Option<&dyn SecretStore>,
    ) -> Result<DestinationInstance, String> {
        let (settings, extra) = crate::instance_secrets::snapshot_with_secrets_from_config(uploader, config);
        let had_secrets = !extra.is_empty() || crate::instance_secrets::has_inline_secrets(&settings);
        let Some(store) = secrets else {
            if had_secrets {
                return Err(tr(s::DestinationInstance_Store_unavailable).replace("{0}", name));
            }
            return self.add_instance(name, uploader, settings, accepts);
        };
        let mut sealed = settings;
        let mut inst = self.add_instance(name, uploader, std::mem::take(&mut sealed), accepts)?;
        if let Err(e) = crate::instance_secrets::seal_instance(store, &mut inst, Some(&extra)) {
            self.instances.retain(|i| i.id != inst.id);
            return Err(tr(s::DestinationInstance_Account_not_stored).replace("{0}", name).replace("{1}", &e.to_string()));
        }
        if let Some(slot) = self.instances.iter_mut().find(|i| i.id == inst.id) {
            *slot = inst.clone();
        }
        Ok(inst)
    }

    /// Moves credentials found inline in any instance (written by an earlier build) into `secrets`. Returns how many
    /// instances were sealed. Instances that already have a `secret_ref` and no inline credentials are left alone.
    pub fn seal_inline_secrets(&mut self, secrets: &dyn SecretStore) -> Result<usize, String> {
        let mut sealed = 0;
        for inst in &mut self.instances {
            if !crate::instance_secrets::has_inline_secrets(&inst.settings) {
                continue;
            }
            crate::instance_secrets::seal_instance(secrets, inst, None).map_err(|e| tr(s::DestinationInstance_Account_not_stored).replace("{0}", &inst.name).replace("{1}", &e.to_string()))?;
            sealed += 1;
        }
        Ok(sealed)
    }

    /// Deep-clones an instance with a new UUID and optional secret copy in `secret_store` (R008 §3.1).
    pub fn duplicate_instance(
        &mut self,
        source_query: &str,
        new_name: Option<&str>,
        secret_store: Option<&dyn SecretStore>,
    ) -> Result<DestinationInstance, String> {
        let src = self
            .find_instance(source_query)
            .cloned()
            .ok_or_else(|| tr(s::Route_Instance_not_found).replace("{0}", source_query))?;
        let name = match new_name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(explicit) => {
                if self.instances.iter().any(|i| i.name.eq_ignore_ascii_case(explicit)) {
                    return Err(tr(s::Route_Instance_exists).replace("{0}", &explicit));
                }
                explicit.to_string()
            }
            None => instances::unique_instance_name(&self.instances, &src.name),
        };
        let new_id = uuid::Uuid::new_v4().to_string();
        let new_secret_ref = instances::clone_instance_secret(secret_store, src.secret_ref.as_deref(), &src.uploader, &new_id)
            .map_err(|e| e.to_string())?;
        if src.secret_ref.is_some() && new_secret_ref.is_none() {
            return Err(tr(s::Route_Credentials_not_copied).replace("{0}", &src.name));
        }
        let copy = DestinationInstance {
            id: new_id,
            name,
            uploader: src.uploader,
            settings: src.settings,
            accepts: src.accepts,
            secret_ref: new_secret_ref,
        };
        self.instances.push(copy.clone());
        Ok(copy)
    }

    /// Renames an instance without changing its stable UUID.
    pub fn rename_instance(&mut self, query: &str, new_name: &str) -> Result<(), String> {
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return Err(tr(s::Route_Name_empty).into());
        }
        let id = self
            .find_instance(query)
            .map(|i| i.id.clone())
            .ok_or_else(|| tr(s::Route_Instance_not_found).replace("{0}", query))?;
        if self.instances.iter().any(|i| i.id != id && i.name.eq_ignore_ascii_case(new_name)) {
            return Err(tr(s::Route_Instance_exists).replace("{0}", new_name));
        }
        if let Some(inst) = self.instances.iter_mut().find(|i| i.id == id) {
            inst.name = new_name.to_string();
        }
        Ok(())
    }

    /// Narrows an instance's accepted premade file types (never allows widening past the uploader's maximum).
    pub fn set_instance_accepts(&mut self, query: &str, accepts: Vec<PremadeFileType>) -> Result<(), String> {
        let id = self
            .find_instance(query)
            .map(|i| i.id.clone())
            .ok_or_else(|| tr(s::Route_Instance_not_found).replace("{0}", query))?;
        let (uploader, settings) = {
            let inst = self.instance_by_id(&id).unwrap();
            (inst.uploader.clone(), inst.settings.clone())
        };
        let validated = instances::validate_accepts(&uploader, &settings, &accepts)?;
        if let Some(inst) = self.instances.iter_mut().find(|i| i.id == id) {
            inst.accepts = validated;
        }
        Ok(())
    }

    /// The file types and the extensions whose routes use the instance `id`.
    pub fn uses_of_instance(&self, id: &str) -> InstanceUses {
        InstanceUses {
            file_types: self.routes.iter().filter(|r| r.instance_id == id).map(|r| r.file_type.clone()).collect(),
            extensions: self.file_type_overrides.iter().filter(|r| targets_instance(&r.target, id)).map(|r| r.extension.clone()).collect(),
        }
    }

    /// Whether `instance` can take over every route in `uses`.
    pub fn can_replace_in(&self, instance: &DestinationInstance, uses: &InstanceUses) -> Result<(), String> {
        for ft in &uses.file_types {
            instances::instance_compatible_with(instance, ft, &self.custom_file_types)?;
        }
        let target = RouteTarget::Instance { id: instance.id.clone(), name: instance.name.clone(), uploader: instance.uploader.clone() };
        uses.extensions.iter().try_for_each(|extension| can_take_extension(&target, extension))
    }

    /// Removes an instance, optionally replacing all routes pointing to it and deleting its stored secret (R008 §3.1).
    /// Refuses removal if any route uses it without a compatible replacement (especially `OtherFiles`).
    pub fn remove_instance(
        &mut self,
        query: &str,
        replacement_query: Option<&str>,
        secret_store: Option<&dyn SecretStore>,
    ) -> Result<(), String> {
        let inst = self
            .find_instance(query)
            .cloned()
            .ok_or_else(|| tr(s::Route_Instance_not_found).replace("{0}", query))?;
        let uses = self.uses_of_instance(&inst.id);

        if !uses.is_empty() {
            let rep_q = replacement_query.ok_or_else(|| {
                let mut names: Vec<String> = uses.file_types.iter().map(|ft| self.file_type_name(ft)).collect();
                names.extend(uses.extensions.iter().map(|extension| format!(".{extension}")));
                tr(s::Route_Instance_in_use).replace("{0}", &inst.name).replace("{1}", &names.join(", "))
            })?;
            let replacement = self
                .find_instance(rep_q)
                .cloned()
                .ok_or_else(|| tr(s::Route_Instance_not_found).replace("{0}", rep_q))?;
            if replacement.id == inst.id {
                return Err(tr(s::Route_Replacement_same).into());
            }
            self.can_replace_in(&replacement, &uses)?;
            for r in &mut self.routes {
                if r.instance_id == inst.id {
                    r.instance_id = replacement.id.clone();
                }
            }
            for r in &mut self.file_type_overrides {
                if targets_instance(&r.target, &inst.id) {
                    r.target = format!("{INSTANCE_TARGET_PREFIX}{}", replacement.id);
                }
            }
        }

        if let (Some(store), Some(key)) = (secret_store, inst.secret_ref.as_deref()) {
            store.delete(key).map_err(|e| e.to_string())?;
        }
        self.instances.retain(|i| i.id != inst.id);
        Ok(())
    }

    /// Creates a user-defined custom file type (e.g. `"PNG" = ["png"]`, `"JPG" = ["jpg", "jpeg"]`).
    /// Enforces R008 §3.2: an extension may appear in at most one custom file type.
    pub fn add_custom_file_type(&mut self, name: &str, extensions: &[&str]) -> Result<CustomFileType, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(tr(s::Route_Name_empty).into());
        }
        if PremadeFileType::parse(name).is_some() {
            return Err(format!("'{name}' is reserved for a premade file type."));
        }
        if self.custom_file_types.iter().any(|c| c.name.eq_ignore_ascii_case(name)) {
            return Err(tr(s::Route_Type_exists).replace("{0}", name));
        }
        let mut norm_exts = Vec::new();
        for raw in extensions {
            let ext = normalize_extension(raw).ok_or_else(|| format!("'{raw}' is not a valid extension."))?;
            if let Some(existing) = self.custom_file_types.iter().find(|c| c.extensions.iter().any(|e| e == &ext)) {
                return Err(tr(s::Route_Extension_claimed).replace("{0}", &ext).replace("{1}", &existing.name));
            }
            if !norm_exts.contains(&ext) {
                norm_exts.push(ext);
            }
        }
        if norm_exts.is_empty() {
            return Err(tr(s::Route_Extension_needed).into());
        }
        let ct = CustomFileType { id: uuid::Uuid::new_v4().to_string(), name: name.to_string(), extensions: norm_exts };
        self.custom_file_types.push(ct.clone());
        Ok(ct)
    }

    /// Resolves a file type reference from a premade name or custom file type ID/name.
    pub fn resolve_file_type(&self, query: &str) -> Option<FileTypeRef> {
        if let Some(ft) = FileTypeRef::from_key(query) {
            return Some(ft);
        }
        if let Some(p) = PremadeFileType::parse(query) {
            return Some(FileTypeRef::Premade(p));
        }
        self.custom_file_types
            .iter()
            .find(|c| c.id.eq_ignore_ascii_case(query) || c.name.eq_ignore_ascii_case(query))
            .map(|c| FileTypeRef::Custom(c.id.clone()))
    }

    /// Sets or replaces a `#8868` destination route after checking instance compatibility.
    /// Keeps `OtherFiles` sorted last.
    pub fn set_destination_route(&mut self, file_type: FileTypeRef, instance_query: &str) -> Result<(), String> {
        let inst = self
            .find_instance(instance_query)
            .cloned()
            .ok_or_else(|| tr(s::Route_Instance_not_found).replace("{0}", instance_query))?;
        instances::instance_compatible_with(&inst, &file_type, &self.custom_file_types)?;
        self.routes.retain(|r| r.file_type != file_type);
        self.routes.push(DestinationRoute { file_type, instance_id: inst.id });
        // Custom types first, then premade types in canonical order, with OtherFiles always last.
        self.routes.sort_by_key(|r| match &r.file_type {
            FileTypeRef::Custom(id) => (0u8, 0u8, id.clone()),
            FileTypeRef::Premade(PremadeFileType::OtherFiles) => (2u8, 0u8, String::new()),
            FileTypeRef::Premade(p) => (1u8, *p as u8, String::new()),
        });
        Ok(())
    }

    /// Removes a `#8868` destination route. Refuses removing `OtherFiles` (R008 §3.2).
    pub fn remove_destination_route(&mut self, file_type: &FileTypeRef) -> Result<bool, String> {
        if *file_type == FileTypeRef::Premade(PremadeFileType::OtherFiles) {
            return Err(tr(s::Route_Catch_all_fixed).into());
        }
        let before = self.routes.len();
        self.routes.retain(|r| &r.file_type != file_type);
        Ok(self.routes.len() != before)
    }

    /// Lists all configured instances compatible with `file_type` (for menus and pickers, #8868 §4).
    pub fn compatible_instances_for(&self, file_type: &FileTypeRef) -> Vec<&DestinationInstance> {
        self.instances
            .iter()
            .filter(|i| instances::instance_compatible_with(i, file_type, &self.custom_file_types).is_ok())
            .collect()
    }

    /// Human-readable label for a [`FileTypeRef`].
    pub fn file_type_name(&self, ft: &FileTypeRef) -> String {
        match ft {
            FileTypeRef::Premade(p) => p.display_name().to_string(),
            FileTypeRef::Custom(id) => self
                .custom_file_types
                .iter()
                .find(|c| c.id == *id)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| id.clone()),
        }
    }

    /// Finds the custom file type matching `file_name` by longest matching extension (case-insensitive).
    pub fn match_custom_file_type(&self, file_name: &str) -> Option<(&CustomFileType, String)> {
        let name = base_file_name(file_name).to_ascii_lowercase();
        if name.is_empty() {
            return None;
        }
        let mut best: Option<(&CustomFileType, String)> = None;
        for ct in &self.custom_file_types {
            for ext in &ct.extensions {
                if !ext.is_empty()
                    && name.len() > ext.len() + 1
                    && name.as_bytes()[name.len() - ext.len() - 1] == b'.'
                    && name.ends_with(ext)
                    && best.as_ref().is_none_or(|(_, b)| ext.len() > b.len())
                {
                    best = Some((ct, ext.clone()));
                }
            }
        }
        best
    }
}

/// Why a particular uploader was selected for an upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteSource {
    /// Explicitly picked for this one upload (`--uploader` / `--instance` or per-upload picker); beats everything.
    ExplicitOverride,
    /// Matched a per-task or per-hotkey route override (ShareX#8868 §6, R008 §3.4).
    TaskOverride { file_type: String },
    /// Matched an entry in `FileTypeRouteTable.file_type_overrides`; beats category destinations and legacy filters.
    FileTypeRoute { extension: String },
    /// Matched a `#8868` destination route (custom file type, premade file type, or `Other files`).
    DestinationRoute { file_type: String },
    /// Matched a legacy `TaskSettingsUpload.UploaderFilters` rule.
    LegacyUploaderFilter { uploader: String },
    /// Fell through to the default destination for `DataKind`.
    CategoryDefault(DataKind),
}

/// Resolved destination and human-readable explanation of which rule matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteResolution {
    pub target: RouteTarget,
    pub source: RouteSource,
    pub rule_description: String,
    /// Display name of the matched route / file type (recorded in History tags per R008 §3.8).
    pub route_name: Option<String>,
    /// Stable instance ID if routed to a [`DestinationInstance`].
    pub instance_id: Option<String>,
}

impl RouteResolution {
    /// Key-value tags to store on `sharex_history::HistoryItem.tags` (R008 §3.8), preserving the route and
    /// instance snapshot at upload time without altering `History.db` schema.
    pub fn history_tags(&self) -> Vec<(String, String)> {
        let mut tags = Vec::new();
        if let Some(route_name) = &self.route_name {
            tags.push(("RouteFileType".into(), route_name.clone()));
        }
        if let Some(inst_id) = &self.instance_id {
            tags.push(("RouteInstanceId".into(), inst_id.clone()));
            tags.push(("RouteInstanceName".into(), self.target.display_name()));
            if let RouteTarget::Instance { uploader, .. } = &self.target {
                tags.push(("RouteInstanceUploader".into(), uploader.clone()));
            }
        }
        let source_label = match &self.source {
            RouteSource::ExplicitOverride => "picker",
            RouteSource::TaskOverride { .. } => "task_override",
            RouteSource::FileTypeRoute { .. } | RouteSource::DestinationRoute { .. } => "default",
            RouteSource::LegacyUploaderFilter { .. } => "legacy_filter",
            RouteSource::CategoryDefault(_) => "category_default",
        };
        tags.push(("RouteSource".into(), source_label.into()));
        tags
    }
}

/// Outcome of resolving an upload route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteOutcome {
    Resolved(RouteResolution),
    /// A configured file-extension route matched, but its target uploader is missing or removed.
    /// Per R008 §3.3, the upload must stop with an error instead of silently redirecting.
    BrokenRoute {
        extension: String,
        missing_target: String,
    },
}

impl RouteOutcome {
    pub fn host_name(&self) -> String {
        match self {
            Self::Resolved(r) => r.target.display_name(),
            Self::BrokenRoute { missing_target, .. } => missing_target.clone(),
        }
    }
}

/// The single shared upload route resolver (R008 §3.3).
///
/// Precedence:
/// 1. `explicit_override` (picked for this single upload)
/// 2. Per-task/hotkey `route_overrides` (when provided via [`resolve_upload_route_for_task`])
/// 3. Direct `file_type_overrides` (XerahS single-extension overrides, longest extension wins)
/// 4. `#8868` `routes` table (custom file type -> premade file type -> `Other files`)
/// 5. Legacy `UploaderFilters` -> category default (`destinations`)
pub fn resolve_upload_route(
    config: &UploadersConfig,
    destinations: &Destinations,
    routes: &FileTypeRouteTable,
    filters: &[UploaderFilter],
    explicit_override: Option<&RouteTarget>,
    kind: DataKind,
    file_name: &str,
) -> RouteOutcome {
    resolve_upload_route_for_task(config, destinations, routes, &[], filters, explicit_override, kind, file_name)
}

/// Same as [`resolve_upload_route`], also applying per-task / per-hotkey `task_overrides` (ShareX#8868 §6, R008 §3.4).
#[allow(clippy::too_many_arguments)]
pub fn resolve_upload_route_for_task(
    config: &UploadersConfig,
    destinations: &Destinations,
    routes: &FileTypeRouteTable,
    task_overrides: &[TaskRouteOverride],
    filters: &[UploaderFilter],
    explicit_override: Option<&RouteTarget>,
    kind: DataKind,
    file_name: &str,
) -> RouteOutcome {
    if let Some(target) = explicit_override {
        let instance_id = match target {
            RouteTarget::Instance { id, .. } => Some(id.clone()),
            _ => None,
        };
        return RouteOutcome::Resolved(RouteResolution {
            target: target.clone(),
            source: RouteSource::ExplicitOverride,
            rule_description: "Explicit destination chosen for this upload.".into(),
            route_name: None,
            instance_id,
        });
    }

    // Determine matching custom file type and premade file type for `file_name` (used by both task overrides and default routes).
    let matched_custom = routes.match_custom_file_type(file_name);
    let raw_ext = routes.extension_to_keep(file_name);
    let matched_premade = if raw_ext.is_empty() {
        PremadeFileType::OtherFiles
    } else {
        PremadeFileType::from_extension(&raw_ext)
    };

    // 2. Per-task / hotkey route overrides (custom type -> premade type -> OtherFiles; None = "Use default").
    if !task_overrides.is_empty() {
        let find_task_override = |ft: &FileTypeRef| -> Option<&str> {
            let key = ft.to_key();
            task_overrides
                .iter()
                .find(|o| o.file_type.eq_ignore_ascii_case(&key))
                .and_then(|o| o.instance_id.as_deref())
                .filter(|id| !id.is_empty())
        };
        let candidate = matched_custom
            .as_ref()
            .and_then(|(ct, _)| {
                let ft = FileTypeRef::Custom(ct.id.clone());
                find_task_override(&ft).map(|id| (ft, ct.name.clone(), id))
            })
            .or_else(|| {
                let ft = FileTypeRef::Premade(matched_premade);
                find_task_override(&ft).map(|id| (ft, matched_premade.display_name().to_string(), id))
            })
            .or_else(|| {
                let ft = FileTypeRef::Premade(PremadeFileType::OtherFiles);
                find_task_override(&ft).map(|id| (ft, PremadeFileType::OtherFiles.display_name().to_string(), id))
            });
        if let Some((_ft, ft_name, inst_id)) = candidate {
            return resolve_instance_id(routes, inst_id, &ft_name, RouteSource::TaskOverride { file_type: ft_name.clone() }, format!("Task/hotkey override for '{ft_name}'."));
        }
    }

    // 3. Direct XerahS single-extension overrides (`file_type_overrides`).
    if let Some(route) = routes.find_route(file_name) {
        return match RouteTarget::resolve_with_table(&route.target, config, routes) {
            Ok(target) => {
                let instance_id = match &target {
                    RouteTarget::Instance { id, .. } => Some(id.clone()),
                    _ => None,
                };
                RouteOutcome::Resolved(RouteResolution {
                    target,
                    source: RouteSource::FileTypeRoute { extension: route.extension.clone() },
                    rule_description: format!(
                        "File type route for .{} (applies to image, text and file uploads alike).",
                        route.extension
                    ),
                    route_name: Some(format!(".{}", route.extension)),
                    instance_id,
                })
            }
            Err(_) => RouteOutcome::BrokenRoute {
                extension: route.extension.clone(),
                missing_target: route.target.clone(),
            },
        };
    }

    // 4. ShareX#8868 / R008 default routes table (custom file type -> premade file type -> OtherFiles).
    if !routes.routes.is_empty() {
        let find_route_inst = |ft: &FileTypeRef| -> Option<&str> {
            routes.routes.iter().find(|r| &r.file_type == ft).map(|r| r.instance_id.as_str())
        };
        if let Some((ct, matched_ext)) = &matched_custom
            && let Some(inst_id) = find_route_inst(&FileTypeRef::Custom(ct.id.clone()))
        {
            return resolve_instance_id(
                routes,
                inst_id,
                &ct.name,
                RouteSource::DestinationRoute { file_type: ct.name.clone() },
                format!("Custom file type '{}' matched .{matched_ext}.", ct.name),
            );
        }
        if matched_premade != PremadeFileType::OtherFiles
            && let Some(inst_id) = find_route_inst(&FileTypeRef::Premade(matched_premade))
        {
            let name = matched_premade.display_name().to_string();
            return resolve_instance_id(
                routes,
                inst_id,
                &name,
                RouteSource::DestinationRoute { file_type: name.clone() },
                format!("Premade file type '{name}' matched .{raw_ext}."),
            );
        }
        if let Some(inst_id) = find_route_inst(&FileTypeRef::Premade(PremadeFileType::OtherFiles)) {
            let name = PremadeFileType::OtherFiles.display_name().to_string();
            return resolve_instance_id(
                routes,
                inst_id,
                &name,
                RouteSource::DestinationRoute { file_type: name.clone() },
                "Catch-all 'Other files' route.".into(),
            );
        }
    }

    // 5. Legacy `UploaderFilters` -> Category default (unmigrated ShareX 18 behavior).
    if let Some(svc) = crate::match_filter(filters, file_name) {
        let ext = file_name_extension(file_name);
        return RouteOutcome::Resolved(RouteResolution {
            target: RouteTarget::BuiltIn(svc),
            source: RouteSource::LegacyUploaderFilter { uploader: svc.identifier().into() },
            rule_description: format!("Legacy uploader filter matched .{ext}."),
            route_name: Some(format!(".{ext}")),
            instance_id: None,
        });
    }

    let kind_label = match kind {
        DataKind::Image => "Image",
        DataKind::Text => "Text",
        DataKind::File => "File",
    };
    let default_service = match default_service_for_kind(destinations, kind) {
        Ok(service) => service,
        Err(name) => return RouteOutcome::BrokenRoute { extension: kind_label.into(), missing_target: name.into() },
    };
    let ext = file_name_extension(file_name);
    let no_route_note = if ext.is_empty() {
        "No route for files without an extension.".to_string()
    } else {
        format!("No file type route for .{ext}.")
    };
    RouteOutcome::Resolved(RouteResolution {
        target: RouteTarget::BuiltIn(default_service),
        source: RouteSource::CategoryDefault(kind),
        rule_description: format!("{kind_label} upload; default {kind_label} uploader. {no_route_note}"),
        route_name: Some(kind_label.into()),
        instance_id: None,
    })
}

fn resolve_instance_id(
    table: &FileTypeRouteTable,
    instance_id: &str,
    route_label: &str,
    source: RouteSource,
    rule_description: String,
) -> RouteOutcome {
    match table.instance_by_id(instance_id) {
        Some(inst) => RouteOutcome::Resolved(RouteResolution {
            target: RouteTarget::Instance {
                id: inst.id.clone(),
                name: inst.name.clone(),
                uploader: inst.uploader.clone(),
            },
            source,
            rule_description,
            route_name: Some(route_label.to_string()),
            instance_id: Some(inst.id.clone()),
        }),
        None => RouteOutcome::BrokenRoute {
            extension: route_label.to_string(),
            missing_target: format!("{INSTANCE_TARGET_PREFIX}{instance_id}"),
        },
    }
}

/// The destination of the task's settings for `kind`, or the name of one this port does not have (a service that shut
/// down, from the C# ShareX's settings): its files must not go to another host.
fn default_service_for_kind(destinations: &Destinations, kind: DataKind) -> Result<UploaderService, &str> {
    let name = match kind {
        DataKind::Image if destinations.image != "FileUploader" => &destinations.image,
        DataKind::Image => &destinations.image_file,
        DataKind::Text if destinations.text != "FileUploader" => &destinations.text,
        DataKind::Text => &destinations.text_file,
        DataKind::File => &destinations.file,
    };
    UploaderService::from_identifier(name).ok_or(name.as_str())
}

/// Uploads `data` directly to a resolved [`RouteTarget`]. Instances upload without stored credentials; see
/// [`upload_resolved_with_secrets`].
pub fn upload_resolved(
    job: &Job,
    config: &UploadersConfig,
    routes: &FileTypeRouteTable,
    target: &RouteTarget,
    data: UploadData,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    upload_resolved_with_secrets(job, config, routes, None, target, data, file_name, interaction)
}

/// [`upload_resolved`], hydrating an instance's credentials from `secrets` in memory only (R008 §3.9).
#[allow(clippy::too_many_arguments)]
pub fn upload_resolved_with_secrets(
    job: &Job,
    config: &UploadersConfig,
    routes: &FileTypeRouteTable,
    secrets: Option<&dyn SecretStore>,
    target: &RouteTarget,
    data: UploadData,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    match target {
        RouteTarget::BuiltIn(svc) => crate::upload_to_service(job, config, *svc, data, file_name, interaction),
        RouteTarget::CustomUploader { index, destination_type, .. } => {
            upload_custom_index(job, config, *index, *destination_type, data, file_name, interaction)
        }
        RouteTarget::Instance { id, name, uploader } => {
            let Some(inst) = routes.instance_by_id(id) else {
                return UploadResult::error(tr(s::Route_Instance_removed).replace("{0}", name));
            };
            let (instance_cfg, custom_idx) = match crate::instance_secrets::try_apply_instance_to_config_with_secrets(config, inst, secrets) {
                Ok(applied) => applied,
                // The pre-flight read the credentials a moment ago; if they cannot be read now, send nothing.
                Err(e) => return UploadResult::error(tr(s::LegacySecrets_Nothing_sent).replace("{0}", &e)),
            };
            // `try_apply_instance_to_config_with_secrets` refused a credential still encrypted by legacy ShareX, so
            // nothing below (not even a token refresh) sends one.
            let mut instance_cfg = instance_cfg;
            let mut refresh_warning = None;
            if let Some(store) = secrets {
                match crate::instance_oauth::refresh_before_upload(job, store, inst, &mut instance_cfg) {
                    Ok(report) => refresh_warning = report.warning,
                    Err(e) => log::warn!("{e}"),
                }
            }
            if let Some(idx) = custom_idx {
                let dest_type = instance_cfg
                    .custom_uploaders_list
                    .get(idx)
                    .map(|c| c.destination_type)
                    .unwrap_or(CustomUploaderDestinationType::FileUploader);
                return upload_custom_index(job, &instance_cfg, idx, dest_type, data, file_name, interaction);
            }
            if let Some(svc) = UploaderService::from_identifier(uploader) {
                let mut result = crate::upload_to_service(job, &instance_cfg, svc, data, file_name, interaction);
                // A sealed instance's account is its own: its token lives in the secret store, where
                // `refresh_before_upload` stored it, so nothing goes back to the built-in account (D267). An unsealed
                // instance usually uploads with the built-in account's token, which goes back as for a built-in
                // upload (#1799); the caller's compare-and-swap stores it only while the built-in account still holds
                // the token the upload started from, so an unsealed instance's own token never reaches the file.
                // One the upload refreshed itself is stored there now.
                if inst.secret_ref.is_some()
                    && let Some(refreshed) = result.refreshed_oauth.take()
                    && let Some(store) = secrets
                    && let Err(e) = crate::instance_oauth::store_refreshed(store, inst, &refreshed)
                {
                    log::warn!("{e}");
                }
                if let Some(w) = refresh_warning {
                    // A successful upload must stay a success (the CLI treats any error text as a failure and would
                    // lose the URL), so the warning is only shown with an upload that failed anyway.
                    if result.is_error() {
                        result.errors.push(w);
                    } else {
                        log::warn!("{w}");
                    }
                }
                result
            } else {
                UploadResult::error(tr(s::Upload_Not_available).replace("{0}", uploader))
            }
        }
    }
}

fn upload_custom_index(
    job: &Job,
    config: &UploadersConfig,
    index: usize,
    destination_type: CustomUploaderDestinationType,
    data: UploadData,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    // An uploader that takes images and text sends an image as an image, as `category_label` and `can_take_extension`
    // route it, and anything else as text.
    let is_image = std::path::Path::new(file_name).extension().and_then(|e| e.to_str()).is_some_and(is_override_image_ext);
    // A body without a place for a file takes the text itself.
    let takes_file = config
        .custom_uploaders_list
        .get(index)
        .is_none_or(|u| matches!(u.body, crate::custom::CustomUploaderBody::MultipartFormData | crate::custom::CustomUploaderBody::Binary));
    let takes_text = destination_type.is_empty() || destination_type.contains(CustomUploaderDestinationType::TextUploader);
    let kind = if !takes_file && takes_text && sharex_core::files::is_text_file(std::path::Path::new(file_name)) {
        CustomUploaderDestinationType::TextUploader
    } else if destination_type.contains(CustomUploaderDestinationType::FileUploader) || destination_type.is_empty() {
        CustomUploaderDestinationType::FileUploader
    } else if destination_type.contains(CustomUploaderDestinationType::ImageUploader) && is_image {
        CustomUploaderDestinationType::ImageUploader
    } else if destination_type.contains(CustomUploaderDestinationType::TextUploader) {
        CustomUploaderDestinationType::TextUploader
    } else {
        CustomUploaderDestinationType::ImageUploader
    };
    let text_input = if kind == CustomUploaderDestinationType::TextUploader {
        match data.text_lossy() {
            Ok(text) => text,
            Err(e) => return UploadResult::error(e.to_string()),
        }
    } else {
        String::new()
    };
    crate::services::custom(job, config, kind, index as i32, Some(data), file_name, &text_input, interaction)
}

/// Uploads `data` using the unified route resolver (`resolve_upload_route`).
/// Never silently redirects when a configured extension route points to a missing uploader (R008 §3.3).
#[allow(clippy::too_many_arguments)]
pub fn upload_with_routes(
    job: &Job,
    config: &UploadersConfig,
    destinations: &Destinations,
    routes: &FileTypeRouteTable,
    filters: &[UploaderFilter],
    explicit_override: Option<&RouteTarget>,
    kind: DataKind,
    data: UploadData,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    upload_with_routes_for_task(job, config, destinations, routes, &[], filters, explicit_override, kind, data, file_name, interaction)
}

/// Same as [`upload_with_routes`], also applying per-task/hotkey `task_overrides` (ShareX#8868 §6).
#[allow(clippy::too_many_arguments)]
pub fn upload_with_routes_for_task(
    job: &Job,
    config: &UploadersConfig,
    destinations: &Destinations,
    routes: &FileTypeRouteTable,
    task_overrides: &[TaskRouteOverride],
    filters: &[UploaderFilter],
    explicit_override: Option<&RouteTarget>,
    kind: DataKind,
    data: UploadData,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    upload_with_routes_for_task_with_secrets(
        job, config, destinations, routes, None, task_overrides, filters, explicit_override, kind, data, file_name, interaction,
    )
}

/// The file type a name belongs to for compatibility: its custom type, else its premade type.
fn file_type_for_name(routes: &FileTypeRouteTable, file_name: &str) -> FileTypeRef {
    if let Some((ct, _)) = routes.match_custom_file_type(file_name) {
        return FileTypeRef::Custom(ct.id.clone());
    }
    let ext = file_name_extension(file_name);
    FileTypeRef::Premade(PremadeFileType::from_extension(&ext))
}

/// The full upload path: resolve the route, check that the target can take the upload before any bytes are sent
/// (R008 §3.3: no dead end, never a silent redirect), and upload with the instance's own credentials from `secrets`.
///
/// When the routed instance is missing or invalid the upload stops, the error names the route and the instance, and
/// `interaction.pick_instance` may choose a compatible, valid instance for this one upload (the route is not changed).
#[allow(clippy::too_many_arguments)]
pub fn upload_with_routes_for_task_with_secrets(
    job: &Job,
    config: &UploadersConfig,
    destinations: &Destinations,
    routes: &FileTypeRouteTable,
    secrets: Option<&dyn SecretStore>,
    task_overrides: &[TaskRouteOverride],
    filters: &[UploaderFilter],
    explicit_override: Option<&RouteTarget>,
    kind: DataKind,
    data: UploadData,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    upload_routed_for_task_with_secrets(
        job, config, destinations, routes, secrets, task_overrides, filters, explicit_override, kind, data, file_name, interaction,
    )
    .result
}

/// An upload result together with the destination that actually received (or was tried for) the file.
#[derive(Clone, Debug)]
pub struct RoutedUpload {
    pub result: UploadResult,
    /// The route the upload was sent through. After a per-upload picker swap it describes the chosen instance
    /// (`source` is [`RouteSource::ExplicitOverride`], tagged `picker` in History). `None` when nothing was sent
    /// because the route was broken or the destination was refused, so callers keep the originally routed host.
    pub resolution: Option<RouteResolution>,
}

/// [`upload_with_routes_for_task_with_secrets`], also reporting the final destination for the History snapshot.
#[allow(clippy::too_many_arguments)]
pub fn upload_routed_for_task_with_secrets(
    job: &Job,
    config: &UploadersConfig,
    destinations: &Destinations,
    routes: &FileTypeRouteTable,
    secrets: Option<&dyn SecretStore>,
    task_overrides: &[TaskRouteOverride],
    filters: &[UploaderFilter],
    explicit_override: Option<&RouteTarget>,
    kind: DataKind,
    data: UploadData,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
) -> RoutedUpload {
    let refused = |message: String| RoutedUpload { result: UploadResult::error(message), resolution: None };
    let res = match resolve_upload_route_for_task(config, destinations, routes, task_overrides, filters, explicit_override, kind, file_name) {
        RouteOutcome::BrokenRoute { extension, missing_target } => {
            return refused(tr(s::Route_Broken).replace("{0}", &extension).replace("{1}", &missing_target));
        }
        RouteOutcome::Resolved(res) => res,
    };

    // FTP and Shared folder pick their account by the data type (`FTPSelectedImage`, `FTPSelectedText`,
    // `FTPSelectedFile`).
    let kind_config = crate::remote::config_for_kind(config, kind);
    let mut target = res.target.clone();
    let mut final_res = res.clone();
    if let Err(reason) = crate::instance_validate::validate_target_config(&kind_config, routes, secrets, &target) {
        // A destination picked for this one upload is the user's choice: report it, never swap it.
        let picked = if matches!(res.source, RouteSource::ExplicitOverride) {
            None
        } else {
            offer_picker(&kind_config, routes, secrets, &res, file_name, &reason, interaction)
        };
        match picked {
            Some(chosen) => {
                final_res = RouteResolution {
                    instance_id: match &chosen {
                        RouteTarget::Instance { id, .. } => Some(id.clone()),
                        _ => None,
                    },
                    target: chosen.clone(),
                    source: RouteSource::ExplicitOverride,
                    rule_description: format!("Picked for this upload instead of {}", res.target.display_name()),
                    route_name: res.route_name,
                };
                target = chosen;
            }
            None => {
                let route = res.route_name.clone().unwrap_or_else(|| res.rule_description.clone());
                return refused(tr(s::Route_Cannot_take_upload).replace("{0}", &route).replace("{1}", &res.target.display_name()).replace("{2}", &reason));
            }
        }
    }

    let mut result = upload_resolved_with_secrets(job, &kind_config, routes, secrets, &target, data, file_name, interaction);
    if !result.errors.is_empty() {
        let host = target.display_name();
        let title = sharex_l10n::tr(sharex_l10n::main::WorkerTask_ErrorTitle).replace("{0}", &host);
        result.error_title = title;
    }
    RoutedUpload { result, resolution: Some(final_res) }
}

/// Asks the per-upload picker for an instance that accepts `file_name` and is valid; `None` when cancelled or when
/// there is no UI.
fn offer_picker(
    config: &UploadersConfig,
    routes: &FileTypeRouteTable,
    secrets: Option<&dyn SecretStore>,
    res: &RouteResolution,
    file_name: &str,
    reason: &str,
    interaction: &Arc<dyn Interaction>,
) -> Option<RouteTarget> {
    let file_type = file_type_for_name(routes, file_name);
    let usable: Vec<&DestinationInstance> = routes
        .compatible_instances_for(&file_type)
        .into_iter()
        .filter(|i| res.instance_id.as_deref() != Some(i.id.as_str()))
        .filter(|i| {
            let t = RouteTarget::Instance { id: i.id.clone(), name: i.name.clone(), uploader: i.uploader.clone() };
            crate::instance_validate::validate_target_config(config, routes, secrets, &t).is_ok()
        })
        .collect();
    let prompt = crate::custom::InstancePickerPrompt {
        file_name: file_name.to_string(),
        route_label: res.route_name.clone().unwrap_or_default(),
        target_name: res.target.display_name(),
        reason: reason.to_string(),
        compatible_instances: usable
            .iter()
            .map(|i| crate::custom::InstancePickerOption { id: i.id.clone(), name: i.name.clone(), uploader: i.uploader.clone() })
            .collect(),
    };
    let chosen = interaction.pick_instance(&prompt)?;
    // Only an instance the picker offered can be chosen.
    let inst = usable.into_iter().find(|i| i.id == chosen)?;
    Some(RouteTarget::Instance { id: inst.id.clone(), name: inst.name.clone(), uploader: inst.uploader.clone() })
}

/// Cross-process synchronized store for `FileTypeRoutes.json` (R008 §3.12 & XerahS finding #5).
///
/// Readers check the file's modified timestamp and re-read automatically when another process updates it.
/// Writers hold a cross-process lock ([`FileLock`], on `FileTypeRoutes.json.lock`) across read, modify, and atomic write.
pub struct RouteStore {
    path: PathBuf,
    sandbox: bool,
    state: Mutex<(Option<SystemTime>, FileTypeRouteTable)>,
}

impl RouteStore {
    pub fn load(path: impl Into<PathBuf>, sandbox: bool) -> Self {
        let path = path.into();
        let (stamp, table) = read_table_from_disk(&path);
        Self { path, sandbox, state: Mutex::new((stamp, table)) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns a fresh snapshot of the route table, reloading from disk if another process modified it.
    pub fn snapshot(&self) -> FileTypeRouteTable {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // The file is replaced by a rename, so it is read whole without the lock.
        if let Err(e) = read_if_changed(&self.path, &mut guard) {
            log::debug!("{e}");
        }
        guard.1.clone()
    }

    /// Convenience helper calling [`FileTypeRouteTable::extension_to_keep`] against the synchronized table.
    pub fn extension_to_keep(&self, file_name: &str) -> String {
        self.snapshot().extension_to_keep(file_name)
    }

    /// Runs an arbitrary atomic read-modify-write update on the route table under the cross-process lock.
    pub fn update<F, R>(&self, f: F) -> Result<R, String>
    where
        F: FnOnce(&mut FileTypeRouteTable) -> Result<R, String>,
    {
        self.update_or_undo(f, || {})
    }

    /// [`Self::update`] that leaves nothing half done: when `f` fails or the table cannot be written, the in-memory table
    /// is put back as it was and `undo` runs (still under the lock), so a caller that changed something outside the table
    /// in `f` (a secret entry) can restore it.
    pub fn update_or_undo<F, R>(&self, f: F, undo: impl FnOnce()) -> Result<R, String>
    where
        F: FnOnce(&mut FileTypeRouteTable) -> Result<R, String>,
    {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let _lock = if self.sandbox { None } else { Some(FileLock::acquire(&self.path).map_err(|e| e.to_string())?) };
        read_if_changed(&self.path, &mut guard)?;
        let before = guard.1.clone();
        let out = match f(&mut guard.1) {
            Ok(out) => out,
            Err(e) => {
                guard.1 = before;
                undo();
                return Err(e);
            }
        };
        if !self.sandbox
            && let Err(e) = write_table_atomic(&self.path, &guard.1)
        {
            guard.1 = before;
            undo();
            return Err(e.to_string());
        }
        if !self.sandbox {
            guard.0 = file_mtime(&self.path);
        }
        Ok(out)
    }

    /// Sets a file extension route atomically under the cross-process lock.
    pub fn set_route(&self, extension: &str, target: &RouteTarget) -> Result<String, String> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let _lock = if self.sandbox { None } else { Some(FileLock::acquire(&self.path).map_err(|e| e.to_string())?) };
        read_if_changed(&self.path, &mut guard)?;
        let ext = guard.1.set(extension, target)?;
        if !self.sandbox {
            write_table_atomic(&self.path, &guard.1).map_err(|e| e.to_string())?;
            guard.0 = file_mtime(&self.path);
        }
        Ok(ext)
    }

    /// Removes a file extension route atomically under the cross-process lock.
    pub fn remove_route(&self, extension: &str) -> Result<bool, String> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let _lock = if self.sandbox { None } else { Some(FileLock::acquire(&self.path).map_err(|e| e.to_string())?) };
        read_if_changed(&self.path, &mut guard)?;
        if !guard.1.remove(extension) {
            return Ok(false);
        }
        if !self.sandbox {
            write_table_atomic(&self.path, &guard.1).map_err(|e| e.to_string())?;
            guard.0 = file_mtime(&self.path);
        }
        Ok(true)
    }
}

/// When the file was written; `None` when there is no file.
fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok())
}

/// The table a file's bytes hold. A byte order mark is skipped, as an editor may add one.
fn parse_table(bytes: &[u8]) -> Result<FileTypeRouteTable, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let mut table: FileTypeRouteTable = serde_json::from_str(sharex_core::settings::strip_bom(text)).map_err(|e| e.to_string())?;
    table.normalize();
    Ok(table)
}

/// Keeps a file that does not hold a table beside it: the next change writes over it.
fn keep_damaged(path: &Path, bytes: &[u8], error: &str) -> std::io::Result<()> {
    let backup = path.with_extension("json.bad");
    log::warn!("{} is damaged ({error}); it is kept as {}", path.display(), backup.display());
    sharex_core::sys::write_owner_only(&backup, bytes)
}

/// The table at the start. The stamp is `None` when the file is there but could not be read (another program has it
/// open, or it cannot be kept): the next use then reads it again, and nothing is written over it before.
fn read_table_from_disk(path: &Path) -> (Option<SystemTime>, FileTypeRouteTable) {
    let mut state = (None, FileTypeRouteTable::default());
    if let Err(e) = read_if_changed(path, &mut state) {
        log::warn!("{e}");
    }
    state
}

/// Reads the table when the file is not the one `state` was read from. An error is a file that could not be read: a
/// caller that is about to write must not, or its routes would be lost.
fn read_if_changed(path: &Path, state: &mut (Option<SystemTime>, FileTypeRouteTable)) -> Result<(), String> {
    let disk_stamp = file_mtime(path);
    if disk_stamp.is_none() || disk_stamp == state.0 {
        return Ok(());
    }
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(failed(e)),
    };
    match parse_table(&bytes) {
        Ok(table) => state.1 = table,
        Err(e) => keep_damaged(path, &bytes, &e).map_err(failed)?,
    }
    state.0 = disk_stamp;
    Ok(())
}

fn write_table_atomic(path: &Path, table: &FileTypeRouteTable) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(table).map_err(std::io::Error::other)?;
    let tmp = path.with_extension(format!("tmp.{}", crypto::random_alphanumeric(8)));
    sharex_core::sys::write_owner_only(&tmp, json.as_bytes())?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    sharex_core::sys::set_owner_only_permissions(path)?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn write_table_atomic_creates_owner_only_routes_file() {
        let dir = sharex_test_support::temp_dir("routes-mode");
        let path = dir.join("FileTypeRoutes.json");

        write_table_atomic(&path, &FileTypeRouteTable::default()).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "FileTypeRoutes.json must be owner-only");

    }
}
