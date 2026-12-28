use sharex_uploaders::UploadData;
use base64::Engine as _;
use sharex_uploaders::azure;
use sharex_uploaders::config::UploadersConfig;
use sharex_uploaders::crypto;
use sharex_uploaders::{Job, NoInteraction};
use crate::support::serve_sequence;
use std::sync::Arc;

#[test]
fn shared_key_string_to_sign_and_hmac() {
    let raw_key = b"azure-secret-test-key-0123456789";
    let key_b64 = base64::engine::general_purpose::STANDARD.encode(raw_key);
    let date = "Fri, 20 Nov 2026 12:34:56 GMT";

    // Without Cache-Control
    let signed = azure::sign_put_request("myacct", &key_b64, "shots", "2026%2Fshot.png", 12, "image/png", "", date).unwrap();
    let expected_sts = concat!(
        "PUT\n",
        "\n",
        "\n",
        "12\n",
        "\n",
        "image/png\n",
        "\n",
        "\n",
        "\n",
        "\n",
        "\n",
        "\n",
        "x-ms-blob-type:BlockBlob\n",
        "x-ms-date:Fri, 20 Nov 2026 12:34:56 GMT\n",
        "x-ms-version:2019-12-12\n",
        "/myacct/shots/2026%2Fshot.png"
    );
    assert_eq!(signed.string_to_sign, expected_sts);
    let expected_sig = base64::engine::general_purpose::STANDARD.encode(crypto::hmac_sha256(raw_key, expected_sts.as_bytes()));
    assert_eq!(signed.authorization, format!("SharedKey myacct:{expected_sig}"));
    assert!(!signed.headers.iter().any(|(k, _)| k == "x-ms-blob-cache-control"));

    // With Cache-Control (alphabetically before x-ms-blob-type) and 0-byte Content-Length
    let signed_cc = azure::sign_put_request("myacct", &key_b64, "shots", "empty.txt", 0, "text/plain", "max-age=3600", date).unwrap();
    let expected_cc_sts = concat!(
        "PUT\n",
        "\n",
        "\n",
        "\n",
        "\n",
        "text/plain\n",
        "\n",
        "\n",
        "\n",
        "\n",
        "\n",
        "\n",
        "x-ms-blob-cache-control:max-age=3600\n",
        "x-ms-blob-type:BlockBlob\n",
        "x-ms-date:Fri, 20 Nov 2026 12:34:56 GMT\n",
        "x-ms-version:2019-12-12\n",
        "/myacct/shots/empty.txt"
    );
    assert_eq!(signed_cc.string_to_sign, expected_cc_sts);
    assert!(signed_cc.headers.iter().any(|(k, v)| k == "x-ms-blob-cache-control" && v == "max-age=3600"));
}

#[test]
fn url_and_upload_path_generation() {
    assert_eq!(azure::get_upload_path("", "hello world.png"), "hello%20world.png");
    assert_eq!(azure::get_upload_path("/screens/sub/", "a b.png"), "screens%2Fsub%2Fa%20b.png");

    let mut cfg = UploadersConfig {
        azure_storage_account_name: "myacct".into(),
        azure_storage_container: "media".into(),
        azure_storage_upload_path: "shots".into(),
        ..Default::default()
    };
    assert_eq!(azure::generate_url(&cfg, "shots%2Fexample.png", true), "https://myacct.blob.core.windows.net/media/shots%2Fexample.png");
    assert_eq!(azure::get_preview_url(&cfg), "https://myacct.blob.core.windows.net/media/shots%2Fexample.png");

    // $root container omits container segment from public URL but keeps it in request URL.
    cfg.azure_storage_container = "$root".into();
    assert_eq!(azure::generate_url(&cfg, "example.png", true), "https://myacct.blob.core.windows.net/$root/example.png");
    assert_eq!(azure::generate_url(&cfg, "example.png", false), "https://myacct.blob.core.windows.net/example.png");

    // Custom domain (without scheme -> https:// fixed) only applies to public result URL.
    cfg.azure_storage_custom_domain = "cdn.example.com/files".into();
    assert_eq!(azure::generate_url(&cfg, "example.png", false), "https://cdn.example.com/files/example.png");
    assert_eq!(azure::generate_url(&cfg, "example.png", true), "https://myacct.blob.core.windows.net/$root/example.png");

    // Custom sovereign cloud environment and empty fallback.
    cfg.azure_storage_custom_domain.clear();
    cfg.azure_storage_container = "pub".into();
    cfg.azure_storage_environment = "blob.core.usgovcloudapi.net".into();
    assert_eq!(azure::generate_url(&cfg, "x.png", false), "https://myacct.blob.core.usgovcloudapi.net/pub/x.png");
    cfg.azure_storage_environment.clear();
    assert_eq!(azure::generate_url(&cfg, "x.png", false), "https://myacct.blob.core.windows.net/pub/x.png");
}

#[test]
fn azure_put_upload_and_error_handling() {
    let raw_key = b"0123456789abcdef0123456789abcdef";
    let key_b64 = base64::engine::general_purpose::STANDARD.encode(raw_key);
    let unix_secs = 1_795_178_096; // Fri, 20 Nov 2026 12:34:56 GMT

    let (base_url, recorded) = serve_sequence(vec![("201 Created", "")]);
    let cfg = UploadersConfig {
        azure_storage_account_name: "demoacct".into(),
        azure_storage_account_access_key: key_b64.clone(),
        azure_storage_container: "uploads".into(),
        azure_storage_upload_path: "2026".into(),
        azure_storage_custom_domain: "files.example.org".into(),
        azure_storage_cache_control: "public, max-age=86400".into(),
        ..Default::default()
    };

    let payload = b"PNG-BYTES-123".to_vec();
    let res = azure::upload_to(&Job::default(), &cfg, UploadData::from(payload.clone()), "shot 1.png", &base_url, unix_secs);
    assert!(res.is_success, "errors: {:?}", res.errors);
    assert!(res.errors.is_empty());
    assert_eq!(res.url, "https://files.example.org/2026%2Fshot%201.png");

    let req_text = recorded.lock().unwrap()[0].clone();
    assert!(req_text.starts_with("PUT /uploads/2026%2Fshot%201.png HTTP/1.1\r\n"), "{req_text}");
    assert!(req_text.contains("x-ms-version: 2019-12-12\r\n"), "{req_text}");
    assert!(req_text.contains("x-ms-blob-type: BlockBlob\r\n"), "{req_text}");
    assert!(req_text.contains("x-ms-date: Fri, 20 Nov 2026 12:34:56 GMT\r\n"), "{req_text}");
    assert!(req_text.contains("x-ms-blob-cache-control: public, max-age=86400\r\n"), "{req_text}");
    let expected = azure::sign_put_request(
        "demoacct",
        &key_b64,
        "uploads",
        "2026%2Fshot%201.png",
        payload.len() as u64,
        "image/png",
        "public, max-age=86400",
        "Fri, 20 Nov 2026 12:34:56 GMT",
    )
    .unwrap();
    assert!(req_text.contains(&format!("Authorization: {}\r\n", expected.authorization)), "{req_text}");
    assert!(req_text.ends_with("PNG-BYTES-123"), "{req_text}");

    // HTTP 403 returns error and marks unsuccessful.
    let (err_url, _) = serve_sequence(vec![("403 Forbidden", "<Error><Code>AuthenticationFailed</Code></Error>")]);
    let failed = azure::upload_to(&Job::default(), &cfg, UploadData::from(b"x".to_vec()), "a.png", &err_url, unix_secs);
    assert!(!failed.is_success);
    assert!(failed.is_error());

    // Missing config validation via upload_file_to dispatch.
    let empty_cfg = UploadersConfig::default();
    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    let missing = sharex_uploaders::upload_file_to(&Job::default(), &empty_cfg, "AzureStorage", UploadData::from(b"hi".to_vec()), "a.txt", &interaction);
    assert!(!missing.is_success);
    assert_eq!(missing.errors.len(), 3);

    // Invalid base64 access key fails gracefully without panicking.
    let bad_key = UploadersConfig {
        azure_storage_account_name: "demoacct".into(),
        azure_storage_account_access_key: "!!!not-base64!!!".into(),
        azure_storage_container: "uploads".into(),
        ..Default::default()
    };
    let bad = azure::upload_to(&Job::default(), &bad_key, UploadData::from(b"hi".to_vec()), "a.txt", &base_url, unix_secs);
    assert!(!bad.is_success);
    assert!(bad.errors.iter().any(|e| e.contains("base64")));
}
