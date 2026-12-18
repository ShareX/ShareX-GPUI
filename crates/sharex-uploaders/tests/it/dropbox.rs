use sharex_uploaders::UploadData;
use sharex_uploaders::config::UploadersConfig;
use sharex_uploaders::dropbox;
use sharex_uploaders::http::Job;
use sharex_uploaders::oauth::OAuth2Info;
use sharex_uploaders::NoInteraction;
use crate::support::serve_sequence;
use std::sync::Arc;

#[test]
fn dropbox_path_and_direct_url_helpers() {
    assert_eq!(dropbox::verify_path("ShareX\\2026/", Some("shot.png")), "/ShareX/2026/shot.png");
    assert_eq!(dropbox::verify_path("", Some("shot.png")), "/shot.png");
    assert_eq!(dropbox::verify_path("  /a/b/  ", None), "/a/b");
    assert_eq!(
        dropbox::get_direct_shareable_url("https://www.dropbox.com/scl/fi/abc123/shot.png?rlkey=xyz&dl=0"),
        Some("https://dl.dropboxusercontent.com/scl/fi/abc123/shot.png?rlkey=xyz&dl=0".into())
    );
    assert_eq!(
        dropbox::authorization_url("dbx-cid"),
        "https://www.dropbox.com/oauth2/authorize?response_type=code&client_id=dbx-cid"
    );
}

#[test]
fn dropbox_oauth_upload_share_and_existing_link_fallback() {
    let (base, recorded) = serve_sequence(vec![
        // 1. OAuth token exchange
        ("200 OK", r#"{"access_token":"dbx-tok-1","token_type":"bearer","expires_in":14400}"#),
        // 2. Get current account
        ("200 OK", r#"{"account_id":"dbid:1","email":"mike@example.com","name":{"display_name":"Mike"}}"#),
        // 3. Upload 1 -> direct share link
        ("200 OK", r#"{".tag":"file","name":"shot.png","path_display":"/ShareX/shot.png"}"#),
        ("200 OK", r#"{".tag":"file","url":"https://www.dropbox.com/scl/fi/id1/shot.png?rlkey=k1&dl=0"}"#),
        // 4. Upload 2 -> shared_link_already_exists -> list_shared_links fallback
        ("200 OK", r#"{".tag":"file","name":"dup.png","path_display":"/ShareX/dup.png"}"#),
        ("409 Conflict", r#"{"error_summary":"shared_link_already_exists/..","error":{".tag":"shared_link_already_exists"}}"#),
        ("200 OK", r#"{"links":[{".tag":"file","url":"https://www.dropbox.com/scl/fi/id2/dup.png?rlkey=k2&dl=0"}]}"#),
        // 5. Upload 3 -> no share link created
        ("200 OK", r#"{".tag":"file","name":"raw.bin","path_display":"/ShareX/raw.bin"}"#),
    ]);

    let mut auth = OAuth2Info::new("dbx-cid", "dbx-sec");
    let mut errors = Vec::new();
    assert!(dropbox::exchange_code_at(&Job::default(), &mut errors, &mut auth, "code-1", &base));
    assert_eq!(auth.token.as_ref().unwrap().access_token, "dbx-tok-1");

    let acct = dropbox::get_current_account_at(&Job::default(), &mut errors, &auth, &base).unwrap();
    assert_eq!(acct.email, "mike@example.com");

    // Direct link mode
    let cfg = UploadersConfig {
        dropbox_upload_path: "ShareX".into(),
        dropbox_auto_create_shareable_link: true,
        dropbox_use_direct_link: true,
        ..Default::default()
    };
    let res1 = dropbox::upload_at(&Job::default(), &cfg, Some(&auth), UploadData::from(b"IMG1".to_vec()), "shot.png", &base, &base);
    assert!(res1.is_success && res1.errors.is_empty(), "{:?}", res1.errors);
    assert_eq!(res1.url, "https://dl.dropboxusercontent.com/scl/fi/id1/shot.png?rlkey=k1&dl=0");

    // Existing shared link fallback (non-direct)
    let cfg2 = UploadersConfig { dropbox_use_direct_link: false, ..cfg.clone() };
    let res2 = dropbox::upload_at(&Job::default(), &cfg2, Some(&auth), UploadData::from(b"IMG2".to_vec()), "dup.png", &base, &base);
    assert!(res2.is_success && res2.errors.is_empty(), "{:?}", res2.errors);
    assert_eq!(res2.url, "https://www.dropbox.com/scl/fi/id2/dup.png?rlkey=k2&dl=0");

    // No share link mode
    let cfg3 = UploadersConfig { dropbox_auto_create_shareable_link: false, ..cfg };
    let res3 = dropbox::upload_at(&Job::default(), &cfg3, Some(&auth), UploadData::from(b"BIN".to_vec()), "raw.bin", &base, &base);
    assert!(res3.is_success && !res3.is_url_expected && res3.url.is_empty());

    let reqs = recorded.lock().unwrap();
    assert!(reqs[2].starts_with("POST /2/files/upload?arg=") && reqs[2].contains("Authorization: Bearer dbx-tok-1"), "{}", reqs[2]);
    assert!(reqs[5].starts_with("POST /2/sharing/create_shared_link_with_settings HTTP/1.1"), "{}", reqs[5]);
    assert!(reqs[6].starts_with("POST /2/sharing/list_shared_links HTTP/1.1"), "{}", reqs[6]);

    // Missing credentials via upload_file_to dispatch.
    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    let missing = sharex_uploaders::upload_file_to(&Job::default(), &UploadersConfig::default(), "Dropbox", UploadData::from(b"x".to_vec()), "a.bin", &interaction);
    assert!(!missing.is_success && missing.is_error());
}
