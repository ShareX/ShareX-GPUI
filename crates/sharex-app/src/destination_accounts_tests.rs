use super::*;
use crate::test_support::temp_dir;

fn authorized(id: &str) -> OAuth2Info {
    let mut info = OAuth2Info::new(id, "client-secret");
    info.token = Some(sharex_uploaders::oauth::OAuth2Token { access_token: "access".into(), refresh_token: "refresh".into(), ..Default::default() });
    info
}

/// Disconnect removes the whole account, client included, as C# sets it to `null`.
#[test]
fn disconnect_removes_the_account() {
    let mut config = UploadersConfig {
        dropbox_oauth2_info: Some(authorized("client-id")),
        google_drive_oauth2_info: Some(authorized("google-id")),
        google_drive_user_info: Some(OAuthUserInfo { name: "someone".into(), ..Default::default() }),
        ..Default::default()
    };
    let mut flickr = OAuthInfo::new("consumer", "consumer-secret");
    flickr.user_token = "token".into();
    flickr.user_secret = "secret".into();
    config.flickr_oauth_info = Some(flickr);

    disconnect_code(CodeProvider::Dropbox, &mut config);
    disconnect_google(GoogleProvider::Drive, &mut config);
    disconnect_flickr(&mut config);
    assert!(config.dropbox_oauth2_info.is_none());
    assert!(config.google_drive_oauth2_info.is_none() && config.google_drive_user_info.is_none());
    assert!(config.flickr_oauth_info.is_none());
}

/// The providers sign in with ShareX's own client, by the C# factory's pairs.
#[test]
fn a_sign_in_uses_the_built_in_client() {
    for provider in [CodeProvider::Imgur, CodeProvider::Gist, CodeProvider::Dropbox, CodeProvider::OneDrive, CodeProvider::Box, CodeProvider::Bitly] {
        let expected = api_keys::oauth2_client(provider.uploader()).map(|(id, secret)| (id.to_string(), secret.to_string()));
        assert_eq!(provider.client(), expected, "{provider:?}");
    }
    for provider in [GoogleProvider::Drive, GoogleProvider::YouTube, GoogleProvider::CloudStorage] {
        assert_eq!(provider.client(), api_keys::oauth2_client("GoogleDrive").map(|(id, s)| (id.to_string(), s.to_string())));
    }
}

#[test]
fn a_sign_in_without_a_client_reports_authorization_failed() {
    for provider in [CodeProvider::Imgur, CodeProvider::Gist, CodeProvider::Dropbox, CodeProvider::OneDrive, CodeProvider::Box, CodeProvider::Bitly] {
        let Err(e) = begin_code_with(provider, None) else { panic!("{provider:?} began without a client") };
        assert_eq!(e, tr(s::DestinationSettings_Authorization_failed), "{provider:?}");
    }
}

#[test]
fn a_sign_in_opens_the_providers_page_with_the_client() {
    let client = |id: &str| Some((id.to_string(), "s".to_string()));
    let (pending, url) = begin_code_with(CodeProvider::Dropbox, client("dropbox-client")).unwrap();
    assert!(matches!(pending, Pending::Code(_)));
    assert!(url.contains("dropbox-client"), "{url}");
    let (pending, url) = begin_code_with(CodeProvider::Bitly, client("bitly-client")).unwrap();
    assert!(matches!(pending, Pending::Bitly(_)));
    assert!(url.contains("bitly-client"), "{url}");
}

/// The tokens go where the uploader that uploads without routes reads them: the account in `UploadersConfig`.
#[test]
fn a_code_provider_stores_its_account_in_uploaders_config() {
    let mut config = UploadersConfig::default();
    for provider in [CodeProvider::Imgur, CodeProvider::Gist, CodeProvider::Dropbox, CodeProvider::OneDrive, CodeProvider::Box, CodeProvider::Bitly] {
        *provider.account(&mut config) = Some(authorized(provider.uploader()));
    }
    assert_eq!(config.imgur_oauth2_info.as_ref().unwrap().client_id, "Imgur");
    assert_eq!(config.gist_oauth2_info.as_ref().unwrap().client_id, "Gist");
    assert_eq!(config.dropbox_oauth2_info.as_ref().unwrap().client_id, "Dropbox");
    assert_eq!(config.onedrive_v2_oauth2_info.as_ref().unwrap().client_id, "OneDrive");
    assert_eq!(config.box_oauth2_info.as_ref().unwrap().client_id, "Box");
    assert_eq!(config.bitly_oauth2_info.as_ref().unwrap().client_id, "Bitly");
}

/// A signed-in account is saved in `UploadersConfig.json` with its tokens, as C# ShareX saves it.
#[test]
fn a_signed_in_account_survives_save_and_reload() {
    let dir = temp_dir("destination");
    let path = dir.join("UploadersConfig.json");
    let mut config = UploadersConfig { dropbox_oauth2_info: Some(authorized("dropbox-client")), ..Default::default() };
    GoogleProvider::YouTube.set_account(&mut config, Some(authorized("google-client")), Some(OAuthUserInfo { name: "Example".into(), ..Default::default() }));
    config.save(&path, None).unwrap();
    let loaded = UploadersConfig::load(&path, None);
    assert!(loaded.dropbox_oauth2_info.as_ref().is_some_and(OAuth2Info::is_authorized));
    assert!(loaded.youtube_oauth2_info.as_ref().is_some_and(OAuth2Info::is_authorized));
    assert_eq!(loaded.youtube_user_info.as_ref().map(|u| u.name.as_str()), Some("Example"));
}

#[test]
fn a_mega_disconnect_drops_the_session() {
    let mut config = UploadersConfig { mega_session_id: "session".into(), mega_master_key: "key".into(), ..Default::default() };
    disconnect_mega(&mut config);
    assert!(config.mega_session_id.is_empty() && config.mega_master_key.is_empty());
}

#[test]
fn oauth1_verifier_rejects_empty_code_and_trims_valid_code() {
    let info = OAuthInfo::new("ck", "cs");
    assert!(take_oauth1_verifier(Some(Pending::OAuth1(info.clone())), "").is_none());
    assert!(take_oauth1_verifier(Some(Pending::OAuth1(info.clone())), "   \t\n ").is_none());
    assert!(take_oauth1_verifier(None, "123456").is_none());
    let (_, verifier) = take_oauth1_verifier(Some(Pending::OAuth1(info)), "  654-321 ").unwrap();
    assert_eq!(verifier, "654-321");
}

#[test]
fn status_sanitizer_strips_http_error_reports_signed_urls_headers_and_bodies() {
    let resp = sharex_uploaders::http::ResponseInfo {
        status: 401,
        status_text: "Unauthorized".into(),
        url: "https://api.flickr.com/services/oauth/request_token?oauth_signature=RESP_SIG".into(),
        headers: vec![("Set-Cookie".into(), "session=SECRET_COOKIE".into())],
        bytes: Vec::new(),
        text: "oauth_problem=signature_invalid&oauth_signature=BODY_SIG".into(),
    };
    let report = sharex_uploaders::http::error_report(
        "Response status code does not indicate success: 401 (Unauthorized).",
        "https://api.flickr.com/services/oauth/request_token?oauth_consumer_key=CK_SECRET&oauth_verifier=VER_SECRET&oauth_signature=REQ_SIG",
        Some(&resp),
        "stack trace line",
    );
    let (status, ok) = failed(vec![report], s::DestinationSettings_Authorization_failed);
    assert_eq!(ok, Some(false));
    assert_eq!(status, "Response status code does not indicate success: 401 (Unauthorized).");
    for leaked in ["CK_SECRET", "VER_SECRET", "REQ_SIG", "RESP_SIG", "SECRET_COOKIE", "BODY_SIG", "Set-Cookie", "stack trace"] {
        assert!(!status.contains(leaked), "leaked {leaked} in {status}");
    }

    let transport = sharex_uploaders::http::error_report(
        "https://api.flickr.com/services/oauth/access_token?oauth_consumer_key=CK&oauth_verifier=VER&oauth_signature=SIG: connection refused",
        "https://api.flickr.com/services/oauth/access_token?oauth_consumer_key=CK&oauth_verifier=VER&oauth_signature=SIG",
        None,
        "Caused by: connection refused",
    );
    let sanitized = sanitize_status_error(&transport, s::DestinationSettings_Authorization_failed);
    assert_eq!(sanitized, "https://api.flickr.com/services/oauth/access_token: connection refused");
    assert!(!sanitized.contains("oauth_"));
    assert!(!sanitized.contains("SIG"));

    assert_eq!(
        sanitize_status_error("{\"error\":\"invalid\",\"client_secret\":\"s3cr3t\"}", s::DestinationSettings_Login_failed),
        tr(s::DestinationSettings_Login_failed)
    );
    assert_eq!(
        sanitize_status_error("<html><body>502 Bad Gateway</body></html>", s::DestinationSettings_Login_failed),
        tr(s::DestinationSettings_Login_failed)
    );
    assert_eq!(
        sanitize_status_error("oauth_problem=bad&oauth_signature=TOPSECRET", s::DestinationSettings_Authorization_failed),
        tr(s::DestinationSettings_Authorization_failed)
    );
    assert_eq!(
        sanitize_status_error(
            "POST https://api.example.com/oauth/token?code=123 failed: client_secret=TOPSECRET",
            s::DestinationSettings_Authorization_failed
        ),
        tr(s::DestinationSettings_Authorization_failed)
    );
}

#[test]
fn mega_login_and_provider_disconnects_purge_unreadable_legacy_secret_blobs() {
    let dir = temp_dir("destination");
    let path = dir.join("UploadersConfig.json");
    let raw = serde_json::json!({
        "MegaEmail": "user@example.com",
        "MegaPassword": "$DPAPIEncrypted$bWVnYV9wd19ibG9i",
        "MegaSessionID": "$DPAPIEncrypted$bWVnYV9zaWRfYmxvYg==",
        "MegaMasterKey": "$DPAPIEncrypted$bWVnYV9ta19ibG9i",
        "FlickrOAuthInfo": {
            "ConsumerKey": "fl-ck",
            "ConsumerSecret": "fl-cs",
            "UserToken": "fl-ut",
            "UserSecret": "$DPAPIEncrypted$ZmxfdXNlcl9zZWNyZXQ="
        },
        "DropboxOAuth2Info": {
            "Client_ID": "db-id",
            "Client_Secret": "db-sec",
            "Token": {
                "access_token": "$DPAPIEncrypted$ZGJfYWNjZXNzX2Jsb2I=",
                "refresh_token": "$DPAPIEncrypted$ZGJfcmVmcmVzaF9ibG9i"
            }
        },
        "GoogleDriveOAuth2Info": {
            "Client_ID": "gd-id",
            "Client_Secret": "gd-sec",
            "Token": {
                "access_token": "$DPAPIEncrypted$Z2RfYWNjZXNzX2Jsb2I=",
                "refresh_token": "$DPAPIEncrypted$Z2RfcmVmcmVzaF9ibG9i"
            }
        }
    });
    std::fs::write(&path, serde_json::to_string_pretty(&raw).unwrap()).unwrap();

    let mut config = UploadersConfig::load(&path, None);
    assert!(sharex_uploaders::legacy_secrets::refusal(&config, "Mega").is_some());

    // Logging into MEGA clears `MegaPassword` and drops stale `/Mega*` entries so uploads work and old blobs aren't restored.
    apply_mega_session(
        &mut config,
        mega::MegaSessionInfo { session_id: "fresh-sid".into(), master_key: "fresh-mk".into() },
    );
    assert!(sharex_uploaders::legacy_secrets::refusal(&config, "Mega").is_none());

    disconnect_flickr(&mut config);
    disconnect_code(CodeProvider::Dropbox, &mut config);
    disconnect_google(GoogleProvider::Drive, &mut config);

    config.save(&path, None).unwrap();
    let saved_text = std::fs::read_to_string(&path).unwrap();
    for old_blob in [
        "bWVnYV9wd19ibG9i",
        "bWVnYV9zaWRfYmxvYg==",
        "bWVnYV9ta19ibG9i",
        "ZmxfdXNlcl9zZWNyZXQ=",
        "ZGJfYWNjZXNzX2Jsb2I=",
        "ZGJfcmVmcmVzaF9ibG9i",
        "Z2RfYWNjZXNzX2Jsb2I=",
        "Z2RfcmVmcmVzaF9ibG9i",
    ] {
        assert!(!saved_text.contains(old_blob), "stale secret {old_blob} survived save:\n{saved_text}");
    }

    // Disconnecting MEGA afterwards also purges session credentials cleanly.
    disconnect_mega(&mut config);
    config.save(&path, None).unwrap();
    let saved_after_disconnect = std::fs::read_to_string(&path).unwrap();
    assert!(!saved_after_disconnect.contains("fresh-sid"));
    assert!(!saved_after_disconnect.contains("fresh-mk"));
}

