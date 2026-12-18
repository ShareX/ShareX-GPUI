//! Integration tests for ownCloud/Nextcloud, Seafile, and Immich uploaders against a local HTTP server.

use sharex_uploaders::UploadData;
use sharex_uploaders::{DataKind, Destinations, Interaction, Job, NoInteraction, UploadersConfig};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

struct MockResponse {
    status: &'static str,
    headers: Vec<(&'static str, String)>,
    body: String,
}

impl MockResponse {
    fn ok(body: impl Into<String>) -> Self {
        Self { status: "200 OK", headers: vec![("Content-Type", "application/json".into())], body: body.into() }
    }
}

/// Serves a scripted sequence of HTTP responses and records each raw request.
fn serve_sequence(responses: Vec<MockResponse>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let store = recorded.clone();
    std::thread::spawn(move || {
        for resp in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = Vec::new();
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                head.extend_from_slice(line.as_bytes());
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).unwrap();
            head.extend(body);
            store.lock().unwrap().push(String::from_utf8_lossy(&head).into_owned());
            let mut raw = format!("HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n", resp.status, resp.body.len());
            for (k, v) in resp.headers {
                raw.push_str(&format!("{k}: {v}\r\n"));
            }
            raw.push_str("\r\n");
            raw.push_str(&resp.body);
            stream.write_all(raw.as_bytes()).unwrap();
        }
    });
    (address, recorded)
}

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
    let (address, recorded) = serve_sequence(vec![MockResponse::ok(""), MockResponse::ok(share_json)]);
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
    let (address, _) = serve_sequence(vec![MockResponse::ok(""), MockResponse::ok(share_json), MockResponse::ok("")]);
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
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let store = recorded.clone();
    let responses = vec![
        MockResponse::ok(format!("\"{upload_url}\"")),
        MockResponse::ok("ok"),
        MockResponse {
            status: "201 Created",
            headers: vec![("Location", "https://seafile.example/f/abcd1234/".into())],
            body: String::new(),
        },
    ];
    std::thread::spawn(move || {
        for resp in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = Vec::new();
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                head.extend_from_slice(line.as_bytes());
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).unwrap();
            head.extend(body);
            store.lock().unwrap().push(String::from_utf8_lossy(&head).into_owned());
            let mut raw = format!("HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n", resp.status, resp.body.len());
            for (k, v) in resp.headers {
                raw.push_str(&format!("{k}: {v}\r\n"));
            }
            raw.push_str("\r\n");
            raw.push_str(&resp.body);
            stream.write_all(raw.as_bytes()).unwrap();
        }
    });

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

    let (address, recorded) = serve_sequence(vec![
        MockResponse::ok(r#"{"id":"asset-99","status":"created","duplicate":false}"#),
        MockResponse::ok(r#"{"key":"share-key-7"}"#),
        MockResponse::ok(r#"{"id":"asset-100","status":"created","duplicate":false}"#),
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
