use sharex_uploaders::UploadData;
use sharex_uploaders::config::UploadersConfig;
use sharex_uploaders::gist;
use sharex_uploaders::http::Job;
use sharex_uploaders::oauth::{OAuth2Info, OAuth2Token};
use sharex_uploaders::{DataKind, Destinations, NoInteraction};
use crate::support::serve_sequence;
use std::sync::Arc;

#[test]
fn gist_oauth_and_html_or_raw_upload() {
    assert_eq!(
        gist::authorization_url("gh-cid"),
        "https://github.com/login/oauth/authorize?client_id=gh-cid&redirect_uri=https%3a%2f%2fgetsharex.com%2fcallback%2f&scope=gist"
    );

    let (base, recorded) = serve_sequence(vec![
        // 1. OAuth token exchange
        ("200 OK", r#"{"access_token":"gho_test_token","token_type":"bearer","scope":"gist"}"#),
        // 2. Upload returning html_url
        ("201 Created", r#"{"html_url":"https://gist.github.com/mike/123","files":{"notes.rs":{"filename":"notes.rs","raw_url":"https://gist.githubusercontent.com/mike/123/raw/notes.rs"}}}"#),
        // 3. Upload returning raw_url via GistCustomURL
        ("201 Created", r#"{"html_url":"https://ghe.local/gist/456","files":{"snippet.txt":{"filename":"snippet.txt","raw_url":"https://ghe.local/raw/snippet.txt"}}}"#),
    ]);

    let mut auth = OAuth2Info::new("gh-cid", "gh-sec");
    let mut errors = Vec::new();
    assert!(gist::exchange_code_at(&Job::default(), &mut errors, &mut auth, "code-42", &format!("{base}/login/oauth/access_token")));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(auth.token.as_ref().unwrap().access_token, "gho_test_token");

    let cfg = UploadersConfig {
        gist_oauth2_info: Some(auth.clone()),
        gist_publish_public: true,
        gist_raw_url: false,
        gist_custom_url: format!("{base}/api/v3"),
        ..Default::default()
    };
    let res = gist::upload(&Job::default(), &cfg, "fn main() {}", "notes.rs");
    assert!(res.is_success, "errors: {:?}", res.errors);
    assert_eq!(res.url, "https://gist.github.com/mike/123");

    // Dispatch through sharex_uploaders::upload with GistRawURL enabled.
    let cfg_raw = UploadersConfig { gist_raw_url: true, gist_publish_public: false, ..cfg };
    let dests = Destinations {
        image: "Imgur".into(),
        image_file: "Dropbox".into(),
        text: "Gist".into(),
        text_file: "Dropbox".into(),
        file: "Dropbox".into(),
        url_shortener: "Isgd".into(),
    };
    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    let res_raw = sharex_uploaders::upload(&Job::default(), &cfg_raw, &dests, DataKind::Text, UploadData::from(b"hello gist".to_vec()), "snippet.txt", &interaction);
    assert!(res_raw.is_success, "errors: {:?}", res_raw.errors);
    assert_eq!(res_raw.url, "https://ghe.local/raw/snippet.txt");

    let reqs = recorded.lock().unwrap();
    assert!(reqs[0].contains("Accept: application/json") && reqs[0].contains("code-42"), "{}", reqs[0]);
    assert!(reqs[1].starts_with("POST /api/v3/gists HTTP/1.1"), "{}", reqs[1]);
    assert!(reqs[1].contains("Authorization: token gho_test_token"), "{}", reqs[1]);
    assert!(reqs[1].contains("\"public\":true") && reqs[1].contains("\"notes.rs\""), "{}", reqs[1]);
    assert!(reqs[2].contains("\"public\":false") && reqs[2].contains("hello gist"), "{}", reqs[2]);

    // Missing token returns error without making a network request.
    let empty = UploadersConfig {
        gist_oauth2_info: Some(OAuth2Info { client_id: "c".into(), token: Some(OAuth2Token::default()), ..Default::default() }),
        ..Default::default()
    };
    let err_res = gist::upload(&Job::default(), &empty, "hi", "a.txt");
    assert!(!err_res.is_success && err_res.is_error());
}
