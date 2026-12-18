//! Integration tests for Backblaze B2 uploader against a local HTTP server.

use sharex_uploaders::UploadData;
use sharex_uploaders::{Job, UploadersConfig};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

struct MockResp {
    status: &'static str,
    body: String,
}

impl MockResp {
    fn ok(body: impl Into<String>) -> Self {
        Self { status: "200 OK", body: body.into() }
    }
    fn status(status: &'static str, body: impl Into<String>) -> Self {
        Self { status, body: body.into() }
    }
}

fn spawn_server(listener: TcpListener, responses: Vec<MockResp>) -> Arc<Mutex<Vec<String>>> {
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
            let raw = format!(
                "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp.status,
                resp.body.len(),
                resp.body
            );
            stream.write_all(raw.as_bytes()).unwrap();
        }
    });
    recorded
}

#[test]
fn b2_master_key_lists_buckets_uploads_and_builds_download_url() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let recorded = spawn_server(
        listener,
        vec![
            MockResp::ok(format!(
                r#"{{"accountId":"acc1","apiUrl":"{base}","authorizationToken":"auth-tok","downloadUrl":"https://f002.backblazeb2.com"}}"#
            )),
            MockResp::ok(r#"{"buckets":[{"bucketId":"bkt-99","bucketName":"my bucket"}]}"#),
            MockResp::ok(format!(r#"{{"bucketId":"bkt-99","uploadUrl":"{base}/b2api/v1/b2_upload_file/u1","authorizationToken":"up-tok"}}"#)),
            MockResp::ok(r#"{"fileId":"f1","fileName":"shots/hello world.png"}"#),
        ],
    );

    let config = UploadersConfig {
        b2_application_key_id: "key-id".into(),
        b2_application_key: "key-secret".into(),
        b2_bucket_name: "my bucket".into(),
        b2_upload_path: "shots".into(),
        b2_use_custom_url: false,
        ..Default::default()
    };

    let result = sharex_uploaders::b2::upload_with_endpoint(
        &Job::default(),
        &config,
        UploadData::from(b"hello".to_vec()),
        "hello world.png",
        &format!("{base}/b2api/v1/b2_authorize_account"),
        false,
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(result.is_success);
    assert_eq!(result.url, "https://f002.backblazeb2.com/file/my%20bucket/shots/hello%20world.png");

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 4);
    assert!(reqs[0].starts_with("GET /b2api/v1/b2_authorize_account HTTP/1.1"), "{}", reqs[0]);
    assert!(reqs[1].starts_with("POST /b2api/v1/b2_list_buckets HTTP/1.1"), "{}", reqs[1]);
    assert!(reqs[2].starts_with("POST /b2api/v1/b2_get_upload_url HTTP/1.1"), "{}", reqs[2]);
    assert!(reqs[3].starts_with("POST /b2api/v1/b2_upload_file/u1 HTTP/1.1"), "{}", reqs[3]);
    // SHA-1("hello") = aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d
    assert!(
        reqs[3].to_ascii_lowercase().contains("x-bz-content-sha1: aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d"),
        "{}",
        reqs[3]
    );
    assert!(reqs[3].to_ascii_lowercase().contains("x-bz-file-name: shots%2fhello%20world.png"), "{}", reqs[3]);
}

#[test]
fn b2_scoped_key_retries_expired_token_and_uses_custom_url() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let recorded = spawn_server(
        listener,
        vec![
            MockResp::ok(format!(
                r#"{{"accountId":"acc1","apiUrl":"{base}","authorizationToken":"auth-tok","downloadUrl":"https://f002.backblazeb2.com","allowed":{{"capabilities":["writeFiles"],"bucketId":"bkt-scoped","namePrefix":"pub/"}}}}"#
            )),
            MockResp::ok(format!(r#"{{"bucketId":"bkt-scoped","uploadUrl":"{base}/upload1","authorizationToken":"tok1"}}"#)),
            MockResp::status("401 Unauthorized", r#"{"status":401,"code":"expired_auth_token","message":"expired"}"#),
            MockResp::ok(format!(r#"{{"bucketId":"bkt-scoped","uploadUrl":"{base}/upload2","authorizationToken":"tok2"}}"#)),
            MockResp::ok(r#"{"fileId":"f2","fileName":"pub/img.png"}"#),
        ],
    );

    let config = UploadersConfig {
        b2_application_key_id: "app-key".into(),
        b2_application_key: "secret".into(),
        b2_bucket_name: "ignored-for-custom".into(),
        b2_upload_path: "pub".into(),
        b2_use_custom_url: true,
        b2_custom_url: "cdn.example.com".into(),
        ..Default::default()
    };

    let result = sharex_uploaders::b2::upload_with_endpoint(
        &Job::default(),
        &config,
        UploadData::from(b"png".to_vec()),
        "img.png",
        &format!("{base}/auth"),
        false,
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.url, "https://cdn.example.com/pub/img.png");
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 5);
    assert!(reqs[2].starts_with("POST /upload1 HTTP/1.1"));
    assert!(reqs[4].starts_with("POST /upload2 HTTP/1.1"));
}

#[test]
fn b2_enforces_prefix_and_missing_credentials() {
    let missing = sharex_uploaders::b2::upload(&Job::default(), &UploadersConfig::default(), UploadData::from(b"x".to_vec()), "a.png");
    assert!(missing.is_error());

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let _recorded = spawn_server(
        listener,
        vec![MockResp::ok(format!(
            r#"{{"accountId":"acc1","apiUrl":"{base}","authorizationToken":"auth-tok","downloadUrl":"https://f002.backblazeb2.com","allowed":{{"capabilities":["writeFiles"],"bucketId":"bkt-1","namePrefix":"allowed/"}}}}"#
        ))],
    );
    let config = UploadersConfig {
        b2_application_key_id: "k".into(),
        b2_application_key: "s".into(),
        b2_upload_path: "other".into(),
        ..Default::default()
    };
    let denied = sharex_uploaders::b2::upload_with_endpoint(
        &Job::default(),
        &config,
        UploadData::from(b"x".to_vec()),
        "a.png",
        &format!("{base}/auth"),
        false,
    );
    assert!(denied.is_error());
    assert!(denied.errors_text().contains("prefix"));
}
