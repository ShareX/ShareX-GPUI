//! Integration tests for ownCloud/Nextcloud, Seafile, and Immich uploaders against a local HTTP server.

use sharex_uploaders::UploadData;
use sharex_uploaders::{DataKind, Destinations, Interaction, Job, NoInteraction, UploadersConfig};
use crate::support::{Reply, serve, serve_on};
use std::net::TcpListener;
use std::sync::Arc;

fn file_destinations(dest: &str) -> Destinations {
    Destinations {
        image: String::new(),
        image_file: String::new(),
        text: String::new(),
        text_file: String::new(),
        file: dest.into(),
        url_shortener: String::new(),
    }
}

#[test]
fn owncloud_webdav_upload_and_ocs_share() {
    let share_json = r#"{"ocs":{"meta":{"status":"ok","statuscode":100,"message":"OK"},"data":{"id":7,"url":"https://cloud.example/s/abc","token":"abc"}}}"#;
    let (address, recorded) = serve(vec![Reply::ok(""), Reply::ok(share_json)]);
    let config = UploadersConfig {
        own_cloud_host: address,
        own_cloud_username: "alice".into(),
        own_cloud_password: "pw".into(),
        own_cloud_path: "/ShareX".into(),
        own_cloud_create_share: true,
        own_cloud_direct_link: true,
        own_cloud_81_compatibility: true,
        own_cloud_append_file_name_to_url: true,
        own_cloud_auto_expire: true,
        own_cloud_expiry_time: 7,
        ..Default::default()
    };

    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let result = sharex_uploaders::upload(
        &Job::default(),
        &config,
        &file_destinations("OwnCloud"),
        DataKind::File,
        UploadData::from(b"hello world".to_vec()),
        "shot 1.png",
        &interaction,
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.url, "https://cloud.example/s/abc/download/shot%201.png");

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[0].starts_with("PUT /remote.php/webdav/ShareX/shot%201.png HTTP/1.1"), "{}", reqs[0]);
    assert!(reqs[0].to_ascii_lowercase().contains("ocs-apirequest: true"), "{}", reqs[0]);
    assert!(reqs[0].contains("hello world"), "{}", reqs[0]);
    assert!(reqs[1].starts_with("POST /ocs/v1.php/apps/files_sharing/api/v1/shares?format=json HTTP/1.1"), "{}", reqs[1]);
    assert!(reqs[1].contains("name=\"path\"\r\n\r\n/ShareX/shot 1.png\r\n"), "{}", reqs[1]);
    assert!(reqs[1].contains("name=\"shareType\"\r\n\r\n3\r\n"), "{}", reqs[1]);
    assert!(reqs[1].contains("name=\"expireDate\"\r\n\r\n"), "{}", reqs[1]);

    // Missing host/credentials fail cleanly without network calls.
    let missing = sharex_uploaders::services::owncloud(&Job::default(), &UploadersConfig::default(), UploadData::from(b"x".to_vec()), "a.png");
    assert!(missing.is_error());
}

#[test]
fn owncloud_preview_link_and_no_share_mode() {
    let share_json = r#"{"ocs":{"meta":{"status":"ok","statuscode":100,"message":"OK"},"data":{"id":8,"url":"https://cloud.example/s/img","token":"img"}}}"#;
    let (address, _) = serve(vec![Reply::ok(""), Reply::ok(share_json), Reply::ok("")]);
    let mut config = UploadersConfig {
        own_cloud_host: address,
        own_cloud_username: "alice".into(),
        own_cloud_password: "pw".into(),
        own_cloud_use_preview_links: true,
        ..Default::default()
    };

    let preview = sharex_uploaders::services::owncloud(&Job::default(), &config, UploadData::from(b"png".to_vec()), "pic.png");
    assert!(preview.errors.is_empty(), "{:?}", preview.errors);
    assert_eq!(preview.url, "https://cloud.example/s/img/preview");

    config.own_cloud_create_share = false;
    let no_share = sharex_uploaders::services::owncloud(&Job::default(), &config, UploadData::from(b"bin".to_vec()), "data.bin");
    assert!(no_share.errors.is_empty(), "{:?}", no_share.errors);
    assert!(!no_share.is_url_expected);
    assert!(no_share.url.is_empty());
}

#[test]
fn seafile_upload_and_shared_link_raw() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let upload_url = format!("{address}/seafhttp/upload-api/tok123");
    let recorded = serve_on(listener, vec![
        Reply::ok(format!("\"{upload_url}\"")),
        Reply::ok("ok"),
        Reply::new("201 Created", "").header("Location", "https://seafile.example/f/abcd1234/"),
    ]);

    let config = UploadersConfig {
        seafile_api_url: format!("{address}/api2"),
        seafile_auth_token: "tok-secret".into(),
        seafile_repo_id: "repo-42".into(),
        seafile_path: "/Uploads".into(),
        seafile_create_shareable_url: true,
        seafile_create_shareable_url_raw: true,
        seafile_share_days_to_expire: 5,
        seafile_share_password: "pass".into(),
        ..Default::default()
    };

    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let result = sharex_uploaders::upload(
        &Job::default(),
        &config,
        &file_destinations("Seafile"),
        DataKind::File,
        UploadData::from(b"seafile-bytes".to_vec()),
        "clip.png",
        &interaction,
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.url, "https://seafile.example/f/abcd1234/?raw=1");

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(reqs[0].starts_with("GET /api2/repos/repo-42/upload-link/?format=json HTTP/1.1"), "{}", reqs[0]);
    assert!(reqs[0].to_ascii_lowercase().contains("authorization: token tok-secret"), "{}", reqs[0]);
    assert!(reqs[1].starts_with("POST /seafhttp/upload-api/tok123 HTTP/1.1"), "{}", reqs[1]);
    assert!(reqs[1].contains("name=\"parent_dir\"\r\n\r\n/Uploads/\r\n"), "{}", reqs[1]);
    assert!(reqs[2].starts_with("PUT /api2/repos/repo-42/file/shared-link/ HTTP/1.1"), "{}", reqs[2]);
    assert!(reqs[2].contains("p=%2fUploads%2fclip.png") || reqs[2].contains("p=%2FUploads%2Fclip.png"), "{}", reqs[2]);
    assert!(reqs[2].contains("expire=5"), "{}", reqs[2]);
    assert!(reqs[2].contains("password=pass"), "{}", reqs[2]);

    // Missing settings fail cleanly.
    let missing = sharex_uploaders::services::seafile(&Job::default(), &UploadersConfig::default(), UploadData::from(b"x".to_vec()), "a.png");
    assert!(missing.is_error());
}

#[test]
fn immich_upload_share_link_and_url_normalization() {
    assert_eq!(sharex_uploaders::services::immich_upload_url("https://photos.example"), "https://photos.example/api/assets");
    assert_eq!(sharex_uploaders::services::immich_upload_url("https://photos.example/api/"), "https://photos.example/api/assets");
    assert_eq!(sharex_uploaders::services::immich_upload_url("https://photos.example/api/assets/"), "https://photos.example/api/assets");
    assert_eq!(sharex_uploaders::services::immich_web_url("https://photos.example/api/assets"), "https://photos.example");
    assert_eq!(sharex_uploaders::services::immich_web_url("https://photos.example/api"), "https://photos.example");

    let (address, recorded) = serve(vec![
        Reply::ok(r#"{"id":"asset-99","status":"created","duplicate":false}"#),
        Reply::ok(r#"{"key":"share-key-7"}"#),
        Reply::ok(r#"{"id":"asset-100","status":"created","duplicate":false}"#),
    ]);
    let mut config = UploadersConfig {
        immich_url: format!("{address}/api"),
        immich_api_key: "immich-secret".into(),
        immich_auto_create_shareable_link: true,
        immich_show_metadata: true,
        ..Default::default()
    };

    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let shared = sharex_uploaders::upload(
        &Job::default(),
        &config,
        &file_destinations("Immich"),
        DataKind::File,
        UploadData::from(b"photo-bytes".to_vec()),
        "photo.jpg",
        &interaction,
    );
    assert!(shared.errors.is_empty(), "{:?}", shared.errors);
    assert_eq!(shared.url, format!("{address}/share/share-key-7"));

    config.immich_auto_create_shareable_link = false;
    let direct = sharex_uploaders::services::immich(&Job::default(), &config, UploadData::from(b"photo2".to_vec()), "photo2.jpg");
    assert!(direct.errors.is_empty(), "{:?}", direct.errors);
    assert_eq!(direct.url, format!("{address}/photos/asset-100"));

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(reqs[0].starts_with("POST /api/assets HTTP/1.1"), "{}", reqs[0]);
    assert!(reqs[0].to_ascii_lowercase().contains("x-api-key: immich-secret"), "{}", reqs[0]);
    assert!(reqs[0].contains("name=\"assetData\"; filename=\"photo.jpg\""), "{}", reqs[0]);
    assert!(reqs[1].starts_with("POST /api/shared-links HTTP/1.1"), "{}", reqs[1]);
    assert!(reqs[1].contains(r#""assetIds":["asset-99"]"#), "{}", reqs[1]);
    assert!(reqs[1].contains(r#""showMetadata":true"#), "{}", reqs[1]);

    // Invalid URL / missing API key fails cleanly.
    let invalid = sharex_uploaders::services::immich(&Job::default(), &UploadersConfig::default(), UploadData::from(b"x".to_vec()), "a.jpg");
    assert!(invalid.is_error());
}
