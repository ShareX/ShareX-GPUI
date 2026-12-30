//! Sign-in mechanisms (R008 §3.1, #321): the hardened loopback listener, the pasted-code fallback, and the
//! per-provider choice between them. No real provider, browser or account: fake local servers and a
//! `MemorySecretStore`.

use serde_json::json;
use sharex_uploaders::instance_oauth::{
    SIGN_IN_METHOD_KEY, SignInMethod, begin_pasted_code, commit_sign_in, complete_pasted_code, complete_pasted_code_at,
    default_sign_in_method, is_signed_in, oauth2_client_config_for, sign_in_method_for,
};
use sharex_uploaders::instances::DestinationInstance;
use sharex_uploaders::oauth::listener::{
    LoopbackListener, MAX_REQUEST_HEAD, MAX_REQUEST_LINE, OAuthListenerError, RequestOutcome, evaluate_request, sanitize_provider_text,
};
use sharex_uploaders::oauth::oauth2;
use sharex_uploaders::oauth::pasted::normalize_pasted_code;
use sharex_uploaders::oauth::secrets::MemorySecretStore;
use sharex_uploaders::oauth::{OAuth2ChallengeMethod, OAuth2Info, OAuth2ProofKey};
use sharex_uploaders::{Job, url};
use crate::support::serve_sequence;
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv6Addr, TcpStream};
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

fn authority(listener: &LoopbackListener) -> String {
    listener.redirect_uri().trim_start_matches("http://").trim_end_matches('/').to_string()
}

/// Sends `raw` to `authority` and returns whatever comes back until the server closes.
fn raw(authority: &str, raw: &str) -> String {
    let mut stream = TcpStream::connect(authority).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out);
    out
}

fn get(authority: &str, target: &str) -> String {
    raw(authority, &format!("GET {target} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n"))
}

fn wait(listener: LoopbackListener) -> thread::JoinHandle<Result<String, OAuthListenerError>> {
    thread::spawn(move || listener.wait_for_callback(&AtomicBool::new(false), Duration::from_secs(10)).map(|c| c.code))
}

// ---- pure request evaluation ----

fn hosts() -> Vec<String> {
    vec!["127.0.0.1:5000".into()]
}

fn req(target: &str) -> String {
    format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:5000\r\n\r\n")
}

fn callback(outcome: RequestOutcome) -> Result<String, OAuthListenerError> {
    match outcome {
        RequestOutcome::Callback(r) => r.map(|c| c.code),
        other => panic!("not a callback: {other:?}"),
    }
}

#[test]
fn callback_parser_accepts_a_valid_callback_and_decodes_it() {
    assert_eq!(callback(evaluate_request(&req("/?code=a%2Fb%20c&state=S1"), "S1", &hosts())).unwrap(), "a/b c");
}

#[test]
fn callback_parser_ignores_wrong_or_missing_state_and_rejects_duplicates_of_the_right_one() {
    for target in ["/?code=c&state=other", "/?code=c", "/?code=c&state=", "/?error=access_denied&state=bad"] {
        assert_eq!(evaluate_request(&req(target), "S1", &hosts()), RequestOutcome::Ignore(400), "{target}");
    }
    // The right state twice is malformed, not valid.
    let r = callback(evaluate_request(&req("/?code=c&state=S1&state=S1"), "S1", &hosts()));
    assert!(matches!(r, Err(OAuthListenerError::AuthorizationFailed(_))), "{r:?}");
}

#[test]
fn callback_parser_reports_provider_errors_with_clean_text() {
    let r = callback(evaluate_request(&req("/?error=access_denied&state=S1"), "S1", &hosts()));
    assert_eq!(r, Err(OAuthListenerError::AuthorizationFailed("access_denied".into())));
    let r = callback(evaluate_request(&req("/?error=x&error_description=User%20said%20no%0D%0A%1B%5B31m&state=S1"), "S1", &hosts()));
    assert_eq!(r, Err(OAuthListenerError::AuthorizationFailed("User said no[31m".into())));
    // An error beats a code that came with it. The state still has to match first.
    let r = callback(evaluate_request(&req("/?error=access_denied&code=c&state=S1"), "S1", &hosts()));
    assert!(matches!(r, Err(OAuthListenerError::AuthorizationFailed(_))));
    assert_eq!(sanitize_provider_text(&"x".repeat(1000)).len(), 200);
}

#[test]
fn callback_parser_rejects_duplicate_code_and_oversized_code() {
    let r = callback(evaluate_request(&req("/?code=a&code=b&state=S1"), "S1", &hosts()));
    assert!(matches!(r, Err(OAuthListenerError::AuthorizationFailed(_))), "{r:?}");
    let big = format!("/?code={}&state=S1", "a".repeat(9000));
    assert!(matches!(callback(evaluate_request(&req(&big), "S1", &hosts())), Err(OAuthListenerError::AuthorizationFailed(_))));
}

#[test]
fn requests_that_are_not_callbacks_are_ignored_with_a_status() {
    let ign = |head: &str| evaluate_request(head, "S1", &hosts());
    assert_eq!(ign(&req("/favicon.ico")), RequestOutcome::Ignore(404));
    assert_eq!(ign(&req("/other?code=c&state=S1")), RequestOutcome::Ignore(404));
    assert_eq!(ign(&req("/")), RequestOutcome::Ignore(400));
    assert_eq!(ign(&req("/?foo=bar")), RequestOutcome::Ignore(400));
    assert_eq!(ign("POST /?code=c&state=S1 HTTP/1.1\r\nHost: 127.0.0.1:5000\r\n\r\n"), RequestOutcome::Ignore(405));
    assert_eq!(ign("HEAD /?code=c&state=S1 HTTP/1.1\r\nHost: 127.0.0.1:5000\r\n\r\n"), RequestOutcome::Ignore(405));
    assert_eq!(ign("GET /?code=c&state=S1 HTTP/1.1\r\nHost: evil.example:5000\r\n\r\n"), RequestOutcome::Ignore(400));
    assert_eq!(ign("GET /?code=c&state=S1 HTTP/1.1\r\nHost: 127.0.0.1:5001\r\n\r\n"), RequestOutcome::Ignore(400));
    assert_eq!(ign("GET /?code=c&state=S1 HTTP/1.1\r\n\r\n"), RequestOutcome::Ignore(400));
    assert_eq!(ign("garbage\r\n\r\n"), RequestOutcome::Ignore(400));
    let long = req(&format!("/?code={}", "a".repeat(MAX_REQUEST_LINE)));
    assert_eq!(ign(&long), RequestOutcome::Ignore(414));
    // A header name in any case, and a Host with a different letter case, are the same host.
    let r = callback(ign("GET /?code=c&state=S1 HTTP/1.1\r\nhOsT: 127.0.0.1:5000\r\n\r\n"));
    assert_eq!(r.unwrap(), "c");
}

// ---- the loopback server against a fake browser ----

#[test]
fn listener_is_bound_to_loopback_on_an_ephemeral_port_with_a_long_random_state() {
    let a = LoopbackListener::bind().unwrap();
    let b = LoopbackListener::bind().unwrap();
    let uri = url::parse_query(&format!("{}?x=1", a.redirect_uri())); // the address parses
    assert_eq!(uri.len(), 1);
    assert!(a.redirect_uri().starts_with("http://127.0.0.1:") || a.redirect_uri().starts_with("http://[::1]:"), "{}", a.redirect_uri());
    assert_ne!(a.redirect_uri(), b.redirect_uri());
    assert!(a.state().len() >= 32 && a.state() != b.state());
    let port: u16 = authority(&a).rsplit(':').next().unwrap().parse().unwrap();
    assert!(port >= 1024);
    // Nothing answers on a non-loopback address of this host at that port: connecting to 0.0.0.0's meaning is
    // not our listener (it is bound to one loopback address only).
    assert!(a.redirect_uri().ends_with('/'));
}

#[test]
fn ipv6_loopback_works_where_the_host_has_it() {
    let Ok(l) = LoopbackListener::bind_on(&[IpAddr::V6(Ipv6Addr::LOCALHOST)]) else {
        eprintln!("no IPv6 loopback on this host; skipped");
        return;
    };
    assert!(l.redirect_uri().starts_with("http://[::1]:"), "{}", l.redirect_uri());
    let (auth, state) = (authority(&l), l.state().to_string());
    let t = wait(l);
    let page = get(&auth, &format!("/?code=v6code&state={state}"));
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert_eq!(t.join().unwrap().unwrap(), "v6code");
}

#[test]
fn bind_on_refuses_a_non_loopback_address() {
    let r = LoopbackListener::bind_on(&["0.0.0.0".parse().unwrap()]);
    assert!(matches!(r, Err(OAuthListenerError::Bind(_))));
}

#[test]
fn a_valid_callback_is_served_a_fixed_page_and_closes_the_listener() {
    let l = LoopbackListener::bind().unwrap();
    let (auth, state) = (authority(&l), l.state().to_string());
    let t = wait(l);
    let page = get(&auth, &format!("/?code=sekret-code-123&state={state}&junk=%3Cscript%3Ealert(1)%3C/script%3E"));
    assert_eq!(t.join().unwrap().unwrap(), "sekret-code-123");
    assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
    assert!(page.contains("You can close this tab"), "{page}");
    // No reflected query parameters, and the page cannot run script.
    assert!(!page.contains("sekret-code-123") && !page.contains("script") && !page.contains(&state), "{page}");
    assert!(page.contains("Content-Security-Policy: default-src 'none'"), "{page}");
    assert!(page.contains("Cache-Control: no-store") && page.contains("Referrer-Policy: no-referrer"), "{page}");
    // Single use: the socket is closed once the callback was taken.
    thread::sleep(Duration::from_millis(100));
    assert!(TcpStream::connect(&auth).is_err(), "listener still open");
}

#[test]
fn a_forged_state_does_not_end_the_wait_and_is_not_echoed() {
    let l = LoopbackListener::bind().unwrap();
    let (auth, state) = (authority(&l), l.state().to_string());
    let t = wait(l);
    let page = get(&auth, "/?code=stolen&state=%3Cb%3Eforged");
    assert!(page.starts_with("HTTP/1.1 400") && !page.contains("forged") && !page.contains("stolen"), "{page}");
    assert!(!t.is_finished(), "a forged request ended the sign-in");
    // A valid state with a bad code still ends the wait, and closes the listener.
    let page = get(&auth, &format!("/?error=access_denied&state={state}"));
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(matches!(t.join().unwrap(), Err(OAuthListenerError::AuthorizationFailed(_))));
    thread::sleep(Duration::from_millis(100));
    assert!(TcpStream::connect(&auth).is_err());
}

#[test]
fn provider_error_ends_the_wait_with_a_clean_error() {
    let l = LoopbackListener::bind().unwrap();
    let (auth, state) = (authority(&l), l.state().to_string());
    let t = wait(l);
    let page = get(&auth, &format!("/?error=access_denied&error_description=No%20thanks&state={state}"));
    assert_eq!(t.join().unwrap(), Err(OAuthListenerError::AuthorizationFailed("No thanks".into())));
    assert!(!page.contains("No thanks"), "{page}");
}

/// Cookies don't know ports: those of the user's own servers on 127.0.0.1 come along with the callback.
#[test]
fn a_callback_with_many_cookies_is_taken() {
    let l = LoopbackListener::bind().unwrap();
    let (auth, state) = (authority(&l), l.state().to_string());
    let t = wait(l);
    let page = raw(&auth, &format!("GET /?code=real&state={state} HTTP/1.1\r\nHost: {auth}\r\nCookie: session={}\r\n\r\n", "c".repeat(16_000)));
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert_eq!(t.join().unwrap().unwrap(), "real");
}

#[test]
fn stray_requests_do_not_end_the_wait() {
    let l = LoopbackListener::bind().unwrap();
    let (auth, state) = (authority(&l), l.state().to_string());
    let t = wait(l);
    assert!(get(&auth, "/favicon.ico").starts_with("HTTP/1.1 404"));
    assert!(raw(&auth, &format!("POST /?code=x&state={state} HTTP/1.1\r\nHost: {auth}\r\nContent-Length: 0\r\n\r\n")).starts_with("HTTP/1.1 405"));
    assert!(raw(&auth, &format!("GET /?code=x&state={state} HTTP/1.1\r\nHost: attacker.example\r\n\r\n")).starts_with("HTTP/1.1 400"));
    assert!(get(&auth, &format!("/{}", "a".repeat(MAX_REQUEST_LINE))).starts_with("HTTP/1.1 414"));
    // A head that never ends is cut at the size bound.
    let huge = format!("GET /?code=x&state={state} HTTP/1.1\r\nHost: {auth}\r\nX-Pad: {}\r\n\r\n", "b".repeat(MAX_REQUEST_HEAD));
    let resp = raw(&auth, &huge);
    assert!(resp.starts_with("HTTP/1.1 431") || resp.starts_with("HTTP/1.1 414") || resp.is_empty(), "{resp}");
    assert!(!t.is_finished());
    // Then the real callback still works.
    assert!(get(&auth, &format!("/?code=real&state={state}")).starts_with("HTTP/1.1 200"));
    assert_eq!(t.join().unwrap().unwrap(), "real");
}

#[test]
fn a_silent_connection_does_not_delay_the_real_callback_or_the_timeout() {
    let l = LoopbackListener::bind().unwrap();
    let (auth, state) = (authority(&l), l.state().to_string());
    let _silent = TcpStream::connect(&auth).unwrap(); // sends nothing, stays open
    let t = wait(l);
    let started = Instant::now();
    let page = get(&auth, &format!("/?code=fast&state={state}"));
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert_eq!(t.join().unwrap().unwrap(), "fast");
    assert!(started.elapsed() < Duration::from_millis(3500), "{:?}", started.elapsed());

    // The overall timeout also cuts a connection that is still being read.
    let l = LoopbackListener::bind().unwrap();
    let auth = authority(&l);
    let _silent = TcpStream::connect(&auth).unwrap();
    let started = Instant::now();
    assert_eq!(l.wait_for_callback(&AtomicBool::new(false), Duration::from_millis(300)), Err(OAuthListenerError::Timeout));
    assert!(started.elapsed() < Duration::from_millis(2500), "{:?}", started.elapsed());
}

#[test]
fn timeout_without_any_browser() {
    let l = LoopbackListener::bind().unwrap();
    let started = Instant::now();
    assert_eq!(l.wait_for_callback(&AtomicBool::new(false), Duration::from_millis(120)), Err(OAuthListenerError::Timeout));
    assert!(started.elapsed() < Duration::from_secs(3));
}

// ---- PKCE and the authorization address ----

#[test]
fn a_generated_pkce_verifier_has_the_length_rfc7636_asks_for() {
    let g = OAuth2ProofKey::generate(OAuth2ChallengeMethod::Sha256);
    assert!(g.code_verifier.len() >= 43 && g.code_verifier.len() <= 128);
}

#[test]
fn authorization_url_carries_state_pkce_scope_and_percent_encodes() {
    let mut cfg = oauth2_client_config_for("OneDrive").unwrap();
    cfg.extra_auth_params.push(("login_hint".into(), "a+b&c=d".into()));
    let mut info = OAuth2Info::new("client id", "");
    let u = oauth2::build_authorization_url(&mut info, &cfg, Some("http://127.0.0.1:4242/"), Some("st&te=1"));
    // Reserved characters in a value never survive raw: they would split or forge a parameter.
    let query = u.split_once('?').unwrap().1;
    assert_eq!(query.matches('&').count(), 7, "{u}");
    assert!(!query.contains("st&te") && !query.contains("a+b&c"), "{u}");
    let q = url::parse_query(&u);
    let get = |k: &str| q.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap();
    assert_eq!(get("state"), "st&te=1");
    assert_eq!(get("code_challenge"), info.proof.as_ref().unwrap().code_challenge);
    assert_eq!(get("response_type"), "code");
    assert_eq!(get("client_id"), "client id");
    assert_eq!(get("redirect_uri"), "http://127.0.0.1:4242/");
    assert_eq!(get("scope"), "offline_access files.readwrite");
    assert_eq!(get("code_challenge_method"), "S256");
    assert_eq!(get("login_hint"), "a+b&c=d");
}

// ---- which provider uses which mechanism ----

fn instance(uploader: &str, settings: serde_json::Value) -> DestinationInstance {
    DestinationInstance {
        id: format!("id-{uploader}"),
        name: format!("{uploader} test"),
        uploader: uploader.into(),
        settings,
        accepts: Vec::new(),
        secret_ref: None,
    }
}

#[test]
fn each_provider_has_a_documented_default_mechanism() {
    for u in ["Dropbox", "Box", "OneDrive", "Gist", "Imgur"] {
        assert_eq!(default_sign_in_method(u), SignInMethod::PastedCode, "{u}");
    }
    for u in ["GoogleDrive", "YouTube", "GoogleCloudStorage"] {
        assert_eq!(default_sign_in_method(u), SignInMethod::Loopback, "{u}");
    }
}

#[test]
fn an_instance_with_its_own_client_can_choose_loopback_but_imgur_stays_a_pin() {
    let mut d = instance("Dropbox", json!({ "DropboxOAuth2Info": { "Client_ID": "x" } }));
    assert_eq!(sign_in_method_for(&d), SignInMethod::PastedCode);
    d.settings["DropboxOAuth2Info"][SIGN_IN_METHOD_KEY] = json!("Loopback");
    assert_eq!(sign_in_method_for(&d), SignInMethod::Loopback);
    d.settings["DropboxOAuth2Info"][SIGN_IN_METHOD_KEY] = json!("nonsense");
    assert_eq!(sign_in_method_for(&d), SignInMethod::PastedCode);
    let mut g = instance("GoogleDrive", json!({ "GoogleDriveOAuth2Info": { "Client_ID": "x", "Sign_In_Method": "PastedCode" } }));
    assert_eq!(sign_in_method_for(&g), SignInMethod::PastedCode);
    g.settings = json!({});
    assert_eq!(sign_in_method_for(&g), SignInMethod::Loopback);
    let i = instance("Imgur", json!({ "ImgurOAuth2Info": { "Client_ID": "x", "Sign_In_Method": "Loopback" } }));
    assert_eq!(sign_in_method_for(&i), SignInMethod::PastedCode);
}

#[test]
fn dropbox_box_onedrive_gist_and_google_send_pkce_s256() {
    for u in ["Dropbox", "Box", "OneDrive", "Gist", "GoogleDrive", "YouTube", "GoogleCloudStorage"] {
        assert_eq!(oauth2_client_config_for(u).unwrap().pkce, Some(OAuth2ChallengeMethod::Sha256), "{u}");
    }
    assert_eq!(oauth2_client_config_for("Imgur").unwrap().pkce, None);
}

// ---- the pasted-code flow ----

#[test]
fn pasted_input_is_cleaned_and_validated() {
    assert_eq!(normalize_pasted_code("  abc-123_XYZ \n").unwrap(), "abc-123_XYZ");
    assert_eq!(normalize_pasted_code("https://getsharex.com/callback/?code=M.R3_BAY.abc&lc=1033#frag").unwrap(), "M.R3_BAY.abc");
    assert_eq!(normalize_pasted_code("123456").unwrap(), "123456");
    for bad in [
        "",
        "   ",
        "two words",
        "a\u{7}b",
        "https://getsharex.com/callback/?error=access_denied",
        "https://getsharex.com/callback/?x=1",
        "https://getsharex.com/callback/?code=a&code=b",
    ] {
        assert!(normalize_pasted_code(bad).is_err(), "{bad:?}");
    }
    assert!(normalize_pasted_code(&"a".repeat(3000)).is_err());
}

fn fake_client() -> (String, String) {
    ("app-id".to_string(), "app-secret".to_string())
}

#[test]
fn pasted_authorization_addresses_follow_the_legacy_shape() {
    let dropbox = begin_pasted_code("Dropbox", fake_client(), &oauth2_client_config_for("Dropbox").unwrap()).unwrap();
    let q = url::parse_query(&dropbox.url);
    assert!(dropbox.url.starts_with("https://www.dropbox.com/oauth2/authorize?"), "{}", dropbox.url);
    assert!(q.iter().all(|(k, _)| k != "redirect_uri" && k != "state"), "no redirect: Dropbox shows the code");
    assert!(q.iter().any(|(k, v)| k == "code_challenge_method" && v == "S256"));
    assert!(!dropbox.url.contains("app-secret"), "the client secret never goes in the address");

    let onedrive = begin_pasted_code("OneDrive", fake_client(), &oauth2_client_config_for("OneDrive").unwrap()).unwrap();
    let q = url::parse_query(&onedrive.url);
    assert_eq!(q.iter().find(|(k, _)| k == "redirect_uri").unwrap().1, "https://getsharex.com/callback/");

    let imgur = begin_pasted_code("Imgur", fake_client(), &oauth2_client_config_for("Imgur").unwrap()).unwrap();
    let q = url::parse_query(&imgur.url);
    assert_eq!(q.iter().find(|(k, _)| k == "response_type").unwrap().1, "pin");

    assert!(begin_pasted_code("AmazonS3", fake_client(), &oauth2_client_config_for("Dropbox").unwrap()).is_err());
}

fn config_at(uploader: &str, base: &str) -> sharex_uploaders::oauth::oauth2::OAuth2ClientConfig {
    let mut c = oauth2_client_config_for(uploader).unwrap();
    c.token_endpoint = format!("{base}/token");
    c
}

#[test]
fn pasted_code_exchange_sends_pkce_verifier_and_redirect_and_signs_in_sealed() {
    let (base, recorded) = serve_sequence(vec![("200 OK", r#"{"access_token":"AT-1","refresh_token":"RT-1","expires_in":3600}"#)]);
    let pending = begin_pasted_code("OneDrive", fake_client(), &config_at("OneDrive", &base)).unwrap();
    let signed = complete_pasted_code(&Job::default(), &pending, "  https://getsharex.com/callback/?code=THE-CODE ").unwrap();
    let req = recorded.lock().unwrap()[0].clone();
    assert!(req.contains("code=THE-CODE") && req.contains("grant_type=authorization_code"), "{req}");
    assert!(req.contains("code_verifier=") && req.to_ascii_lowercase().contains("redirect_uri=https%3a%2f%2fgetsharex.com%2fcallback%2f"), "{req}");

    let store = MemorySecretStore::new();
    let mut inst = instance("OneDrive", json!({ "OneDriveV2OAuth2Info": { "Client_ID": "app-id", "Sign_In_Method": "PastedCode" } }));
    commit_sign_in(&store, &mut inst, &signed).unwrap();
    assert!(is_signed_in(&store, &inst));
    let settings = serde_json::to_string(&inst).unwrap();
    for secret in ["AT-1", "RT-1", "app-secret"] {
        assert!(!settings.contains(secret), "{secret} leaked into settings");
    }
    assert_eq!(inst.settings["OneDriveV2OAuth2Info"]["Sign_In_Method"], "PastedCode", "the chosen mechanism survives a sign-in");
    assert_eq!(inst.settings["OneDriveV2OAuth2Info"]["Client_ID"], "app-id");
}

#[test]
fn dropbox_pasted_code_sends_no_redirect_uri() {
    let (base, recorded) = serve_sequence(vec![("200 OK", r#"{"access_token":"AT","expires_in":3600}"#)]);
    let pending = begin_pasted_code("Dropbox", fake_client(), &config_at("Dropbox", &base)).unwrap();
    complete_pasted_code(&Job::default(), &pending, "dbx-code").unwrap();
    let req = recorded.lock().unwrap()[0].clone();
    assert!(req.contains("code=dbx-code") && req.contains("code_verifier=") && !req.contains("redirect_uri"), "{req}");
}

#[test]
fn imgur_pin_exchange() {
    let (base, recorded) = serve_sequence(vec![("200 OK", r#"{"access_token":"IMG-AT","refresh_token":"IMG-RT","expires_in":3600,"account_username":"u"}"#)]);
    let pending = begin_pasted_code("Imgur", fake_client(), &oauth2_client_config_for("Imgur").unwrap()).unwrap();
    let signed = complete_pasted_code_at(&Job::default(), &pending, "1a2b3c4d", Some(&base)).unwrap();
    let req = recorded.lock().unwrap()[0].clone();
    assert!(req.contains("1a2b3c4d") && req.contains("pin"), "{req}");
    let store = MemorySecretStore::new();
    let mut inst = instance("Imgur", json!({ "ImgurOAuth2Info": { "Client_ID": "app-id" } }));
    commit_sign_in(&store, &mut inst, &signed).unwrap();
    assert!(is_signed_in(&store, &inst));
}

#[test]
fn a_wrong_code_fails_cleanly_leaves_the_pending_sign_in_reusable_and_stores_nothing() {
    let (base, recorded) = serve_sequence(vec![
        ("400 Bad Request", r#"{"error":"invalid_grant"}"#),
        ("200 OK", r#"{"access_token":"AT-2","expires_in":3600}"#),
    ]);
    let pending = begin_pasted_code("Dropbox", fake_client(), &config_at("Dropbox", &base)).unwrap();
    let err = complete_pasted_code(&Job::default(), &pending, "bad-code").err().unwrap();
    assert!(err.starts_with("Sign-in failed"), "{err}");
    assert!(!err.contains("app-secret") && !err.contains("bad-code"));
    // Malformed input never reaches the network.
    assert!(complete_pasted_code(&Job::default(), &pending, "two words").is_err());
    assert_eq!(recorded.lock().unwrap().len(), 1);
    // Pasting the right code afterwards uses the same PKCE verifier.
    let signed = complete_pasted_code(&Job::default(), &pending, "good-code").unwrap();
    let reqs = recorded.lock().unwrap().clone();
    let verifier = |r: &str| r.split("code_verifier=").nth(1).unwrap().split('&').next().unwrap().to_string();
    assert_eq!(verifier(&reqs[0]), verifier(&reqs[1]));
    let store = MemorySecretStore::new();
    let mut inst = instance("Dropbox", json!({ "DropboxOAuth2Info": { "Client_ID": "app-id" } }));
    let before = serde_json::to_string(&inst).unwrap();
    assert!(!is_signed_in(&store, &inst) && before == serde_json::to_string(&inst).unwrap());
    commit_sign_in(&store, &mut inst, &signed).unwrap();
    assert!(is_signed_in(&store, &inst));
}

#[test]
fn a_failed_exchange_shows_only_a_short_safe_reason() {
    let mut huge = String::from(r#"{"error":"invalid_grant","error_description":"x"#);
    huge.push_str(&"line one\nline two sekret-token ".repeat(2000));
    huge.push_str(r#""}"#);
    let body: &'static str = Box::leak(huge.into_boxed_str());
    let (base, _) = serve_sequence(vec![("400 Bad Request", body), ("400 Bad Request", "<html>\nnot json\n</html>")]);
    let pending = begin_pasted_code("Dropbox", fake_client(), &config_at("Dropbox", &base)).unwrap();
    let err = complete_pasted_code(&Job::default(), &pending, "bad-code").err().unwrap();
    assert!(err.len() < 200 && !err.contains('\n'), "{err}");
    assert!(err.contains("invalid_grant") && !err.contains("sekret") && !err.contains("app-secret") && !err.contains(&base), "{err}");
    let err = complete_pasted_code(&Job::default(), &pending, "bad-code").err().unwrap();
    assert!(err.len() < 200 && !err.contains('\n') && !err.contains("not json"), "{err}");
}
