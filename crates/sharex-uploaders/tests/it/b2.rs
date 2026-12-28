//! Integration tests for Backblaze B2 uploader against a local HTTP server.

use sharex_uploaders::UploadData;
use sharex_uploaders::{Job, UploadersConfig};
use crate::support::{Reply, serve_on};
use std::net::TcpListener;

#[test]
fn b2_master_key_lists_buckets_uploads_and_builds_download_url() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let recorded = serve_on(
        listener,
        vec![
            Reply::ok(format!(
                r#"{{"accountId":"acc1","apiUrl":"{base}","authorizationToken":"auth-tok","downloadUrl":"https://f002.backblazeb2.com"}}"#
            )),
            Reply::ok(r#"{"buckets":[{"bucketId":"bkt-99","bucketName":"my bucket"}]}"#),
            Reply::ok(format!(r#"{{"bucketId":"bkt-99","uploadUrl":"{base}/b2api/v1/b2_upload_file/u1","authorizationToken":"up-tok"}}"#)),
            Reply::ok(r#"{"fileId":"f1","fileName":"shots/hello world.png"}"#),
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
    let recorded = serve_on(
        listener,
        vec![
            Reply::ok(format!(
                r#"{{"accountId":"acc1","apiUrl":"{base}","authorizationToken":"auth-tok","downloadUrl":"https://f002.backblazeb2.com","allowed":{{"capabilities":["writeFiles"],"bucketId":"bkt-scoped","namePrefix":"pub/"}}}}"#
            )),
            Reply::ok(format!(r#"{{"bucketId":"bkt-scoped","uploadUrl":"{base}/upload1","authorizationToken":"tok1"}}"#)),
            Reply::new("401 Unauthorized", r#"{"status":401,"code":"expired_auth_token","message":"expired"}"#),
            Reply::ok(format!(r#"{{"bucketId":"bkt-scoped","uploadUrl":"{base}/upload2","authorizationToken":"tok2"}}"#)),
            Reply::ok(r#"{"fileId":"f2","fileName":"pub/img.png"}"#),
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
fn b2_tries_another_url_after_a_server_error() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let upload_url = |n: u8| Reply::ok(format!(r#"{{"bucketId":"bkt","uploadUrl":"{base}/upload{n}","authorizationToken":"tok{n}"}}"#));
    let recorded = serve_on(
        listener,
        vec![
            Reply::ok(format!(
                r#"{{"accountId":"acc1","apiUrl":"{base}","authorizationToken":"auth-tok","downloadUrl":"https://f002.backblazeb2.com","allowed":{{"bucketId":"bkt"}}}}"#
            )),
            upload_url(1),
            Reply::new("500 Internal Server Error", r#"{"status":500,"code":"internal_error","message":"incident id"}"#),
            upload_url(2),
            Reply::new("503 Service Unavailable", r#"{"status":503,"code":"service_unavailable","message":"no tomes available"}"#),
            upload_url(3),
            Reply::ok(r#"{"fileId":"f3","fileName":"img.png"}"#),
        ],
    );
    let config = UploadersConfig {
        b2_application_key_id: "app-key".into(),
        b2_application_key: std::process::id().to_string(),
        b2_bucket_name: "bucket".into(),
        b2_upload_path: String::new(),
        ..Default::default()
    };
    let endpoint = format!("{base}/b2api/v1/b2_authorize_account");
    let result = sharex_uploaders::b2::upload_with_endpoint(&Job::default(), &config, UploadData::from(b"img".to_vec()), "img.png", &endpoint, false);
    assert!(result.is_success, "{:?}", result.errors);
    assert_eq!(result.url, "https://f002.backblazeb2.com/file/bucket/img.png");
    let requests = recorded.lock().unwrap();
    assert!(requests[6].starts_with("POST /upload3 HTTP/1.1"), "{}", requests[6]);
}

#[test]
fn b2_enforces_prefix_and_missing_credentials() {
    let missing = sharex_uploaders::b2::upload(&Job::default(), &UploadersConfig::default(), UploadData::from(b"x".to_vec()), "a.png");
    assert!(missing.is_error());

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let _recorded = serve_on(
        listener,
        vec![Reply::ok(format!(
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
