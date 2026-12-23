use sharex_uploaders::http::{Job, Method};
use sharex_uploaders::oauth::listener::{LoopbackListener, OAuthListenerError, authorize_in_browser};
use sharex_uploaders::oauth::oauth1;
use sharex_uploaders::oauth::oauth2::{self, OAuth2ClientConfig};
use sharex_uploaders::oauth::{OAuth2ChallengeMethod, OAuth2Info, OAuth2ProofKey, OAuth2Token, OAuthInfo};
use sharex_uploaders::url;
use crate::support::{http_get_raw, serve_sequence};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[test]
fn oauth1_matches_rfc5849_test_vector_and_three_legged_flow() {
    // Official RFC 5849 §1.2 example (photos.example.net/photos).
    assert_eq!(oauth1::normalize_url("HTTP://EXAMPLE.COM:80/r%20v/X?id=123#frag"), "http://example.com/r%20v/X");
    assert_eq!(oauth1::normalize_url("https://example.com:443/path"), "https://example.com/path");
    assert_eq!(oauth1::normalize_url("https://example.com:8443/path"), "https://example.com:8443/path");

    let oauth = OAuthInfo::with_user_token("dpf43f3p2l4k3l03", "kd94hf93k423kf44", "nnch734d00sl2jdk", "pfkkdhi9sl3r4s00");
    let signed = oauth1::sign_request_with(
        "http://photos.example.net/photos",
        &[("file".into(), "vacation.jpg".into()), ("size".into(), "original".into())],
        Method::Get,
        &oauth,
        "1191242096",
        "kllo9940pd9333jh",
    )
    .unwrap();
    assert_eq!(
        signed.signature_base,
        "GET&http%3A%2F%2Fphotos.example.net%2Fphotos&file%3Dvacation.jpg%26oauth_consumer_key%3Ddpf43f3p2l4k3l03%26oauth_nonce%3Dkllo9940pd9333jh%26oauth_signature_method%3DHMAC-SHA1%26oauth_timestamp%3D1191242096%26oauth_token%3Dnnch734d00sl2jdk%26oauth_version%3D1.0%26size%3Doriginal"
    );
    assert_eq!(signed.signature, "tR3+Ty81lMeYAr/Fid0kMTYa/WM=");
    assert!(signed.authorization_header.starts_with("OAuth "));
    assert!(signed.authorization_header.contains("oauth_signature=\"tR3%2BTy81lMeYAr%2FFid0kMTYa%2FWM%3D\""));

    // 3-legged mock flow: request token -> authorize URL -> verifier exchange -> access token.
    let (base, recorded) = serve_sequence(vec![
        ("200 OK", "oauth_token=req-tok&oauth_token_secret=req-sec&oauth_callback_confirmed=true"),
        ("200 OK", "oauth_token=usr-tok&oauth_token_secret=usr-sec&username=mike"),
    ]);
    let mut flow = OAuthInfo::new("ckey", "csec");
    let mut errors = Vec::new();
    let auth_url = oauth1::fetch_authorization_url(
        &Job::default(),
        &mut errors,
        &mut flow,
        &format!("{base}/request_token"),
        "https://example.test/authorize",
        Some("oob"),
        Method::Get,
    )
    .unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(auth_url, "https://example.test/authorize?oauth_token=req-tok&oauth_callback=oob");
    assert_eq!(flow.auth_token, "req-tok");
    assert_eq!(flow.auth_secret, "req-sec");

    let pairs = oauth1::exchange_verifier(&Job::default(), &mut errors, &mut flow, &format!("{base}/access_token"), "998877", Method::Get).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(flow.user_token, "usr-tok");
    assert_eq!(flow.user_secret, "usr-sec");
    assert_eq!(pairs.get("username").map(String::as_str), Some("mike"));
    assert!(flow.is_authorized());
    let reqs = recorded.lock().unwrap();
    assert!(reqs[1].contains("oauth_verifier=998877"), "{}", reqs[1]);
}

#[test]
fn pkce_matches_rfc7636_appendix_b_vector() {
    let proof = OAuth2ProofKey::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", OAuth2ChallengeMethod::Sha256);
    assert_eq!(proof.challenge_method(), "S256");
    assert_eq!(proof.code_challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");

    let plain = OAuth2ProofKey::from_verifier("plain-verifier", OAuth2ChallengeMethod::Plain);
    assert_eq!(plain.challenge_method(), "plain");
    assert_eq!(plain.code_challenge, "plain-verifier");
}

#[test]
fn oauth2_loopback_browser_flow_pkce_refresh_and_userinfo() {
    let (base, recorded) = serve_sequence(vec![
        ("200 OK", r#"{"access_token":"tok-1","refresh_token":"ref-1","expires_in":3600,"token_type":"Bearer","scope":"drive"}"#),
        ("200 OK", r#"{"sub":"u42","name":"Mike","given_name":"Mike","locale":"en"}"#),
        // Refresh omits refresh_token; client must preserve "ref-1".
        ("200 OK", r#"{"access_token":"tok-2","expires_in":3600,"token_type":"Bearer"}"#),
    ]);

    let config = OAuth2ClientConfig {
        authorization_endpoint: "https://provider.example/auth".into(),
        token_endpoint: format!("{base}/token"),
        user_info_endpoint: Some(format!("{base}/userinfo")),
        scope: "drive email".into(),
        pkce: Some(OAuth2ChallengeMethod::Sha256),
        extra_auth_params: vec![("access_type".into(), "offline".into())],
        extra_token_params: Vec::new(),
    };
    let mut info = OAuth2Info::new("client-123", "secret-xyz");
    let mut errors = Vec::new();
    let captured_auth_url = Arc::new(Mutex::new(String::new()));
    let cap_clone = captured_auth_url.clone();

    let res = authorize_in_browser(
        &Job::default(),
        &mut errors,
        &mut info,
        &config,
        move |auth_url| {
            *cap_clone.lock().unwrap() = auth_url.to_string();
            let q = url::parse_query(auth_url);
            let redirect_uri = q.iter().find(|(k, _)| k == "redirect_uri").unwrap().1.clone();
            let state = q.iter().find(|(k, _)| k == "state").unwrap().1.clone();
            thread::spawn(move || {
                // First send a decoy /favicon.ico request like browsers do.
                let fav = http_get_raw(&format!("{}favicon.ico", redirect_uri));
                assert!(fav.starts_with("HTTP/1.1 404"), "{fav}");
                // Then deliver the real OAuth callback.
                let cb = http_get_raw(&format!("{redirect_uri}?code=auth-code-789&state={state}"));
                assert!(cb.starts_with("HTTP/1.1 200 OK"), "{cb}");
                assert!(cb.contains("ShareX - Authorization"), "{cb}");
            });
        },
        Duration::from_secs(5),
    );
    assert!(res.is_ok(), "flow error: {res:?}, errors: {errors:?}");
    let auth_url = captured_auth_url.lock().unwrap().clone();
    assert!(auth_url.contains("code_challenge_method=S256"), "{auth_url}");
    assert!(auth_url.contains("access_type=offline"), "{auth_url}");
    assert!(info.check_oauth());
    assert_eq!(info.token.as_ref().unwrap().access_token, "tok-1");
    assert_eq!(info.token.as_ref().unwrap().refresh_token, "ref-1");
    assert!(!info.token.as_ref().unwrap().is_expired());
    assert!(info.proof.is_none());

    // Fetch user info with Bearer token.
    let user = oauth2::fetch_user_info(&Job::default(), &mut errors, &info, &format!("{base}/userinfo")).unwrap();
    assert_eq!(user.sub, "u42");
    assert_eq!(user.name, "Mike");

    // Force expiry and verify ensure_authorized refreshes automatically and preserves refresh_token.
    info.token.as_mut().unwrap().expire_date = Some("2020-01-01T00:00:00Z".into());
    assert!(info.token.as_ref().unwrap().is_expired());
    assert!(oauth2::ensure_authorized(&Job::default(), &mut errors, &mut info, &config, Some("Google Drive")));
    assert_eq!(info.token.as_ref().unwrap().access_token, "tok-2");
    assert_eq!(info.token.as_ref().unwrap().refresh_token, "ref-1");

    let reqs = recorded.lock().unwrap();
    assert!(reqs[0].contains("code=auth-code-789") && reqs[0].contains("code_verifier="), "{}", reqs[0]);
    assert!(reqs[1].contains("Authorization: Bearer tok-1"), "{}", reqs[1]);
    assert!(reqs[2].contains("grant_type=refresh_token") && reqs[2].contains("refresh_token=ref-1"), "{}", reqs[2]);
}

#[test]
fn loopback_listener_rejects_bad_state_and_supports_cancellation() {
    // 1. Invalid state rejected.
    let listener = LoopbackListener::bind().unwrap();
    let uri = listener.redirect_uri().to_string();
    let t = thread::spawn(move || http_get_raw(&format!("{uri}?code=abc&state=wrong-state")));
    // A forged state is refused (400) and does not end the wait: it runs to its timeout.
    let err = listener.wait_for_callback(&AtomicBool::new(false), Duration::from_millis(600)).unwrap_err();
    assert_eq!(err, OAuthListenerError::Timeout);
    let page = t.join().unwrap();
    assert!(page.contains("400 Bad Request"), "{page}");

    // 2. Cancelled promptly.
    let listener2 = LoopbackListener::bind().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(40));
        c2.store(true, Ordering::Relaxed);
    });
    let err2 = listener2.wait_for_callback(&cancel, Duration::from_secs(5)).unwrap_err();
    assert_eq!(err2, OAuthListenerError::Cancelled);
}

#[test]
fn secrets_stay_out_of_settings_json() {
    let legacy_json = r#"{
        "Client_ID": "my-client",
        "Client_Secret": "super-secret-client-key",
        "Token": { "access_token": "live-access-token-abc", "refresh_token": "live-refresh-token-xyz", "expires_in": 3600 }
    }"#;
    let oauth2: OAuth2Info = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(oauth2.client_secret, "super-secret-client-key");
    let saved = serde_json::to_string(&oauth2).unwrap();
    assert!(["super-secret-client-key", "live-access-token-abc", "live-refresh-token-xyz"].iter().all(|s| !saved.contains(s)), "{saved}");

    let oauth1 = OAuthInfo::with_user_token("ck", "cs-secret", "ut", "us-secret");
    let saved = serde_json::to_string(&oauth1).unwrap();
    assert!(!saved.contains("cs-secret") && !saved.contains("us-secret"), "{saved}");
}

#[test]
fn token_expiry_edge_cases() {
    let mut tok = OAuth2Token { access_token: "a".into(), expires_in: 60, ..Default::default() };
    // Unset or C# DateTime.MinValue is expired.
    assert!(tok.is_expired_at(1_000_000));
    tok.expire_date = Some("0001-01-01T00:00:00".into());
    assert!(tok.is_expired_at(1_000_000));
    // update_expire_date_at applies the 10-second safety margin.
    tok.update_expire_date_at(1_000_000);
    assert!(!tok.is_expired_at(1_000_049));
    assert!(!tok.is_expired_at(1_000_050));
    assert!(tok.is_expired_at(1_000_051));
}
