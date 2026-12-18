//! YouTube Data API v3 OAuth 2.0 video uploader (`ShareX.UploadersLib/FileUploaders/YouTube.cs`).

use crate::UploadData;
use crate::config::{UploadersConfig, YouTubeVideoPrivacy};
use crate::http::{self, Body, Job, Method};
use crate::oauth::oauth2::{self, OAuth2ClientConfig};
use crate::oauth::{OAuth2Info, google_oauth2_config};
use crate::custom::{Interaction, YouTubeVideoOptions};
use crate::result::UploadResult;
use serde::{Deserialize, Serialize};
use sharex_l10n::{tr, uploaders as s};
use std::path::Path;

pub const API_BASE: &str = "https://www.googleapis.com";
pub const SCOPE: &str = "https://www.googleapis.com/auth/youtube.upload https://www.googleapis.com/auth/userinfo.profile";

/// Returns the standard Google OAuth 2.0 client configuration for YouTube.
pub fn oauth2_config() -> OAuth2ClientConfig {
    google_oauth2_config(SCOPE)
}

use crate::config::de_null_default;

fn serialize_privacy_lowercase<S>(privacy: &YouTubeVideoPrivacy, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(&privacy.name().to_ascii_lowercase())
}

/// `YouTubeVideoUpload` (`YouTube.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct YouTubeVideoUpload {
    pub snippet: YouTubeVideoSnippet,
    pub status: YouTubeVideoStatusUpload,
}

/// `YouTubeVideoResponse` (`YouTube.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct YouTubeVideoResponse {
    #[serde(deserialize_with = "de_null_default")]
    pub id: String,
    pub snippet: Option<YouTubeVideoSnippet>,
    pub status: Option<YouTubeVideoStatus>,
}

/// `YouTubeVideoSnippet` (`YouTube.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct YouTubeVideoSnippet {
    #[serde(deserialize_with = "de_null_default")]
    pub title: String,
    #[serde(deserialize_with = "de_null_default")]
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}

/// `YouTubeVideoStatus` (`YouTube.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct YouTubeVideoStatus {
    #[serde(rename = "privacyStatus")]
    pub privacy_status: YouTubeVideoPrivacy,
    #[serde(rename = "uploadStatus", deserialize_with = "de_null_default")]
    pub upload_status: String,
    #[serde(rename = "failureReason", deserialize_with = "de_null_default")]
    pub failure_reason: String,
    #[serde(rename = "rejectionReason", deserialize_with = "de_null_default")]
    pub rejection_reason: String,
}

impl YouTubeVideoStatus {
    pub const UPLOAD_FAILED: &'static str = "failed";
    pub const UPLOAD_REJECTED: &'static str = "rejected";
}

/// `YouTubeVideoStatusUpload` (`YouTube.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct YouTubeVideoStatusUpload {
    #[serde(rename = "privacyStatus", serialize_with = "serialize_privacy_lowercase")]
    pub privacy_status: YouTubeVideoPrivacy,
}

/// The options a YouTube upload starts from (`UploadCoreAsync`): the file name without its extension as the title,
/// no description, and the configured visibility.
pub fn default_options(file_name: &str, privacy: YouTubeVideoPrivacy) -> YouTubeVideoOptions {
    let title = Path::new(file_name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.to_string());
    YouTubeVideoOptions { title, description: String::new(), visibility: privacy }
}

/// Builds the JSON metadata payload for a YouTube multipart/related upload.
pub fn build_metadata(file_name: &str, privacy: YouTubeVideoPrivacy) -> String {
    build_metadata_for(&default_options(file_name, privacy))
}

/// [`build_metadata`] with the title, description and visibility of `options`.
pub fn build_metadata_for(options: &YouTubeVideoOptions) -> String {
    let payload = YouTubeVideoUpload {
        snippet: YouTubeVideoSnippet {
            title: options.title.clone(),
            description: options.description.clone(),
            tags: None,
        },
        status: YouTubeVideoStatusUpload {
            privacy_status: options.visibility,
        },
    };
    serde_json::to_string(&payload).unwrap_or_default()
}

/// Uploads `data` as `file_name` to YouTube (`YouTube.UploadCoreAsync`).
///
/// With `YouTubeShowDialog` on, `interaction` asks for the title, description and visibility first.
pub fn upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str, interaction: &dyn Interaction) -> UploadResult {
    // The refreshed token goes back to the caller to store (#1799).
    crate::oauth::refreshed::upload_refreshing(crate::oauth::OAuthAccount::YouTube, config, |auth| upload_with_auth(job, config, auth, data, file_name, interaction))
}

/// Uploads to YouTube with an explicit mutable [`OAuth2Info`] so refreshed tokens can be persisted.
pub fn upload_with_auth(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
    interaction: &dyn Interaction,
) -> UploadResult {
    upload_at(job, config, auth, data, file_name, API_BASE, interaction)
}

/// Uploads to YouTube against a configurable API base URL, for tests.
pub fn upload_at(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
    api_base: &str,
    interaction: &dyn Interaction,
) -> UploadResult {
    let oauth_cfg = oauth2::google_oauth2_config_at(SCOPE, api_base);
    upload_with_oauth_at(job, config, auth, &oauth_cfg, data, file_name, api_base, interaction)
}

/// Uploads to YouTube with explicit [`OAuth2ClientConfig`] and API base URL, for tests.
#[allow(clippy::too_many_arguments)]
pub fn upload_with_oauth_at(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&mut OAuth2Info>,
    oauth_cfg: &OAuth2ClientConfig,
    data: UploadData,
    file_name: &str,
    api_base: &str,
    interaction: &dyn Interaction,
) -> UploadResult {
    let mut result = UploadResult::default();
    let Some(bearer) = oauth2::authorized_bearer(job, &mut result.errors, auth, oauth_cfg, "YouTube") else {
        return result;
    };

    // Asked after the sign-in check, as C# asks it; a cancelled prompt uploads nothing (`UploadCoreAsync` returns
    // null) and stops the task.
    let mut options = default_options(file_name, config.youtube_privacy_type);
    if config.youtube_show_dialog {
        match interaction.youtube_video_options(&options) {
            Some(chosen) => options = chosen,
            None => {
                job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                return result;
            }
        }
    }
    let metadata = build_metadata_for(&options);
    let upload_url = format!(
        "{}/upload/youtube/v3/videos?part=id,snippet,status",
        api_base.trim_end_matches('/')
    );
    let body = Body::multipart_related(metadata, file_name, data);
    let Some(resp) = http::request(job, &mut result.errors, Method::Post, &upload_url, &[bearer], body) else {
        return result;
    };

    let ok = result.record_response(resp);
    if !ok {
        return result;
    }

    let Ok(video) = serde_json::from_str::<YouTubeVideoResponse>(&result.response) else {
        return result;
    };
    if video.id.is_empty() {
        return result;
    }
    result.is_success = true;
    result.url = if config.youtube_use_shortened_link {
        format!("https://youtu.be/{}", video.id)
    } else {
        format!("https://www.youtube.com/watch?v={}", video.id)
    };

    if let Some(status) = video.status {
        match status.upload_status.as_str() {
            YouTubeVideoStatus::UPLOAD_FAILED => {
                result.errors.push(tr(s::YouTube_Upload_failed).replace("{0}", &status.failure_reason));
            }
            YouTubeVideoStatus::UPLOAD_REJECTED => {
                result.errors.push(tr(s::YouTube_Upload_rejected).replace("{0}", &status.rejection_reason));
            }
            _ => {}
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oauth::{OAuth2Token, OAuthUserInfo};
    use std::sync::Mutex;
    use crate::test_server::serve_sequence;

    fn valid_oauth(access_token: &str, refresh_token: &str, expire_date: &str) -> OAuth2Info {
        OAuth2Info {
            client_id: "yt-cid".into(),
            client_secret: "yt-sec".into(),
            token: Some(OAuth2Token {
                access_token: access_token.into(),
                refresh_token: refresh_token.into(),
                expires_in: 3600,
                token_type: Some("Bearer".into()),
                scope: Some(String::new()),
                expire_date: Some(expire_date.into()),
            }),
            proof: None,
            legacy_proof: None,
            secret_ref: None,
        }
    }

    #[test]
    fn youtube_upload_short_and_standard_links_plus_status_errors() {
        let cfg_oauth = oauth2_config();
        assert_eq!(cfg_oauth.scope, SCOPE);

        let (base, recorded) = serve_sequence(vec![
            // 1. Standard watch URL (includes lowercase privacyStatus + null description for deserialization coverage)
            ("200 OK", r#"{"id":"vid-1","snippet":{"title":"my.clip","description":null},"status":{"privacyStatus":"unlisted","uploadStatus":"uploaded"}}"#),
            // 2. Expired token refresh + shortened youtu.be URL + failed upload status
            ("200 OK", r#"{"access_token":"yt-tok-2","expires_in":3600,"token_type":"Bearer"}"#),
            ("200 OK", r#"{"id":"vid-2","status":{"uploadStatus":"failed","failureReason":"codec"}}"#),
            // 3. Rejected upload status
            ("200 OK", r#"{"id":"vid-3","status":{"uploadStatus":"rejected","rejectionReason":"duplicate"}}"#),
        ]);

        let mut auth = valid_oauth("yt-tok-1", "yt-ref-1", "2099-01-01T00:00:00Z");
        let cfg1 = UploadersConfig {
            youtube_privacy_type: YouTubeVideoPrivacy::Unlisted,
            youtube_use_shortened_link: false,
            ..Default::default()
        };
        let res1 = upload_at(&Job::default(), &cfg1, Some(&mut auth), UploadData::from(b"MP4DATA".to_vec()), "my.clip.mp4", &base, &crate::NoInteraction);
        assert!(res1.is_success && res1.errors.is_empty(), "{:?}", res1.errors);
        assert_eq!(res1.url, "https://www.youtube.com/watch?v=vid-1");

        // Expired token + shortened link + uploadStatus=failed
        auth.token.as_mut().unwrap().expire_date = Some("2020-01-01T00:00:00Z".into());
        let cfg2 = UploadersConfig {
            youtube_privacy_type: YouTubeVideoPrivacy::Private,
            youtube_use_shortened_link: true,
            ..Default::default()
        };
        let res2 = upload_at(&Job::default(), &cfg2, Some(&mut auth), UploadData::from(b"VID2".to_vec()), "demo.webm", &base, &crate::NoInteraction);
        assert!(res2.is_success);
        assert_eq!(res2.url, "https://youtu.be/vid-2");
        assert_eq!(res2.errors, vec![tr(s::YouTube_Upload_failed).replace("{0}", "codec")]);
        assert_eq!(auth.token.as_ref().unwrap().access_token, "yt-tok-2");

        // uploadStatus=rejected
        let res3 = upload_at(&Job::default(), &cfg2, Some(&mut auth), UploadData::from(b"VID3".to_vec()), "dup.mp4", &base, &crate::NoInteraction);
        assert_eq!(res3.url, "https://youtu.be/vid-3");
        assert_eq!(res3.errors, vec![tr(s::YouTube_Upload_rejected).replace("{0}", "duplicate")]);

        let reqs = recorded.lock().unwrap();
        assert!(reqs[0].starts_with("POST /upload/youtube/v3/videos?part=id,snippet,status HTTP/1.1"), "{}", reqs[0]);
        assert!(reqs[0].contains("multipart/related; boundary="), "{}", reqs[0]);
        assert!(reqs[0].contains(r#""title":"my.clip""#) && reqs[0].contains(r#""description":"""#), "{}", reqs[0]);
        assert!(reqs[0].contains(r#""privacyStatus":"unlisted""#), "{}", reqs[0]);
        assert!(reqs[1].starts_with("POST /token HTTP/1.1"), "{}", reqs[1]);
        assert!(reqs[2].contains(r#""title":"demo""#) && reqs[2].contains(r#""privacyStatus":"private""#), "{}", reqs[2]);
    }

    /// Answers the YouTube video options prompt with what it was given, and records what it was asked with.
    struct Answer(Option<YouTubeVideoOptions>, Mutex<Vec<YouTubeVideoOptions>>);

    impl Interaction for Answer {
        fn youtube_video_options(&self, options: &YouTubeVideoOptions) -> Option<YouTubeVideoOptions> {
            self.1.lock().unwrap().push(options.clone());
            self.0.clone()
        }
    }

    #[test]
    fn the_video_options_prompt_sets_title_description_and_visibility() {
        let (base, recorded) = serve_sequence(vec![("200 OK", r#"{"id":"vid-9","status":{"uploadStatus":"uploaded"}}"#)]);
        let mut auth = valid_oauth("yt-tok", "yt-ref", "2099-01-01T00:00:00Z");
        let cfg = UploadersConfig { youtube_privacy_type: YouTubeVideoPrivacy::Private, youtube_show_dialog: true, ..Default::default() };
        let chosen = YouTubeVideoOptions { title: "My \"clip\"".into(), description: "Line 1\nLine 2".into(), visibility: YouTubeVideoPrivacy::Unlisted };
        let answer = Answer(Some(chosen), Mutex::new(Vec::new()));
        let res = upload_at(&Job::default(), &cfg, Some(&mut auth), UploadData::from(b"VID".to_vec()), "clip.final.mp4", &base, &answer);
        assert!(res.is_success, "{:?}", res.errors);
        // It opened with the file name without its extension, no description and the configured visibility.
        let asked = YouTubeVideoOptions { title: "clip.final".into(), description: String::new(), visibility: YouTubeVideoPrivacy::Private };
        assert_eq!(*answer.1.lock().unwrap(), [asked]);
        let reqs = recorded.lock().unwrap();
        assert!(reqs[0].contains(r#""title":"My \"clip\"""#), "{}", reqs[0]);
        assert!(reqs[0].contains(r#""description":"Line 1\nLine 2""#), "{}", reqs[0]);
        assert!(reqs[0].contains(r#""privacyStatus":"unlisted""#), "{}", reqs[0]);
    }

    #[test]
    fn a_cancelled_video_options_prompt_uploads_nothing_and_stops_the_task() {
        let mut auth = valid_oauth("yt-tok", "yt-ref", "2099-01-01T00:00:00Z");
        let cfg = UploadersConfig { youtube_show_dialog: true, ..Default::default() };
        let job = Job::default();
        let answer = Answer(None, Mutex::new(Vec::new()));
        // No server: a request would fail with an error.
        let res = upload_at(&job, &cfg, Some(&mut auth), UploadData::from(b"VID".to_vec()), "clip.mp4", "http://127.0.0.1:9", &answer);
        assert!(!res.is_success && res.errors.is_empty() && res.url.is_empty(), "{:?}", res.errors);
        assert!(job.is_cancelled());
        // With the prompt off it isn't asked.
        let cfg = UploadersConfig { youtube_show_dialog: false, ..Default::default() };
        let quiet = Answer(None, Mutex::new(Vec::new()));
        let _ = upload_at(&Job::default(), &cfg, Some(&mut auth), UploadData::from(b"VID".to_vec()), "clip.mp4", "http://127.0.0.1:9", &quiet);
        assert!(quiet.1.lock().unwrap().is_empty());
    }

    #[test]
    fn youtube_config_roundtrip() {
        let cfg = UploadersConfig {
            youtube_user_info: Some(OAuthUserInfo {
                sub: "123".into(),
                name: "Tester".into(),
                ..Default::default()
            }),
            youtube_privacy_type: YouTubeVideoPrivacy::Private,
            youtube_use_shortened_link: true,
            youtube_show_dialog: true,
            ..Default::default()
        };
        let json = serde_json::to_value(&cfg).unwrap();
        assert_eq!(json["YouTubeUserInfo"]["name"], "Tester");
        assert_eq!(json["YouTubePrivacyType"], "Private");
        assert_eq!(json["YouTubeUseShortenedLink"], true);
        assert_eq!(json["YouTubeShowDialog"], true);
        let parsed: UploadersConfig = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.youtube_user_info, cfg.youtube_user_info);
        assert_eq!(parsed.youtube_privacy_type, YouTubeVideoPrivacy::Private);
        assert!(parsed.youtube_use_shortened_link);
        assert!(parsed.youtube_show_dialog);
    }
}
