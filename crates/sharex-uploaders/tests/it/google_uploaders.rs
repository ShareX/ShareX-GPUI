use sharex_uploaders::UploadData;
use serde_json::json;
use sharex_uploaders::config::{GoogleDriveSharedDrive, UploadersConfig};
use sharex_uploaders::gcs;
use sharex_uploaders::google_drive::{self, GoogleDrivePermissionRole, GoogleDrivePermissionType};
use sharex_uploaders::http::{Job, Progress};
use sharex_uploaders::instances::{self, DestinationInstance, PremadeFileType};
use sharex_uploaders::oauth::{OAuth2Info, OAuth2Token};
use sharex_uploaders::{NoInteraction, upload_file_to};
use crate::support::serve_sequence;
use std::sync::{Arc, Mutex};

fn valid_oauth(access_token: &str, refresh_token: &str, expire_date: &str) -> OAuth2Info {
    OAuth2Info {
        client_id: "google-client-id".into(),
        client_secret: "google-client-secret".into(),
        token: Some(OAuth2Token {
            access_token: access_token.into(),
            refresh_token: refresh_token.into(),
            expires_in: 3600,
            token_type: Some("Bearer".into()),
            scope: Some(String::new()),
            expire_date: Some(expire_date.into()),
        }),
        proof: None,
        legacy_proof: None,
        secret_ref: None,
    }
}

#[test]
fn google_drive_metadata_and_direct_link_helpers() {
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&google_drive::get_metadata("shot.png", "", "")).unwrap(),
        json!({ "name": "shot.png" })
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&google_drive::get_metadata("shot.png", "folder-1", "")).unwrap(),
        json!({ "name": "shot.png", "driveId": "", "parents": ["folder-1"] })
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&google_drive::get_metadata("shot.png", "", "drive-9")).unwrap(),
        json!({ "name": "shot.png", "driveId": "drive-9", "parents": ["drive-9"] })
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&google_drive::get_metadata("shot.png", "folder-2", "drive-9")).unwrap(),
        json!({ "name": "shot.png", "driveId": "drive-9", "parents": ["folder-2"] })
    );

    assert_eq!(
        google_drive::direct_link_url("https://drive.google.com/uc?id=file123&export=download"),
        "https://drive.google.com/uc?id=file123"
    );
    assert_eq!(
        google_drive::direct_link_url("https://drive.google.com/uc?export=download"),
        "https://drive.google.com/uc"
    );
    assert_eq!(google_drive::direct_link_url(""), "");
}

#[test]
fn google_drive_upload_permissions_direct_link_and_token_refresh() {
    let (base, recorded) = serve_sequence(vec![
        // 1. Public upload -> file upload + permissions POST
        (
            "200 OK",
            r#"{"id":"file-1","webViewLink":"https://drive.google.com/file/d/file-1/view","webContentLink":"https://drive.google.com/uc?id=file-1&export=download"}"#,
        ),
        ("200 OK", r#"{"id":"anyoneWithLink","type":"anyone","role":"reader"}"#),
        // 2. Expired token refresh + private direct-link upload in folder + shared drive
        ("200 OK", r#"{"access_token":"gd-tok-refreshed","expires_in":3600,"token_type":"Bearer"}"#),
        (
            "200 OK",
            r#"{"id":"file-2","webViewLink":"https://drive.google.com/file/d/file-2/view","webContentLink":"https://drive.google.com/uc?id=file-2&export=download"}"#,
        ),
    ]);

    let mut auth = valid_oauth("gd-tok-1", "gd-ref-1", "2099-01-01T00:00:00Z");
    let cfg = UploadersConfig {
        google_drive_is_public: true,
        google_drive_direct_link: false,
        ..Default::default()
    };

    let progress_events = Arc::new(Mutex::new(Vec::<Progress>::new()));
    let events_clone = progress_events.clone();
    let job = Job {
        progress: Some(Arc::new(move |p| events_clone.lock().unwrap().push(p))),
        ..Default::default()
    };
    let payload: Arc<[u8]> = Arc::from(b"PNGDATA".to_vec());
    let res1 = google_drive::upload_at(&job, &cfg, Some(&mut auth), UploadData::from(payload.clone()), "shot.png", &base);
    assert!(res1.is_success && res1.errors.is_empty(), "{:?}", res1.errors);
    assert_eq!(res1.url, "https://drive.google.com/file/d/file-1/view");
    let events = progress_events.lock().unwrap();
    assert!(!events.is_empty());
    assert_eq!(events.last().unwrap().position, payload.len() as u64);
    assert_eq!(events.last().unwrap().length, payload.len() as u64);

    // Expire token and test refresh + folder/shared-drive + direct link without SetPermissions.
    auth.token.as_mut().unwrap().expire_date = Some("2020-01-01T00:00:00Z".into());
    let cfg2 = UploadersConfig {
        google_drive_is_public: false,
        google_drive_direct_link: true,
        google_drive_use_folder: true,
        google_drive_folder_id: "folder-abc".into(),
        google_drive_selected_drive: GoogleDriveSharedDrive {
            id: "drive-xyz".into(),
            name: "Team Drive".into(),
        },
        ..Default::default()
    };
    let res2 = google_drive::upload_at(&Job::default(), &cfg2, Some(&mut auth), UploadData::from(b"HELLO".to_vec()), "note.txt", &base);
    assert!(res2.is_success && res2.errors.is_empty(), "{:?}", res2.errors);
    assert_eq!(res2.url, "https://drive.google.com/uc?id=file-2");
    assert_eq!(auth.token.as_ref().unwrap().access_token, "gd-tok-refreshed");
    assert_eq!(auth.token.as_ref().unwrap().refresh_token, "gd-ref-1");

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 4);
    assert!(
        reqs[0].starts_with("POST /upload/drive/v3/files?uploadType=multipart&fields=id,webViewLink,webContentLink&supportsAllDrives=true HTTP/1.1"),
        "{}",
        reqs[0]
    );
    assert!(reqs[0].contains("Authorization: Bearer gd-tok-1"), "{}", reqs[0]);
    assert!(reqs[0].contains("multipart/related; boundary="), "{}", reqs[0]);
    assert!(reqs[0].contains("Content-Type: application/json; charset=UTF-8\r\n\r\n{\"name\":\"shot.png\"}"), "{}", reqs[0]);
    assert!(reqs[0].contains("Content-Type: image/png\r\n\r\nPNGDATA\r\n"), "{}", reqs[0]);

    assert!(reqs[1].starts_with("POST /drive/v3/files/file-1/permissions?supportsAllDrives=true HTTP/1.1"), "{}", reqs[1]);
    assert!(reqs[1].contains("\"role\":\"reader\"") && reqs[1].contains("\"type\":\"anyone\""), "{}", reqs[1]);

    assert!(reqs[2].starts_with("POST /token HTTP/1.1"), "{}", reqs[2]);
    assert!(reqs[2].contains("grant_type=refresh_token") && reqs[2].contains("refresh_token=gd-ref-1"), "{}", reqs[2]);

    assert!(reqs[3].contains("Authorization: Bearer gd-tok-refreshed"), "{}", reqs[3]);
    assert!(reqs[3].contains("\"driveId\":\"drive-xyz\"") && reqs[3].contains("\"parents\":[\"folder-abc\"]"), "{}", reqs[3]);
    assert!(reqs[3].contains("Content-Type: text/plain\r\n\r\nHELLO\r\n"), "{}", reqs[3]);
}

#[test]
fn google_drive_folders_drives_pagination_and_missing_auth() {
    let (base, recorded) = serve_sequence(vec![
        // Folders page 1 & page 2
        ("200 OK", r#"{"files":[{"id":"f1","name":"Screenshots"}],"nextPageToken":"page-2"}"#),
        ("200 OK", r#"{"files":[{"id":"f2","name":"Docs"}]}"#),
        // Drives page 1 & page 2
        ("200 OK", r#"{"drives":[{"id":"d1","name":"Shared A"}],"nextPageToken":"d-page-2"}"#),
        ("200 OK", r#"{"drives":[{"id":"d2","name":"Shared B"}]}"#),
        // Explicit set_permissions_at
        ("200 OK", r#"{"id":"perm-1"}"#),
    ]);

    let mut auth = valid_oauth("gd-tok", "gd-ref", "2099-01-01T00:00:00Z");
    let mut errors = Vec::new();

    let folders = google_drive::get_folders_at(&Job::default(), &mut errors, &mut auth, "d1", false, true, &base).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(folders.len(), 2);
    assert_eq!(folders[0].id, "f1");
    assert_eq!(folders[1].name, "Docs");

    let drives = google_drive::get_drives_at(&Job::default(), &mut errors, &mut auth, &base).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(drives.len(), 2);
    assert_eq!(drives[0].id, "d1");
    assert_eq!(drives[1].name, "Shared B");

    assert!(google_drive::set_permissions_at(
        &Job::default(),
        &mut errors,
        &mut auth,
        "f1",
        GoogleDrivePermissionRole::Reader,
        GoogleDrivePermissionType::Anyone,
        false,
        &base
    ));

    let reqs = recorded.lock().unwrap();
    assert!(reqs[0].contains("GET /drive/v3/files?") && reqs[0].contains("driveId=d1") && reqs[0].contains("corpora=drive"), "{}", reqs[0]);
    assert!(reqs[1].contains("pageToken=page-2"), "{}", reqs[1]);
    assert!(reqs[2].starts_with("GET /drive/v3/drives?pageToken HTTP/1.1"), "{}", reqs[2]);
    assert!(reqs[3].contains("pageToken=d-page-2"), "{}", reqs[3]);

    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    let missing = upload_file_to(&Job::default(), &UploadersConfig::default(), "GoogleDrive", UploadData::from(b"x".to_vec()), "a.png", &interaction);
    assert!(!missing.is_success && missing.is_error());
}

#[test]
fn gcs_path_extension_stripping_and_url_generation() {
    let cfg = UploadersConfig {
        google_cloud_storage_bucket: "my-bucket".into(),
        google_cloud_storage_object_prefix: "/uploads/static/".into(),
        google_cloud_storage_remove_extension_image: true,
        google_cloud_storage_remove_extension_text: true,
        google_cloud_storage_remove_extension_video: false,
        ..Default::default()
    };

    assert_eq!(gcs::get_upload_path(&cfg, "shot.png"), "uploads/static/shot");
    assert_eq!(gcs::get_upload_path(&cfg, "notes.txt"), "uploads/static/notes");
    assert_eq!(gcs::get_upload_path(&cfg, "clip.mp4"), "uploads/static/clip.mp4");

    assert_eq!(
        gcs::generate_url("my-bucket", "", "uploads/my shot.png"),
        "https://storage.googleapis.com/my-bucket/uploads/my%20shot.png"
    );
    assert_eq!(
        gcs::generate_url("my-bucket", "cdn.example.com", "uploads/my shot.png"),
        "https://cdn.example.com/uploads/my%20shot.png"
    );
    assert_eq!(
        gcs::generate_url("my-bucket", "http://cdn.example.com/", "/uploads/shot.png"),
        "http://cdn.example.com/uploads/shot.png"
    );
    assert_eq!(gcs::generate_url("", "cdn.example.com", "a.png"), "");
    assert_eq!(gcs::get_preview_url(&cfg), "https://storage.googleapis.com/my-bucket/uploads/static/example");
}

#[test]
fn gcs_upload_acl_custom_domain_and_token_refresh() {
    let (base, recorded) = serve_sequence(vec![
        // 1. Public ACL upload
        ("200 OK", r#"{"name":"static/shot.png"}"#),
        // 2. Expired token refresh + private upload with custom domain & extension removal
        ("200 OK", r#"{"access_token":"gcs-tok-2","expires_in":3600,"token_type":"Bearer"}"#),
        ("200 OK", r#"{"name":"static/my shot"}"#),
    ]);

    let mut auth = valid_oauth("gcs-tok-1", "gcs-ref-1", "2099-01-01T00:00:00Z");
    let cfg = UploadersConfig {
        google_cloud_storage_bucket: "sharex-bucket".into(),
        google_cloud_storage_object_prefix: "static".into(),
        google_cloud_storage_set_public_acl: true,
        ..Default::default()
    };
    let res1 = gcs::upload_at(&Job::default(), &cfg, Some(&mut auth), UploadData::from(b"PNG".to_vec()), "shot.png", &base);
    assert!(res1.is_success && res1.errors.is_empty(), "{:?}", res1.errors);
    assert_eq!(res1.url, "https://storage.googleapis.com/sharex-bucket/static/shot.png");

    // Second upload: expired token + custom domain + no ACL + remove image extension
    auth.token.as_mut().unwrap().expire_date = Some("2020-01-01T00:00:00Z".into());
    let cfg2 = UploadersConfig {
        google_cloud_storage_bucket: "sharex-bucket".into(),
        google_cloud_storage_domain: "files.example.org".into(),
        google_cloud_storage_object_prefix: "static".into(),
        google_cloud_storage_remove_extension_image: true,
        google_cloud_storage_set_public_acl: false,
        ..Default::default()
    };
    let res2 = gcs::upload_at(&Job::default(), &cfg2, Some(&mut auth), UploadData::from(b"PNG2".to_vec()), "my shot.png", &base);
    assert!(res2.is_success && res2.errors.is_empty(), "{:?}", res2.errors);
    assert_eq!(res2.url, "https://files.example.org/static/my%20shot");
    assert_eq!(auth.token.as_ref().unwrap().access_token, "gcs-tok-2");

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(reqs[0].starts_with("POST /upload/storage/v1/b/sharex-bucket/o?uploadType=multipart&fields=name HTTP/1.1"), "{}", reqs[0]);
    assert!(reqs[0].contains("Authorization: Bearer gcs-tok-1"), "{}", reqs[0]);
    assert!(reqs[0].contains("multipart/related; boundary="), "{}", reqs[0]);
    assert!(
        reqs[0].contains(r#"{"name":"static/shot.png","acl":[{"entity":"allUsers","role":"READER"}]}"#),
        "{}",
        reqs[0]
    );
    assert!(reqs[0].contains("Content-Type: image/png\r\n\r\nPNG\r\n"), "{}", reqs[0]);

    assert!(reqs[1].starts_with("POST /token HTTP/1.1"), "{}", reqs[1]);
    assert!(reqs[2].contains(r#"{"name":"static/my shot"}"#), "{}", reqs[2]);
    assert!(!reqs[2].contains("allUsers"), "{}", reqs[2]);

    // Missing bucket & missing credentials via upload_file_to dispatch
    let no_bucket = gcs::upload_at(&Job::default(), &UploadersConfig::default(), Some(&mut auth), UploadData::from(b"x".to_vec()), "a.png", &base);
    assert!(!no_bucket.is_success && no_bucket.is_error());

    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    let missing = upload_file_to(&Job::default(), &UploadersConfig::default(), "GoogleCloudStorage", UploadData::from(b"x".to_vec()), "a.png", &interaction);
    assert!(!missing.is_success && missing.is_error());
}

#[test]
fn instances_snapshot_and_overlay_preserve_google_oauth_secrets() {
    let base_cfg = UploadersConfig {
        google_drive_oauth2_info: Some(valid_oauth("drive-secret-tok", "drive-ref", "2099-01-01T00:00:00Z")),
        google_drive_is_public: false,
        google_drive_direct_link: true,
        google_drive_use_folder: true,
        google_drive_folder_id: "fld-base".into(),
        google_cloud_storage_oauth2_info: Some(valid_oauth("gcs-secret-tok", "gcs-ref", "2099-01-01T00:00:00Z")),
        google_cloud_storage_bucket: "bucket-base".into(),
        google_cloud_storage_set_public_acl: false,
        ..Default::default()
    };

    let gd_snap = instances::snapshot_settings_from_config("GoogleDrive", &base_cfg);
    assert_eq!(gd_snap["GoogleDriveIsPublic"], false);
    assert_eq!(gd_snap["GoogleDriveDirectLink"], true);
    assert_eq!(gd_snap["GoogleDriveFolderID"], "fld-base");

    let gcs_snap = instances::snapshot_settings_from_config("GoogleCloudStorage", &base_cfg);
    assert_eq!(gcs_snap["GoogleCloudStorageBucket"], "bucket-base");
    assert_eq!(gcs_snap["GoogleCloudStorageSetPublicACL"], false);

    let gd_inst = DestinationInstance {
        id: "inst-gd".into(),
        name: "Drive Work".into(),
        uploader: "GoogleDrive".into(),
        settings: json!({
            "GoogleDriveIsPublic": true,
            "GoogleDriveFolderID": "fld-override",
        }),
        accepts: PremadeFileType::ALL.to_vec(),
        secret_ref: None,
    };
    let (merged_gd, _) = instances::apply_instance_to_config(&base_cfg, &gd_inst);
    assert!(merged_gd.google_drive_is_public);
    assert_eq!(merged_gd.google_drive_folder_id, "fld-override");
    assert_eq!(
        merged_gd.google_drive_oauth2_info.as_ref().unwrap().token.as_ref().unwrap().access_token,
        "drive-secret-tok"
    );

    let gcs_inst = DestinationInstance {
        id: "inst-gcs".into(),
        name: "GCS Media".into(),
        uploader: "GoogleCloudStorage".into(),
        settings: json!({
            "GoogleCloudStorageBucket": "bucket-override",
            "GoogleCloudStorageSetPublicACL": true,
        }),
        accepts: PremadeFileType::ALL.to_vec(),
        secret_ref: None,
    };
    let (merged_gcs, _) = instances::apply_instance_to_config(&base_cfg, &gcs_inst);
    assert_eq!(merged_gcs.google_cloud_storage_bucket, "bucket-override");
    assert!(merged_gcs.google_cloud_storage_set_public_acl);
    assert_eq!(
        merged_gcs.google_cloud_storage_oauth2_info.as_ref().unwrap().token.as_ref().unwrap().access_token,
        "gcs-secret-tok"
    );
}
