//! Pre-flight checks of destination instances (R008 §3.3): an upload to an instance whose settings are missing or
//! invalid must stop before any bytes are sent, name the instance, and offer a picker.

use crate::config::{AccountType, ImgFishSettings, UploadersConfig};
use crate::instance_secrets::try_apply_instance_to_config_with_secrets;
use crate::oauth::secrets::SecretStore;
use crate::routes::{FileTypeRouteTable, RouteTarget};
use sharex_l10n::{tr, uploaders as s};

fn validate_custom_index(config: &UploadersConfig, index: usize, name: &str) -> Result<(), String> {
    match config.custom_uploaders_list.get(index) {
        Some(item) if !blank(&item.request_url) => Ok(()),
        _ => Err(crate::services::invalid_config(name)),
    }
}

fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

fn opt_blank(s: &Option<String>) -> bool {
    s.as_deref().is_none_or(blank)
}

fn authorized2(info: &Option<crate::oauth::OAuth2Info>) -> bool {
    info.as_ref().is_some_and(|i| i.is_authorized())
}

fn authorized1(info: &Option<crate::oauth::OAuthInfo>) -> bool {
    info.as_ref().is_some_and(|i| i.is_authorized())
}

/// Checks that the settings `uploader` needs are present in `config` (`IUploaderService.CheckConfig`).
pub fn validate_uploader_config(uploader: &str, config: &UploadersConfig) -> Result<(), String> {
    let c = config;
    let ok = match uploader {
        "AmazonS3" => crate::s3::is_valid_s3_remote_storage(&c.amazon_s3_settings),
        // Legacy `Lambda.CheckConfig` only needs the API key; an empty URL uses the default host.
        "Lambda" => !c.lambda_settings.user_api_key.is_empty(),
        "AzureStorage" => !blank(&c.azure_storage_account_name) && !blank(&c.azure_storage_account_access_key) && !blank(&c.azure_storage_container),
        "BackblazeB2" => !blank(&c.b2_application_key_id) && !blank(&c.b2_application_key) && !blank(&c.b2_bucket_name),
        "OwnCloud" => !blank(&c.own_cloud_host) && !blank(&c.own_cloud_username) && !blank(&c.own_cloud_password),
        "Seafile" => !blank(&c.seafile_api_url) && !blank(&c.seafile_auth_token) && !blank(&c.seafile_repo_id),
        "Immich" => !blank(&c.immich_url) && !blank(&c.immich_api_key),
        "Dropbox" => authorized2(&c.dropbox_oauth2_info),
        "OneDrive" => authorized2(&c.onedrive_v2_oauth2_info),
        "GoogleDrive" => authorized2(&c.google_drive_oauth2_info),
        "Box" => authorized2(&c.box_oauth2_info),
        "YouTube" => authorized2(&c.youtube_oauth2_info),
        "Gist" => authorized2(&c.gist_oauth2_info),
        "GoogleCloudStorage" => authorized2(&c.google_cloud_storage_oauth2_info) && !blank(&c.google_cloud_storage_bucket),
        "Imgur" => c.imgur_account_type == AccountType::Anonymous || authorized2(&c.imgur_oauth2_info),
        "Flickr" => authorized1(&c.flickr_oauth_info),
        "ImageShack" => !opt_blank(&c.image_shack_settings.auth_token),
        "Chevereto" => !opt_blank(&c.chevereto_uploader.upload_url) && !opt_blank(&c.chevereto_uploader.api_key),
        "Puush" => !blank(&c.puush_api_key),
        "Mega" => !blank(&c.mega_session_id) && !blank(&c.mega_master_key),
        "MediaFire" => !blank(&c.media_fire_username) && !blank(&c.media_fire_password),
        "SendSpace" => c.send_space_account_type == AccountType::Anonymous || (!blank(&c.send_space_username) && !blank(&c.send_space_password)),
        // Legacy `ImgFish.CheckConfig` only checks the file ID length; the API key is optional.
        "ImgFish" => (ImgFishSettings::MIN_FILE_ID_LENGTH..=ImgFishSettings::MAX_FILE_ID_LENGTH).contains(&c.img_fish_settings.file_id_length),
        "Streamable" => !blank(&c.streamable_username) && !blank(&c.streamable_password),
        "Sul" => !blank(&c.sul_api_key),
        "Lithiio" => !blank(&c.lithiio_settings.user_api_key),
        "Plik" => !blank(&c.plik_settings.url) && !blank(&c.plik_settings.api_key),
        "Pushbullet" => !blank(&c.pushbullet_settings.user_api_key) && c.pushbullet_settings.current_device().is_some(),
        "Localhostr" => !blank(&c.localhostr_email) && !blank(&c.localhostr_password),
        "Email" => crate::email::check_config(c),
        "Pomf" => !opt_blank(&c.pomf_uploader.upload_url),
        // `FTPUploaderService.CheckConfig`: the selected account exists.
        "FTP" => usize::try_from(c.ftp_selected_file).ok().and_then(|i| c.ftp_account_list.get(i)).is_some(),
        "SharedFolder" => usize::try_from(c.localhost_selected_files)
            .ok()
            .and_then(|i| c.localhost_account_list.get(i))
            .is_some_and(|a| !opt_blank(&a.localhost_root)),
        // Open or self-contained hosts need nothing to be configured.
        _ => crate::UploaderService::from_identifier(uploader).is_some(),
    };
    if ok {
        Ok(())
    } else {
        let name = crate::UploaderService::from_identifier(uploader).map(|s| s.service_name()).unwrap_or(uploader);
        Err(crate::services::invalid_config(name))
    }
}

/// Checks a resolved target before an upload sends anything. Instances are applied with their stored secrets.
pub fn validate_target_config(
    config: &UploadersConfig,
    routes: &FileTypeRouteTable,
    secret_store: Option<&dyn SecretStore>,
    target: &RouteTarget,
) -> Result<(), String> {
    match target {
        RouteTarget::BuiltIn(svc) => validate_uploader_config(svc.identifier(), config),
        RouteTarget::CustomUploader { name, index, .. } => validate_custom_index(config, *index, name),
        RouteTarget::Instance { id, name, uploader } => {
            let inst = routes.instance_by_id(id).ok_or_else(|| tr(s::Route_Instance_removed).replace("{0}", name))?;
            let (applied, custom_idx) = try_apply_instance_to_config_with_secrets(config, inst, secret_store)?;
            match custom_idx {
                Some(idx) => validate_custom_index(&applied, idx, name),
                None => validate_uploader_config(uploader, &applied).map_err(|e| format!("Destination instance '{name}': {e}")),
            }
        }
    }
}
