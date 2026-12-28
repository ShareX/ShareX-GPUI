use sharex_uploaders::config::UploadersConfig;
use sharex_uploaders::http::Job;
use sharex_uploaders::oauth::OAuth2Info;
use sharex_uploaders::shorteners;
use sharex_uploaders::{Destinations, NoInteraction};
use crate::support::serve_sequence;
use std::sync::Arc;

#[test]
fn bitly_oauth_and_v4_shorten() {
    assert_eq!(
        shorteners::bitly_authorization_url("bt-cid"),
        "https://bitly.com/oauth/authorize?client_id=bt-cid&redirect_uri=https%3a%2f%2fgetsharex.com%2fcallback%2f"
    );

    let (base, recorded) = serve_sequence(vec![
        ("200 OK", "access_token=bitly-tok-99&login=mike&apiKey=R_123"),
        ("200 OK", r#"{"id":"bit.ly/3abc","link":"https://bit.ly/3abc","long_url":"https://getsharex.com"}"#),
        ("200 OK", r#"{"id":"go.example.com/9","link":"https://go.example.com/9","long_url":"https://getsharex.com"}"#),
    ]);

    let mut auth = OAuth2Info::new("bt-cid", "bt-sec");
    let mut errors = Vec::new();
    assert!(shorteners::bitly_exchange_code_at(
        &Job::default(),
        &mut errors,
        &mut auth,
        "code-7",
        &format!("{base}/oauth/access_token"),
        sharex_uploaders::oauth::SHAREX_CALLBACK_URL,
    ));
    assert_eq!(auth.token.as_ref().unwrap().access_token, "bitly-tok-99");

    // Default domain ("bit.ly")
    let cfg = UploadersConfig::default();
    let res = shorteners::bitly_shorten_at(&Job::default(), &cfg, Some(&auth), "https://getsharex.com", &base);
    assert!(res.is_success, "errors: {:?}", res.errors);
    assert_eq!(res.shortened_url, "https://bit.ly/3abc");

    // Custom domain
    let custom_cfg = UploadersConfig { bitly_domain: "go.example.com".into(), ..Default::default() };
    let res2 = shorteners::bitly_shorten_at(&Job::default(), &custom_cfg, Some(&auth), "https://getsharex.com", &base);
    assert!(res2.is_success);
    assert_eq!(res2.shortened_url, "https://go.example.com/9");

    let reqs = recorded.lock().unwrap();
    assert!(reqs[0].contains("code=code-7") && reqs[0].contains("client_secret=bt-sec"), "{}", reqs[0]);
    assert!(reqs[1].contains("Authorization: Bearer bitly-tok-99") && reqs[1].contains("\"domain\":\"bit.ly\""), "{}", reqs[1]);
    assert!(reqs[2].contains("\"domain\":\"go.example.com\""), "{}", reqs[2]);

    // Missing OAuth token fails cleanly through shorten_url dispatch.
    let dests = Destinations {
        image: "Imgur".into(),
        image_file: "Dropbox".into(),
        text: "Hastebin".into(),
        text_file: "Dropbox".into(),
        file: "Dropbox".into(),
        url_shortener: "BITLY".into(),
    };
    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    let missing = sharex_uploaders::shorten_url(&Job::default(), &cfg, &dests, "https://getsharex.com", &interaction);
    assert!(!missing.is_success && missing.shortened_url.is_empty() && !missing.errors.is_empty());
}

#[test]
fn firebase_dynamic_links_shorten_and_validation() {
    let (base, recorded) = serve_sequence(vec![
        ("200 OK", r#"{"shortLink":"https://shx.page.link/Ab12"}"#),
        ("200 OK", r#"{"shortLink":"https://shx.page.link/LongUnguessable"}"#),
    ]);

    let cfg_short = UploadersConfig {
        firebase_web_api_key: "AIzaTestKey".into(),
        firebase_dynamic_link_domain: "https://shx.page.link".into(),
        firebase_is_short: true,
        ..Default::default()
    };
    let res = shorteners::firebase_shorten_at(&Job::default(), &cfg_short, "https://getsharex.com", &format!("{base}/v1/shortLinks"));
    assert!(res.is_success, "errors: {:?}", res.errors);
    assert_eq!(res.shortened_url, "https://shx.page.link/Ab12");

    let cfg_long = UploadersConfig { firebase_is_short: false, ..cfg_short };
    let res2 = shorteners::firebase_shorten_at(&Job::default(), &cfg_long, "https://getsharex.com", &format!("{base}/v1/shortLinks"));
    assert!(res2.is_success);
    assert_eq!(res2.shortened_url, "https://shx.page.link/LongUnguessable");

    let reqs = recorded.lock().unwrap();
    assert!(reqs[0].starts_with("POST /v1/shortLinks?key=AIzaTestKey&fields=shortLink HTTP/1.1"), "{}", reqs[0]);
    assert!(reqs[0].contains("\"dynamicLinkDomain\":\"shx.page.link\"") && reqs[0].contains("\"option\":\"SHORT\""), "{}", reqs[0]);
    assert!(!reqs[1].contains("\"suffix\""), "{}", reqs[1]);

    // Missing config fails cleanly through shorten_url dispatch.
    let dests = Destinations {
        image: "Imgur".into(),
        image_file: "Dropbox".into(),
        text: "Hastebin".into(),
        text_file: "Dropbox".into(),
        file: "Dropbox".into(),
        url_shortener: "FirebaseDynamicLinks".into(),
    };
    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    let missing = sharex_uploaders::shorten_url(&Job::default(), &UploadersConfig::default(), &dests, "https://getsharex.com", &interaction);
    assert!(!missing.is_success && missing.shortened_url.is_empty() && !missing.errors.is_empty());
}
