//! ShareX's uploaders (`ShareX.UploadersLib`): the uploader settings (`UploadersConfig.json`), custom uploaders
//! (`.sxcu`), the built-in image, text and file uploaders and URL shorteners, and the HTTP layer they share.
//!
//! Uploads block; run them on a background thread. Progress and cancellation go through [`Job`].

pub mod api_keys;
pub mod azure;
pub mod b2;
pub mod box_storage;
pub mod config;
pub mod crypto;
pub mod custom;
pub mod data;
pub mod dropbox;
pub mod email;
pub mod emoji;
pub mod file_hosts;
pub mod ftp;
pub mod ftp_client;
pub mod gcs;
pub mod gist;
pub mod google_drive;
pub mod http;
pub mod image_hosts;
pub mod imgur;
pub mod instance_oauth;
pub mod instance_secrets;
pub mod instance_validate;
pub mod instances;
pub mod legacy_secrets;
pub mod mega;
pub mod oauth;
pub mod onedrive;
pub mod result;
pub mod remote;
pub mod remote_storage;
pub mod remote_storage_ftp;
pub mod remote_storage_s3;
pub mod remote_storage_sftp;
pub mod routes;
pub mod s3;
pub mod services;
pub mod sftp;
pub mod shorteners;
pub mod sys;
pub mod system_proxy;
mod proxy_auth;
mod proxy_relay;
#[cfg(test)]
mod test_server;
pub mod text_hosts;
pub mod url;
pub mod youtube;

pub use data::UploadData;
pub use config::{UploadersConfig, edit_uploaders_config};
pub use custom::{CustomUploaderDestinationType, CustomUploaderItem, EmailPromptResult, InstancePickerOption, InstancePickerPrompt, Interaction, NoInteraction, YouTubeVideoOptions};
pub use http::{Job, Progress, ProxySettings};
pub use instances::{CustomFileType, DestinationInstance, DestinationRoute, FileTypeRef, MigrationReport, MigrationResult, PremadeFileType, migrate_from_legacy};
pub use instance_oauth::{oauth2_client_config_for, sign_in_instance};
pub use result::UploadResult;
pub use routes::{FileTypeRoute, FileTypeRouteTable, RouteOutcome, RouteResolution, RouteSource, RouteStore, RouteTarget, RoutedUpload, upload_routed_for_task_with_secrets, resolve_upload_route, resolve_upload_route_for_task, upload_with_routes, upload_resolved_with_secrets, upload_with_routes_for_task, upload_with_routes_for_task_with_secrets};

use sharex_core::destinations::{FILE_DESTINATIONS, IMAGE_DESTINATIONS, TEXT_DESTINATIONS, URL_SHARING_SERVICES, URL_SHORTENERS};
use sharex_core::settings::UploaderFilter;
use std::sync::Arc;

/// Where to upload, from the task settings.
#[derive(Clone, Debug)]
pub struct Destinations {
    pub image: String,
    pub image_file: String,
    pub text: String,
    pub text_file: String,
    pub file: String,
    pub url_shortener: String,
}

/// What is uploaded (`EDataType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataKind {
    Image,
    Text,
    File,
}

/// A concrete generic upload service (`IGenericUploaderService` in `UploaderFactory.AllGenericUploaderServices`),
/// resolved by its enum `ServiceIdentifier` for `UploaderFilter`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploaderService {
    Image(&'static str),
    Text(&'static str),
    File(&'static str),
}

impl UploaderService {
    /// Resolves a `ServiceIdentifier` (`UploaderFilter.GetUploaderService`), matching case-insensitively
    /// across image, text and file uploader services in `UploaderFactory.AllGenericUploaderServices` order.
    pub fn from_identifier(identifier: &str) -> Option<Self> {
        if identifier.is_empty() {
            return None;
        }
        if let Some(name) = IMAGE_DESTINATIONS
            .names()
            .find(|n| *n != "FileUploader" && n.eq_ignore_ascii_case(identifier))
        {
            return Some(Self::Image(name));
        }
        if let Some(name) = TEXT_DESTINATIONS
            .names()
            .find(|n| *n != "FileUploader" && n.eq_ignore_ascii_case(identifier))
        {
            return Some(Self::Text(name));
        }
        if let Some(name) = FILE_DESTINATIONS.names().find(|n| n.eq_ignore_ascii_case(identifier)) {
            return Some(Self::File(name));
        }
        None
    }

    /// Canonical enum identifier (`IUploaderService.ServiceIdentifier`).
    pub fn identifier(self) -> &'static str {
        match self {
            Self::Image(n) | Self::Text(n) | Self::File(n) => n,
        }
    }

    /// Localized display name (`IUploaderService.ServiceName`).
    pub fn service_name(self) -> &'static str {
        match self {
            Self::Image(n) => IMAGE_DESTINATIONS.describe(n),
            Self::Text(n) => TEXT_DESTINATIONS.describe(n),
            Self::File(n) => FILE_DESTINATIONS.describe(n),
        }
    }

    /// All generic uploader services (`UploaderFactory.AllGenericUploaderServices`), for settings UIs.
    pub fn all() -> Vec<Self> {
        IMAGE_DESTINATIONS
            .names()
            .filter(|n| *n != "FileUploader")
            .map(Self::Image)
            .chain(TEXT_DESTINATIONS.names().filter(|n| *n != "FileUploader").map(Self::Text))
            .chain(FILE_DESTINATIONS.names().map(Self::File))
            .collect()
    }
}

/// Evaluates `TaskSettingsUpload.UploaderFilters` against `file_name` (`WorkerTask.CheckUploadFilters`).
/// Finds the first filter whose extension list matches `file_name`, then resolves its `Uploader` service
/// identifier; if that filter's uploader is unknown, returns `None` so the task falls back to its normal
/// destination (matching ShareX's `FirstOrDefault` -> `GetUploaderService`).
pub fn match_filter(filters: &[UploaderFilter], file_name: &str) -> Option<UploaderService> {
    if file_name.is_empty() {
        return None;
    }
    let filter = filters.iter().find(|f| f.is_valid_filter(file_name))?;
    UploaderService::from_identifier(&filter.uploader)
}

/// The display name of the uploader that handles a kind of data (`ServiceName`), for errors and history.
pub fn host_name(destinations: &Destinations, kind: DataKind) -> String {
    match kind {
        DataKind::Image if destinations.image != "FileUploader" => IMAGE_DESTINATIONS.describe(&destinations.image).into(),
        DataKind::Image => FILE_DESTINATIONS.describe(&destinations.image_file).into(),
        DataKind::Text if destinations.text != "FileUploader" => TEXT_DESTINATIONS.describe(&destinations.text).into(),
        DataKind::Text => FILE_DESTINATIONS.describe(&destinations.text_file).into(),
        DataKind::File => FILE_DESTINATIONS.describe(&destinations.file).into(),
    }
}

/// The display name of the uploader that handles `file_name`, applying `UploaderFilters` first.
pub fn host_name_for(destinations: &Destinations, filters: &[UploaderFilter], kind: DataKind, file_name: &str) -> String {
    match match_filter(filters, file_name) {
        Some(service) => service.service_name().into(),
        None => host_name(destinations, kind),
    }
}

pub fn shortener_name(destinations: &Destinations) -> String {
    URL_SHORTENERS.describe(&destinations.url_shortener).into()
}

pub fn sharing_service_name(service: &str) -> String {
    URL_SHARING_SERVICES.describe(service).into()
}

fn not_available(name: &str) -> UploadResult {
    UploadResult::error(format!("{name}: this uploader is not available in this version yet."))
}

/// Uploads with a file uploader (`FileDestination`).
pub fn upload_file_to(job: &Job, config: &UploadersConfig, destination: &str, data: UploadData, file_name: &str, interaction: &Arc<dyn Interaction>) -> UploadResult {
    upload_file_to_kind(job, config, destination, DataKind::File, data, file_name, interaction)
}

/// [`upload_file_to`] for data of `kind`: FTP picks its account by the data type (`FTPSelectedImage`, `FTPSelectedText`,
/// `FTPSelectedFile`).
pub fn upload_file_to_kind(job: &Job, config: &UploadersConfig, destination: &str, kind: DataKind, data: UploadData, file_name: &str, interaction: &Arc<dyn Interaction>) -> UploadResult {
    let config = &*remote::config_for_kind(config, kind);
    if let Some(refused) = legacy_secrets::refuse(config, destination) {
        return refused;
    }
    match destination {
        "AmazonS3" => s3::upload(job, config, data, file_name),
        "Lambda" => s3::lambda_upload(job, config, data, file_name),
        "AzureStorage" => azure::upload(job, config, data, file_name),
        "BackblazeB2" => b2::upload(job, config, data, file_name),
        "Dropbox" => dropbox::upload(job, config, data, file_name),
        "OneDrive" => onedrive::upload(job, config, data, file_name),
        "GoogleDrive" => google_drive::upload(job, config, data, file_name),
        "Box" => box_storage::upload(job, config, data, file_name),
        "YouTube" => youtube::upload(job, config, data, file_name, interaction.as_ref()),
        "GoogleCloudStorage" => gcs::upload(job, config, data, file_name),
        "FTP" => remote::upload_selected(job, config, &data, file_name),
        "OwnCloud" => services::owncloud(job, config, data, file_name),
        "Seafile" => services::seafile(job, config, data, file_name),
        "Immich" => services::immich(job, config, data, file_name),
        "Puush" => file_hosts::puush(job, config, data, file_name),
        "Mega" => mega::upload(job, config, data, file_name),
        "MediaFire" => file_hosts::mediafire(job, config, data, file_name),
        "SendSpace" => file_hosts::sendspace(job, config, data, file_name),
        "ImgFish" => file_hosts::imgfish(job, config, data, file_name),
        "Streamable" => file_hosts::streamable(job, config, data, file_name),
        "Sul" => file_hosts::sul(job, config, data, file_name),
        "Lithiio" => file_hosts::lobfile(job, config, data, file_name),
        "Transfersh" => file_hosts::transfersh(job, data, file_name),
        "Plik" => file_hosts::plik(job, config, data, file_name),
        "Pushbullet" => file_hosts::pushbullet(job, config, data, file_name),
        "Email" => email::upload(job, config, data, file_name, interaction),
        "Localhostr" => file_hosts::hostr(job, config, data, file_name),
        "Pomf" => services::pomf(job, config, data, file_name),
        "Uguu" => services::uguu(job, data, file_name),
        "SharedFolder" => {
            let account = usize::try_from(config.localhost_selected_files).ok().and_then(|i| config.localhost_account_list.get(i));
            services::shared_folder(job, account, &data, file_name)
        }
        "CustomFileUploader" => services::custom(job, config, CustomUploaderDestinationType::FileUploader, config.custom_file_uploader_selected, Some(data), file_name, "", interaction),
        other => not_available(FILE_DESTINATIONS.describe(other)),
    }
}

/// Uploads with a text uploader (`TextDestination`).
pub fn upload_text_to(
    job: &Job,
    config: &UploadersConfig,
    destination: &str,
    data: UploadData,
    text: &str,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    if let Some(refused) = legacy_secrets::refuse(config, destination) {
        return refused;
    }
    match destination {
        "Hastebin" => services::hastebin(job, config, text, file_name),
        "Gist" => gist::upload(job, config, text, file_name),
        "Pastebin" => text_hosts::pastebin(job, config, text),
        "Paste2" => text_hosts::paste2(job, config, text),
        "Slexy" => text_hosts::slexy(job, config, text),
        "Paste_ee" => text_hosts::paste_ee(job, config, text),
        "Upaste" => text_hosts::upaste(job, config, text),
        "OneTimeSecret" => text_hosts::one_time_secret(job, config, text),
        "Pastie" => text_hosts::pastie(job, config, text),
        "PrivateBin" => text_hosts::private_bin(job, config, text),
        "CustomTextUploader" => {
            services::custom(job, config, CustomUploaderDestinationType::TextUploader, config.custom_text_uploader_selected, Some(data), file_name, text, interaction)
        }
        other => not_available(TEXT_DESTINATIONS.describe(other)),
    }
}

/// Uploads directly to a resolved [`UploaderService`] (`WorkerTask.UploadData`).
pub fn upload_to_service(
    job: &Job,
    config: &UploadersConfig,
    service: UploaderService,
    data: UploadData,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    if let UploaderService::Image(name) = service
        && let Some(refused) = legacy_secrets::refuse(config, name)
    {
        return refused;
    }
    match service {
        UploaderService::Image("Imgur") => services::imgur(job, config, data, file_name),
        UploaderService::Image("ImageShack") => image_hosts::imageshack(job, config, data, file_name),
        UploaderService::Image("Flickr") => image_hosts::flickr(job, config, data, file_name),
        UploaderService::Image("Chevereto") => image_hosts::chevereto(job, config, data, file_name),
        UploaderService::Image("Vgyme") => image_hosts::vgyme(job, config, data, file_name),
        UploaderService::Image("CustomImageUploader") => {
            services::custom(job, config, CustomUploaderDestinationType::ImageUploader, config.custom_image_uploader_selected, Some(data), file_name, "", interaction)
        }
        // Every image destination the list has is handled above, so `other` is one this version does not have (or no
        // longer has, as Photobucket): name it as it is, not as the list's first entry.
        UploaderService::Image(other) => not_available(other),
        UploaderService::Text(dest) => {
            let text = match data.text_lossy() {
                Ok(text) => text,
                Err(e) => return UploadResult::error(e.to_string()),
            };
            upload_text_to(job, config, dest, data, &text, file_name, interaction)
        }
        UploaderService::File(dest) => upload_file_to(job, config, dest, data, file_name, interaction),
    }
}

/// Uploads data of a kind with the destinations of the task (`WorkerTask.UploadImage`, `UploadText`, `UploadFile`).
pub fn upload(job: &Job, config: &UploadersConfig, destinations: &Destinations, kind: DataKind, data: UploadData, file_name: &str, interaction: &Arc<dyn Interaction>) -> UploadResult {
    upload_with_filters(job, config, destinations, &[], kind, data, file_name, interaction)
}

/// Uploads data of a kind, checking `UploaderFilters` before falling back to `destinations` (`WorkerTask.DoUpload`).
#[allow(clippy::too_many_arguments)]
pub fn upload_with_filters(
    job: &Job,
    config: &UploadersConfig,
    destinations: &Destinations,
    filters: &[UploaderFilter],
    kind: DataKind,
    data: UploadData,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    let (mut result, host) = if let Some(service) = match_filter(filters, file_name) {
        (upload_to_service(job, &remote::config_for_kind(config, kind), service, data, file_name, interaction), service.service_name().to_string())
    } else if let Some(refused) = (kind == DataKind::Image).then(|| legacy_secrets::refuse(config, &destinations.image)).flatten() {
        // Text and files are refused by `upload_text_to` and `upload_file_to_kind`.
        (refused, host_name(destinations, kind))
    } else {
        let res = match kind {
            DataKind::Image => match destinations.image.as_str() {
                "Imgur" => services::imgur(job, config, data, file_name),
                "ImageShack" => image_hosts::imageshack(job, config, data, file_name),
                "Flickr" => image_hosts::flickr(job, config, data, file_name),
                "Chevereto" => image_hosts::chevereto(job, config, data, file_name),
                "Vgyme" => image_hosts::vgyme(job, config, data, file_name),
                "CustomImageUploader" => {
                    services::custom(job, config, CustomUploaderDestinationType::ImageUploader, config.custom_image_uploader_selected, Some(data), file_name, "", interaction)
                }
                "FileUploader" => upload_file_to_kind(job, config, &destinations.image_file, kind, data, file_name, interaction),
                other => not_available(other),
            },
            DataKind::Text => {
                if destinations.text == "FileUploader" {
                    upload_file_to_kind(job, config, &destinations.text_file, kind, data, file_name, interaction)
                } else {
                    match data.text_lossy() {
                        Ok(text) => upload_text_to(job, config, &destinations.text, data, &text, file_name, interaction),
                        Err(e) => UploadResult::error(e.to_string()),
                    }
                }
            }
            DataKind::File => upload_file_to_kind(job, config, &destinations.file, kind, data, file_name, interaction),
        };
        (res, host_name(destinations, kind))
    };
    if !result.errors.is_empty() {
        let title = sharex_l10n::tr(sharex_l10n::main::WorkerTask_ErrorTitle).replace("{0}", &host);
        result.error_title = title;
    }
    result
}

/// Shortens a URL with the task's URL shortener (`WorkerTask.ShortenURL`).
pub fn shorten_url(job: &Job, config: &UploadersConfig, destinations: &Destinations, url: &str, interaction: &Arc<dyn Interaction>) -> UploadResult {
    if let Some(refused) = legacy_secrets::refuse(config, &destinations.url_shortener) {
        return refused;
    }
    services::shorten(job, config, &destinations.url_shortener, url, interaction)
}

/// Shares a URL with a `URLSharingServices` destination (`WorkerTask.ShareURL`).
pub fn share_url(job: &Job, config: &UploadersConfig, service: &str, url: &str, interaction: &Arc<dyn Interaction>) -> UploadResult {
    let mut result = match legacy_secrets::refuse(config, service) {
        Some(refused) => refused,
        None => services::share_url(job, config, service, url, interaction),
    };
    if !result.errors.is_empty() {
        let title = sharex_l10n::tr(sharex_l10n::main::WorkerTask_ErrorTitle).replace("{0}", &sharing_service_name(service));
        result.error_title = title;
    }
    result
}
