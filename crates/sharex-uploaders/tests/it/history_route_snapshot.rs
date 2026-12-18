//! R008 §3.3 / §3.8: the History snapshot (host and Route* tags) describes the destination that actually received
//! the file, also after the per-upload picker swapped it.

use sharex_uploaders::UploadData;
use serde_json::json;
use sharex_uploaders::config::{AmazonS3Settings, UploadersConfig};
use sharex_uploaders::custom::InstancePickerPrompt;
use sharex_uploaders::instances::{FileTypeRef, PremadeFileType};
use sharex_uploaders::oauth::secrets::MemorySecretStore;
use sharex_uploaders::routes::{FileTypeRouteTable, RouteSource, RoutedUpload, upload_routed_for_task_with_secrets};
use sharex_uploaders::{DataKind, Destinations, Interaction, Job, NoInteraction};
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

fn dests() -> Destinations {
    Destinations { image: "Imgur".into(), image_file: "Dropbox".into(), text: "Hastebin".into(), text_file: "Dropbox".into(), file: "Dropbox".into(), url_shortener: "Isgd".into() }
}

/// A one-shot S3-style mock server; returns its endpoint, the first request received and the listener.
fn serve_once() -> (String, Arc<Mutex<String>>, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(String::new()));
    let rec = recorded.clone();
    let accept = listener.try_clone().unwrap();
    thread::spawn(move || {
        let Ok((mut stream, _)) = accept.accept() else { return };
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        while let Ok(n) = stream.read(&mut tmp) {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            // Up to the end of the body: closing with part of the request unread makes Windows reset the connection,
            // and the client then fails to read the reply (os error 10054).
            if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                let length = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                if buf.len() >= end + 4 + length {
                    break;
                }
            }
        }
        *rec.lock().unwrap() = String::from_utf8_lossy(&buf).into_owned();
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    });
    (format!("http://{addr}"), recorded, listener)
}

struct Picker(Option<String>);

impl Interaction for Picker {
    fn pick_instance(&self, _: &InstancePickerPrompt) -> Option<String> {
        self.0.clone()
    }
}

fn s3_config(endpoint: &str) -> UploadersConfig {
    let mut cfg = UploadersConfig::default();
    cfg.amazon_s3_settings = AmazonS3Settings {
        access_key_id: Some("AK".into()),
        secret_access_key: Some("S3-SECRET-VALUE".into()),
        endpoint: Some(endpoint.into()),
        region: Some("us-east-1".into()),
        use_path_style: true,
        bucket: Some("good-bucket".into()),
        ..Default::default()
    };
    cfg
}

/// Images route to `S3 Routed`; `routed_ok` decides whether that instance is configured (valid) or empty (broken).
/// `S3 Working` is a valid, compatible instance that is not routed. Returns the table, routed id and working id.
fn setup(endpoint: &str, store: &MemorySecretStore, routed_ok: bool) -> (FileTypeRouteTable, String, String) {
    let mut table = FileTypeRouteTable::default();
    let routed = if routed_ok {
        table.add_instance_from_config("S3 Routed", "AmazonS3", &s3_config(endpoint), None, Some(store)).unwrap()
    } else {
        table.add_instance("S3 Routed", "AmazonS3", json!({}), None).unwrap()
    };
    let working = table.add_instance_from_config("S3 Working", "AmazonS3", &s3_config(endpoint), None, Some(store)).unwrap();
    table.set_destination_route(FileTypeRef::Premade(PremadeFileType::Images), &routed.id).unwrap();
    (table, routed.id, working.id)
}

fn upload(table: &FileTypeRouteTable, store: &MemorySecretStore, interaction: Arc<dyn Interaction>) -> RoutedUpload {
    upload_routed_for_task_with_secrets(
        &Job::default(),
        &UploadersConfig::default(),
        &dests(),
        table,
        Some(store),
        &[],
        &[],
        None,
        DataKind::Image,
        UploadData::from(b"PNG".to_vec()),
        "pic.png",
        &interaction,
    )
}

fn tag<'a>(tags: &'a [(String, String)], key: &str) -> Option<&'a str> {
    tags.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

#[test]
fn a_picker_swap_is_what_history_records() {
    let (endpoint, recorded, _l) = serve_once();
    let store = MemorySecretStore::new();
    let (table, routed_id, working_id) = setup(&endpoint, &store, false);

    let out = upload(&table, &store, Arc::new(Picker(Some(working_id.clone()))));
    assert!(out.result.is_success, "errors: {:?}", out.result.errors);
    assert!(recorded.lock().unwrap().starts_with("PUT /good-bucket/"));

    let res = out.resolution.expect("an attempted upload reports its destination");
    assert_eq!(res.source, RouteSource::ExplicitOverride);
    assert_eq!(res.target.display_name(), "S3 Working");
    let tags = res.history_tags();
    assert_eq!(tag(&tags, "RouteSource"), Some("picker"));
    assert_eq!(tag(&tags, "RouteInstanceId"), Some(working_id.as_str()));
    assert_ne!(tag(&tags, "RouteInstanceId"), Some(routed_id.as_str()));
    assert_eq!(tag(&tags, "RouteInstanceName"), Some("S3 Working"));
    assert_eq!(tag(&tags, "RouteInstanceUploader"), Some("AmazonS3"));
    assert!(tag(&tags, "RouteFileType").is_some(), "the matched file type is kept: {tags:?}");
    // The route table itself is not changed by a one-off pick.
    assert!(table.routes.iter().any(|r| r.instance_id == routed_id));
}

#[test]
fn a_normal_route_keeps_its_tags() {
    let (endpoint, recorded, _l) = serve_once();
    let store = MemorySecretStore::new();
    let (table, routed_id, _) = setup(&endpoint, &store, true);

    let out = upload(&table, &store, Arc::new(NoInteraction));
    assert!(out.result.is_success, "errors: {:?}", out.result.errors);
    assert!(recorded.lock().unwrap().starts_with("PUT /good-bucket/"));
    let res = out.resolution.unwrap();
    assert_ne!(res.source, RouteSource::ExplicitOverride);
    let tags = res.history_tags();
    assert_eq!(tag(&tags, "RouteSource"), Some("default"));
    assert_eq!(tag(&tags, "RouteInstanceId"), Some(routed_id.as_str()));
    assert_eq!(tag(&tags, "RouteInstanceName"), Some("S3 Routed"));
    assert_eq!(res.target.display_name(), "S3 Routed");
}

#[test]
fn a_cancelled_picker_sends_nothing_and_reports_no_destination() {
    let (endpoint, recorded, listener) = serve_once();
    listener.set_nonblocking(true).unwrap();
    let store = MemorySecretStore::new();
    let (table, _, _) = setup(&endpoint, &store, false);

    let out = upload(&table, &store, Arc::new(Picker(None)));
    assert!(!out.result.is_success);
    assert!(out.result.errors.join(" ").contains("Nothing was sent"));
    assert!(out.resolution.is_none(), "a refused upload keeps the originally routed host");
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock, "a connection was made");
    assert!(recorded.lock().unwrap().is_empty());
}
