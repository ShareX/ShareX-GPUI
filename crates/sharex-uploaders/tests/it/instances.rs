use sharex_uploaders::UploadData;
use serde_json::json;
use sharex_core::settings::{ApplicationConfig, HotkeySettings, HotkeysConfig, TaskRouteOverride};
use sharex_uploaders::config::{AmazonS3Settings, LocalhostAccount, UploadersConfig};
use sharex_uploaders::custom::{CustomUploaderBody, CustomUploaderDestinationType, CustomUploaderItem};
use sharex_uploaders::instances::{self, FileTypeRef, PremadeFileType, migrate_from_legacy};
use sharex_uploaders::oauth::secrets::{MemorySecretStore, SecretStore};
use sharex_uploaders::routes::{
    FileTypeRouteTable, RouteOutcome, RouteSource, resolve_upload_route_for_task,
    upload_with_routes_for_task_with_secrets,
};
use sharex_uploaders::{DataKind, Destinations, Job, NoInteraction};
use std::collections::HashSet;
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

fn default_dests() -> Destinations {
    Destinations {
        image: "Imgur".into(),
        image_file: "Dropbox".into(),
        text: "Hastebin".into(),
        text_file: "Dropbox".into(),
        file: "Dropbox".into(),
        url_shortener: "Isgd".into(),
    }
}

fn serve_once(status: &'static str, body: &'static str) -> (String, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(String::new()));
    let rec = recorded.clone();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let mut content_length = None;
        let mut header_end = None;
        loop {
            let n = stream.read(&mut tmp).unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if header_end.is_none()
                && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
            {
                header_end = Some(pos + 4);
                let head = String::from_utf8_lossy(&buf[..pos]);
                for line in head.lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_length = v.trim().parse::<usize>().ok();
                    }
                }
            }
            if let Some(end) = header_end
                && buf.len() >= end + content_length.unwrap_or(0)
            {
                break;
            }
        }
        *rec.lock().unwrap() = String::from_utf8_lossy(&buf).into_owned();
        let reply = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        let _ = stream.write_all(reply.as_bytes());
    });
    (format!("http://{addr}"), recorded)
}

#[test]
fn premade_file_types_are_non_overlapping_and_cover_ogg_and_ogv() {
    let mut seen = HashSet::new();
    for ft in [
        PremadeFileType::Images,
        PremadeFileType::Videos,
        PremadeFileType::Audio,
        PremadeFileType::Text,
        PremadeFileType::Documents,
        PremadeFileType::Archives,
    ] {
        for &ext in ft.extensions() {
            let low = ext.to_ascii_lowercase();
            assert!(seen.insert(low.clone()), "duplicate extension '{low}' in premade types");
        }
    }
    assert_eq!(PremadeFileType::from_extension("ogg"), PremadeFileType::Audio);
    assert_eq!(PremadeFileType::from_extension("ogv"), PremadeFileType::Videos);
    assert_eq!(PremadeFileType::from_extension("TAR.GZ"), PremadeFileType::Archives);
    assert_eq!(PremadeFileType::from_extension("unknown_ext"), PremadeFileType::OtherFiles);
}

#[test]
fn issue_8868_scenarios_a_b_c_and_task_overrides() {
    let cfg = UploadersConfig::default();
    let dests = default_dests();
    let mut table = FileTypeRouteTable::default();

    let imgur = table.add_instance("Imgur", "Imgur", json!({}), None).unwrap();
    let jpg_host = table
        .add_instance(
            "JPG Host",
            "CustomUploader",
            serde_json::to_value(CustomUploaderItem {
                name: "JPG Host".into(),
                destination_type: CustomUploaderDestinationType::ImageUploader,
                ..Default::default()
            })
            .unwrap(),
            None,
        )
        .unwrap();
    let s3_media = table.add_instance("S3 Media", "AmazonS3", json!({}), None).unwrap();
    let r2_videos = table.add_instance("R2 Videos", "AmazonS3", json!({}), None).unwrap();
    let dropbox = table.add_instance("Dropbox", "Dropbox", json!({}), None).unwrap();

    // Compatibility check (#8868 §4 / R008 §7 criterion 2): Imgur is NEVER offered for Videos or OtherFiles.
    let video_compat = table.compatible_instances_for(&FileTypeRef::Premade(PremadeFileType::Videos));
    assert!(!video_compat.iter().any(|i| i.id == imgur.id));
    assert!(video_compat.iter().any(|i| i.id == r2_videos.id));
    assert!(table.set_destination_route(FileTypeRef::Premade(PremadeFileType::Videos), &imgur.id).is_err());

    // Custom file types PNG and JPG (duplicate extension rejected naming the conflicting type).
    let png_type = table.add_custom_file_type("PNG", &["png"]).unwrap();
    let jpg_type = table.add_custom_file_type("JPG", &["jpg", "jpeg"]).unwrap();
    let dup_err = table.add_custom_file_type("MorePNG", &["PNG"]).unwrap_err();
    assert!(dup_err.contains("PNG"), "{dup_err}");

    // Scenario A: PNG -> Imgur, JPG -> JPG Host, Videos -> Dropbox, Other files -> S3 Media.
    table.set_destination_route(FileTypeRef::Custom(png_type.id.clone()), &imgur.id).unwrap();
    table.set_destination_route(FileTypeRef::Custom(jpg_type.id.clone()), &jpg_host.id).unwrap();
    table.set_destination_route(FileTypeRef::Premade(PremadeFileType::Videos), &dropbox.id).unwrap();
    table.set_destination_route(FileTypeRef::Premade(PremadeFileType::OtherFiles), &s3_media.id).unwrap();

    let pick = |tbl: &FileTypeRouteTable, name: &str, overrides: &[TaskRouteOverride]| {
        let RouteOutcome::Resolved(r) =
            resolve_upload_route_for_task(&cfg, &dests, tbl, overrides, &[], None, DataKind::File, name)
        else {
            panic!("expected resolved for {name}");
        };
        r
    };
    assert_eq!(pick(&table, "screenshot.PNG", &[]).target.display_name(), "Imgur");
    assert_eq!(pick(&table, "photo.jpeg", &[]).target.display_name(), "JPG Host");
    assert_eq!(pick(&table, "clip.mp4", &[]).target.display_name(), "Dropbox");
    assert_eq!(pick(&table, "archive.tar.gz", &[]).target.display_name(), "S3 Media");
    assert_eq!(pick(&table, "noext", &[]).target.display_name(), "S3 Media");

    // Per-task / hotkey override (#8868 §6): Screen Recording overrides ONLY Videos -> R2 Videos,
    // inherits PNG -> Imgur and Other files -> S3 Media; `None` explicitly means "Use default".
    let screen_rec_overrides = vec![
        TaskRouteOverride {
            file_type: FileTypeRef::Premade(PremadeFileType::Videos).to_key(),
            instance_id: Some(r2_videos.id.clone()),
        },
        TaskRouteOverride {
            file_type: FileTypeRef::Custom(png_type.id.clone()).to_key(),
            instance_id: None, // Use default
        },
    ];
    let vid_res = pick(&table, "recording.mp4", &screen_rec_overrides);
    assert_eq!(vid_res.target.display_name(), "R2 Videos");
    assert_eq!(vid_res.source, RouteSource::TaskOverride { file_type: "Videos".into() });
    assert_eq!(pick(&table, "shot.png", &screen_rec_overrides).target.display_name(), "Imgur");
    assert_eq!(pick(&table, "data.bin", &screen_rec_overrides).target.display_name(), "S3 Media");

    // R008 §3.8 history tags capture route, instance ID, instance name, and source.
    let tags = vid_res.history_tags();
    assert!(tags.iter().any(|(k, v)| k == "RouteFileType" && v == "Videos"));
    assert!(tags.iter().any(|(k, v)| k == "RouteInstanceId" && v == &r2_videos.id));
    assert!(tags.iter().any(|(k, v)| k == "RouteInstanceName" && v == "R2 Videos"));
    assert!(tags.iter().any(|(k, v)| k == "RouteSource" && v == "task_override"));

    // Scenario B: Images -> S3 Media, Videos -> R2 Videos, Other files -> Dropbox.
    table.remove_destination_route(&FileTypeRef::Custom(png_type.id)).unwrap();
    table.remove_destination_route(&FileTypeRef::Custom(jpg_type.id)).unwrap();
    table.set_destination_route(FileTypeRef::Premade(PremadeFileType::Images), &s3_media.id).unwrap();
    table.set_destination_route(FileTypeRef::Premade(PremadeFileType::Videos), &r2_videos.id).unwrap();
    table.set_destination_route(FileTypeRef::Premade(PremadeFileType::OtherFiles), &dropbox.id).unwrap();
    assert_eq!(pick(&table, "shot.png", &[]).target.display_name(), "S3 Media");
    assert_eq!(pick(&table, "movie.mkv", &[]).target.display_name(), "R2 Videos");
    assert_eq!(pick(&table, "doc.pdf", &[]).target.display_name(), "Dropbox");

    // Permanent OtherFiles route cannot be removed (#8868 §3).
    assert!(table.remove_destination_route(&FileTypeRef::Premade(PremadeFileType::OtherFiles)).is_err());
}

#[test]
fn duplicate_instances_upload_independently_and_clone_or_delete_secrets() {
    let (s3_url_1, rec_1) = serve_once("200 OK", "");
    let (s3_url_2, rec_2) = serve_once("200 OK", "");
    let cfg = UploadersConfig::default();
    let dests = default_dests();
    let secrets = MemorySecretStore::new();
    let mut table = FileTypeRouteTable::default();

    let s3_media_settings = AmazonS3Settings {
        access_key_id: Some("AK1".into()),
        secret_access_key: Some("SEC1".into()),
        endpoint: Some(s3_url_1),
        region: Some("us-east-1".into()),
        use_path_style: true,
        bucket: Some("media-bucket".into()),
        object_prefix: Some("img".into()),
        set_public_acl: false,
        ..Default::default()
    };
    let mut s3_media = table
        .add_instance("S3 Media", "AmazonS3", serde_json::to_value(&s3_media_settings).unwrap(), None)
        .unwrap();
    // Attach secret to S3 Media so duplicate copies it and remove deletes it.
    let orig_secret_key = format!("instance:amazons3:{}", s3_media.id);
    secrets.set(&orig_secret_key, r#"{"SecretAccessKey":"s3-secret-1"}"#).unwrap();
    table.instances[0].secret_ref = Some(orig_secret_key.clone());
    s3_media.secret_ref = Some(orig_secret_key.clone());

    // Duplicate into "S3 Backups" and point it to a completely different bucket & endpoint!
    let backups = table.duplicate_instance(&s3_media.id, Some("S3 Backups"), Some(&secrets)).unwrap();
    assert_ne!(backups.id, s3_media.id);
    assert!(backups.secret_ref.is_some());
    assert_ne!(backups.secret_ref, s3_media.secret_ref);
    assert_eq!(secrets.get(backups.secret_ref.as_deref().unwrap()).unwrap().as_deref(), Some(r#"{"SecretAccessKey":"s3-secret-1"}"#));

    let s3_backup_settings = AmazonS3Settings {
        endpoint: Some(s3_url_2),
        bucket: Some("backup-bucket".into()),
        object_prefix: Some("bak".into()),
        ..s3_media_settings
    };
    table.instances[1].settings = serde_json::to_value(&s3_backup_settings).unwrap();

    // Route Images -> S3 Media, OtherFiles -> S3 Backups.
    table.set_destination_route(FileTypeRef::Premade(PremadeFileType::Images), &s3_media.id).unwrap();
    table.set_destination_route(FileTypeRef::Premade(PremadeFileType::OtherFiles), &backups.id).unwrap();

    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    let r_img = upload_with_routes_for_task_with_secrets(
        &Job::default(),
        &cfg,
        &dests,
        &table,
        Some(&secrets),
        &[],
        &[],
        None,
        DataKind::Image,
        UploadData::from(b"PNG".to_vec()),
        "pic.png",
        &interaction,
    );
    assert!(r_img.is_success, "errors: {:?}", r_img.errors);
    let r_bak = upload_with_routes_for_task_with_secrets(
        &Job::default(),
        &cfg,
        &dests,
        &table,
        Some(&secrets),
        &[],
        &[],
        None,
        DataKind::File,
        UploadData::from(b"BIN".to_vec()),
        "dump.bin",
        &interaction,
    );
    assert!(r_bak.is_success, "errors: {:?}", r_bak.errors);

    assert!(rec_1.lock().unwrap().starts_with("PUT /media-bucket/img/pic.png HTTP/1.1"));
    assert!(rec_2.lock().unwrap().starts_with("PUT /backup-bucket/bak/dump.bin HTTP/1.1"));

    // Removing an in-use instance without a replacement is refused; providing a replacement succeeds and deletes its secret!
    assert!(table.remove_instance(&s3_media.id, None, Some(&secrets)).is_err());
    table.remove_instance(&s3_media.id, Some(&backups.id), Some(&secrets)).unwrap();
    assert_eq!(secrets.get(&orig_secret_key).unwrap(), None);
    assert_eq!(table.routes.iter().find(|r| r.file_type == FileTypeRef::Premade(PremadeFileType::Images)).unwrap().instance_id, backups.id);

    // Narrowing accepts is allowed; widening past uploader max is refused.
    let imgur = table.add_instance("Imgur", "Imgur", json!({}), None).unwrap();
    assert!(table.set_instance_accepts(&imgur.id, vec![PremadeFileType::Images, PremadeFileType::Videos]).is_err());
    table.set_instance_accepts(&backups.id, vec![PremadeFileType::Archives, PremadeFileType::OtherFiles]).unwrap();
    assert_eq!(table.instance_by_id(&backups.id).unwrap().accepts, vec![PremadeFileType::Archives, PremadeFileType::OtherFiles]);
}

#[test]
fn legacy_migration_preserves_exact_routing_and_keeps_legacy_json_compatible() {
    // Load the real legacy UploadersConfig.json fixture and verify migration never breaks round-trip compatibility.
    let legacy_raw = include_str!("../fixtures/UploadersConfig.json");
    let mut uploaders: UploadersConfig = serde_json::from_str(legacy_raw.trim_start_matches('\u{feff}')).unwrap();
    uploaders.custom_uploaders_list.push(CustomUploaderItem {
        name: "My Custom Image".into(),
        destination_type: CustomUploaderDestinationType::ImageUploader,
        body: CustomUploaderBody::MultipartFormData,
        request_url: "https://img.example/up".into(),
        ..Default::default()
    });
    uploaders.custom_uploaders_list.push(CustomUploaderItem {
        name: "My Custom Docs".into(),
        destination_type: CustomUploaderDestinationType::FileUploader,
        request_url: "https://docs.example/up".into(),
        ..Default::default()
    });
    uploaders.custom_image_uploader_selected = 0;
    uploaders.custom_file_uploader_selected = 1;
    uploaders.localhost_account_list.push(LocalhostAccount { name: Some("LAN Share".into()), ..Default::default() });
    uploaders.localhost_selected_files = 0;

    let mut app = ApplicationConfig::default();
    app.default_task_settings.image_destination = "CustomImageUploader".into();
    app.default_task_settings.text_destination = "Gist".into();
    app.default_task_settings.file_destination = "CustomFileUploader".into();

    let mut hotkeys = HotkeysConfig::default();
    let mut hk = HotkeySettings::default();
    hk.task_settings.use_default_destinations = false;
    hk.task_settings.file_destination = "AmazonS3".into();
    // Also test an out-of-bounds custom uploader override to confirm migration reports it instead of panicking.
    let mut bad_hk = HotkeySettings::default();
    bad_hk.task_settings.use_default_destinations = false;
    bad_hk.task_settings.override_custom_uploader = true;
    bad_hk.task_settings.custom_uploader_index = 99;
    bad_hk.task_settings.image_destination = "CustomImageUploader".into();
    hotkeys.hotkeys = vec![hk, bad_hk];

    let migrated = migrate_from_legacy(&app, &hotkeys, &uploaders);
    assert!(!migrated.report.created_instances.is_empty());
    assert_eq!(migrated.report.created_routes.len(), 3);
    assert!(!migrated.report.unmapped.is_empty(), "expected out-of-bounds index in unmapped report");
    assert_eq!(migrated.hotkey_route_overrides.len(), 2);

    // Verify zero Videos route was created (videos fall to Other files identically to ShareX 18).
    assert!(!migrated.table.routes.iter().any(|r| r.file_type == FileTypeRef::Premade(PremadeFileType::Videos)));

    let dests = default_dests();
    let RouteOutcome::Resolved(img) =
        resolve_upload_route_for_task(&uploaders, &dests, &migrated.table, &[], &[], None, DataKind::Image, "shot.png")
    else {
        panic!("expected resolved");
    };
    assert_eq!(img.target.display_name(), "My Custom Image");

    let RouteOutcome::Resolved(txt) =
        resolve_upload_route_for_task(&uploaders, &dests, &migrated.table, &[], &[], None, DataKind::Text, "note.txt")
    else {
        panic!("expected resolved");
    };
    assert_eq!(txt.target.display_name(), "GitHub Gist");

    let RouteOutcome::Resolved(vid) =
        resolve_upload_route_for_task(&uploaders, &dests, &migrated.table, &[], &[], None, DataKind::File, "clip.mp4")
    else {
        panic!("expected resolved");
    };
    assert_eq!(vid.target.display_name(), "My Custom Docs");

    // Hotkey #0 overrides OtherFiles -> Amazon S3.
    let RouteOutcome::Resolved(hk_vid) = resolve_upload_route_for_task(
        &uploaders,
        &dests,
        &migrated.table,
        &migrated.hotkey_route_overrides[0].1,
        &[],
        None,
        DataKind::File,
        "clip.mp4",
    ) else {
        panic!("expected resolved");
    };
    assert_eq!(hk_vid.target.display_name(), "Amazon S3");

    // Verify FileTypeRouteTable round-trips byte-for-byte on JSON save/reload (R008 §7 criterion 10).
    let json1 = serde_json::to_string_pretty(&migrated.table).unwrap();
    let reloaded: FileTypeRouteTable = serde_json::from_str(&json1).unwrap();
    let json2 = serde_json::to_string_pretty(&reloaded).unwrap();
    assert_eq!(json1, json2);

    // Verify default TaskSettings serializes WITHOUT `RouteOverrides` so legacy ApplicationConfig.json stays unchanged.
    let task_json = serde_json::to_string(&app.default_task_settings).unwrap();
    assert!(!task_json.contains("RouteOverrides"), "{task_json}");

    // Verify multi-part extension in custom file type is kept when renaming.
    let mut t2 = migrated.table.clone();
    let tar_type = t2.add_custom_file_type("Tarballs", &["tar.gz", "tar.xz"]).unwrap();
    assert_eq!(tar_type.kind(), vec![PremadeFileType::Archives]);
    assert_eq!(t2.extension_to_keep("/tmp/backup.TAR.GZ"), "TAR.GZ");

    let _ = instances::snapshot_settings_from_config("AmazonS3", &uploaders);
}
