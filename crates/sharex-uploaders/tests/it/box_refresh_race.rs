//! #1810: the uploads of a batch that start with the same expired Box token share one refresh.

use sharex_uploaders::UploadData;
use crate::support;
use sharex_uploaders::box_storage::upload_config_at;
use sharex_uploaders::oauth::{OAuth2Info, OAuth2Token, OAuthAccount};
use sharex_uploaders::{Job, UploadersConfig};
use std::thread;

/// Box takes a refresh token once, so of the uploads that start with the same expired token only one can refresh it:
/// the others are refused with "Refreshing the access token failed." The uploads of a batch share the refresh, so
/// all of them are uploaded and the token is refreshed once.
#[test]
fn concurrent_box_uploads_share_one_refresh() {
    let (base, server) = support::serve_box_rotating();
    let token_url = format!("{base}/token");
    let expired = OAuth2Token {
        access_token: "box-access-1".into(),
        refresh_token: "box-refresh-1".into(),
        expires_in: 3600,
        expire_date: Some("2020-01-01T00:00:00Z".into()),
        ..Default::default()
    };
    // The settings of the account: every upload task copies them when it starts, and the copies share the refreshes.
    let settings = UploadersConfig {
        box_oauth2_info: Some(OAuth2Info { token: Some(expired), ..OAuth2Info::new("box-cid", "box-sec") }),
        box_share: false,
        ..Default::default()
    };

    let uploads = 8;
    let mut handles = Vec::new();
    for i in 0..uploads {
        let settings = settings.clone();
        let base = base.clone();
        let token_url = token_url.clone();
        handles.push(thread::spawn(move || {
            upload_config_at(
                &Job::default(),
                &settings,
                UploadData::from(format!("DATA{i}").into_bytes()),
                "a.png",
                &base,
                &base,
                &token_url,
            )
        }));
    }
    let results: Vec<_> = handles.into_iter().map(|handle| handle.join().unwrap()).collect();

    for result in &results {
        assert!(result.is_success, "{:?}", result.errors);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert!(result.url.starts_with("https://app.box.com/files/"), "{}", result.url);
    }
    // The token is refreshed once: Box takes a refresh token once, so the other uploads would be refused.
    assert_eq!(server.refreshes(), ["box-refresh-1"], "the token is refreshed once");
    // Every upload was sent with the access token the refresh gave.
    let sent = server.uploads();
    assert_eq!(sent.len(), uploads, "{sent:?}");
    assert!(sent.iter().all(|token| token == "box-access-2"), "{sent:?}");
    // Every upload reports the token it ended with, so the app can store the one the refresh gave.
    for result in &results {
        let refreshed = result.refreshed_oauth.as_ref().expect("the refreshed token comes back");
        assert_eq!(refreshed.account, OAuthAccount::Box);
        assert_eq!(refreshed.token.refresh_token, "box-refresh-2");
    }
    // The app stores it once (a compare-and-swap): the second one finds the account already stored.
    let mut stored = settings.clone();
    assert!(results[0].refreshed_oauth.as_ref().unwrap().store_into(&mut stored));
    assert_eq!(
        stored.box_oauth2_info.as_ref().unwrap().token.as_ref().unwrap().refresh_token,
        "box-refresh-2"
    );
    assert!(!results[1].refreshed_oauth.as_ref().unwrap().store_into(&mut stored));
}
