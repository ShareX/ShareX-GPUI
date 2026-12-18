use sharex_uploaders::UploadData;
use base64::Engine as _;
use serde_json::Value;
use sharex_uploaders::config::{
    PastebinExpiration, PastebinPrivacy, PastebinSettings, PrivateBinExpiration, PrivateBinFormat, PrivateBinSettings,
};
use sharex_uploaders::crypto;
use sharex_uploaders::instances::{DestinationInstance, apply_instance_to_config, snapshot_settings_from_config};
use sharex_uploaders::text_hosts::{
    SlexySettings, one_time_secret_upload_at, paste2_to, paste2_upload_at, paste_ee_upload_at, pastebin_login_at,
    pastebin_syntax_list, pastebin_to, pastebin_upload_at, pastie_upload_at, private_bin_upload_at, slexy_to,
    slexy_upload_at, upaste_upload_at,
};
use sharex_uploaders::{DataKind, Destinations, Interaction, Job, NoInteraction, UploadersConfig, upload};
use std::collections::HashMap;
use std::io::Write as _;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Clone, Debug)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

type MockResponse = (&'static str, Vec<(&'static str, String)>, String);

fn serve_responses(responses: Vec<MockResponse>) -> (String, Arc<Mutex<Vec<CapturedRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let cap_clone = captured.clone();

    thread::spawn(move || {
        for (status, extra_headers, body_text) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            cap_clone.lock().unwrap().push(req);

            let mut resp = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body_text.len());
            for (k, v) in extra_headers {
                resp.push_str(&format!("{k}: {v}\r\n"));
            }
            resp.push_str("\r\n");
            resp.push_str(&body_text);
            stream.write_all(resp.as_bytes()).unwrap();
        }
    });

    (format!("http://127.0.0.1:{}", addr.port()), captured)
}

fn read_http_request(stream: &mut impl std::io::Read) -> CapturedRequest {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let mut header_end = None;
    let mut content_length = 0usize;

    loop {
        let n = stream.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if header_end.is_none()
            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let head = String::from_utf8_lossy(&raw[..pos]);
            for line in head.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && raw.len() >= end + content_length
        {
            break;
        }
    }

    let end = header_end.unwrap_or(raw.len());
    let head = String::from_utf8_lossy(&raw[..end]);
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let body = raw[end..raw.len().min(end + content_length)].to_vec();
    CapturedRequest { method, path, headers, body }
}

#[test]
fn pastebin_login_upload_raw_and_syntax_list() {
    let syntax = pastebin_syntax_list();
    assert!(syntax.iter().any(|s| s.name == "None" && s.value == "text"));
    assert!(syntax.iter().any(|s| s.value == "rust" && s.name == "Rust"));

    let (base, reqs) = serve_responses(vec![
        ("200 OK", vec![], "user_key_xyz".into()),
        ("200 OK", vec![], "https://pastebin.com/AbCdEf12".into()),
        ("200 OK", vec![], "https://pastebin.com/Zz99Yy88".into()),
        ("200 OK", vec![], "Bad API request, invalid api_dev_key".into()),
    ]);

    let job = Job::default();
    let mut settings = PastebinSettings {
        username: Some("alice".into()),
        password: Some("secret".into()),
        exposure: PastebinPrivacy::Private,
        expiration: PastebinExpiration::W1,
        title: Some("snippet.rs".into()),
        text_format: Some("rust".into()),
        user_key: None,
        raw_url: true,
    };

    let mut errors = Vec::new();
    assert!(pastebin_login_at(&job, &mut errors, "dev123", &mut settings, &format!("{base}/api_login.php")));
    assert_eq!(settings.user_key.as_deref(), Some("user_key_xyz"));

    let raw_res = pastebin_upload_at(
        &job,
        &settings,
        "dev123",
        "text",
        "fn main() {}",
        &format!("{base}/api_post.php"),
        &format!("{base}/raw/"),
    );
    assert!(raw_res.is_success);
    assert_eq!(raw_res.url, format!("{base}/raw/AbCdEf12"));

    settings.raw_url = false;
    let normal_res = pastebin_upload_at(
        &job,
        &settings,
        "dev123",
        "text",
        "fn main() {}",
        &format!("{base}/api_post.php"),
        &format!("{base}/raw/"),
    );
    assert!(normal_res.is_success);
    assert_eq!(normal_res.url, "https://pastebin.com/Zz99Yy88");

    let bad_res = pastebin_upload_at(
        &job,
        &settings,
        "bad",
        "text",
        "fn main() {}",
        &format!("{base}/api_post.php"),
        &format!("{base}/raw/"),
    );
    assert!(!bad_res.is_success);
    assert!(bad_res.url.is_empty());
    assert!(bad_res.errors.iter().any(|e| e.contains("Bad API request")));

    let captured = reqs.lock().unwrap();
    assert_eq!(captured[0].method, "POST");
    assert_eq!(captured[0].path, "/api_login.php");
    assert_eq!(captured[1].path, "/api_post.php");
    let login_body = String::from_utf8_lossy(&captured[0].body);
    assert!(login_body.contains("api_dev_key") && login_body.contains("dev123"));
    assert!(login_body.contains("alice") && login_body.contains("secret"));
    let post_body = String::from_utf8_lossy(&captured[1].body);
    assert!(post_body.contains("user_key_xyz"));
    assert!(post_body.contains("rust"));
    assert!(post_body.contains("1W"));
    assert!(post_body.contains("\"api_paste_private\"\r\n\r\n2\r\n"));
}

#[test]
fn paste2_slexy_and_pastie_capture_redirect_response_url() {
    let (base, reqs) = serve_responses(vec![
        ("302 Found", vec![("Location", "/p12345".into())], String::new()),
        ("200 OK", vec![], "paste2 ok".into()),
        ("302 Found", vec![("Location", "/view/slexy99".into())], String::new()),
        ("200 OK", vec![], "slexy ok".into()),
        ("302 Found", vec![("Location", "/pastes/98765".into())], String::new()),
        ("200 OK", vec![], "pastie ok".into()),
    ]);

    let job = Job::default();
    let p2 = paste2_upload_at(&job, "hello paste2", "rust", "demo", &format!("{base}/paste2"));
    assert!(p2.is_success);
    assert_eq!(p2.url, format!("{base}/p12345"));

    let sx = slexy_upload_at(
        &job,
        "hello slexy",
        &SlexySettings { text_format: "python".into(), is_private: false, ..Default::default() },
        &format!("{base}/slexy"),
    );
    assert!(sx.is_success);
    assert_eq!(sx.url, format!("{base}/view/slexy99"));

    let cfg = UploadersConfig { pastie_is_public: true, ..Default::default() };
    let pt = pastie_upload_at(&job, &cfg, "hello pastie", &format!("{base}/pastes"));
    assert!(pt.is_success);
    assert_eq!(pt.url, format!("{base}/pastes/98765"));

    let captured = reqs.lock().unwrap();
    let slexy_body = String::from_utf8_lossy(&captured[2].body);
    assert!(slexy_body.contains("hello slexy"));
    assert!(slexy_body.contains("Submit Paste"));
    assert_eq!(captured[4].headers.get("content-type").map(String::as_str), Some("application/x-www-form-urlencoded"));
    let pastie_body = String::from_utf8_lossy(&captured[4].body);
    assert!(pastie_body.contains("paste[body]=hello+pastie") || pastie_body.contains("paste%5Bbody%5D") || pastie_body.contains("paste[body]=hello"));
    assert!(pastie_body.contains("paste[restricted]=0"));
    assert!(pastie_body.contains("paste[authorization]=burger"));
}

/// The value of a multipart form field in a captured body.
fn multipart_field(body: &[u8], name: &str) -> Option<String> {
    let body = String::from_utf8_lossy(body);
    let start = body.find(&format!("name=\"{name}\"\r\n\r\n"))? + name.len() + 11;
    let len = body[start..].find("\r\n")?;
    Some(body[start..start + len].to_string())
}

/// #1761: the task's text format (`AdvancedSettings.TextFormat`, handed over as `TaskReferenceHelper.TextFormat`) is
/// what Paste2 and Slexy send, and what Pastebin sends when its own format is empty; Pastebin's own format wins
/// otherwise (`PastebinTextUploaderService.CreateUploader`).
#[test]
fn text_hosts_send_the_task_text_format() {
    let (base, reqs) = serve_responses((0..8).map(|_| ("200 OK", vec![], "ok".to_string())).collect());
    let job = Job::default();
    let post = |cfg: &UploadersConfig| {
        paste2_to(&job, cfg, "a", &format!("{base}/paste2"));
        slexy_to(&job, cfg, "a", &format!("{base}/slexy"));
        pastebin_to(&job, cfg, "dev", "a", &format!("{base}/pastebin"), &format!("{base}/raw/"));
    };

    // The defaults: a task and Pastebin both say "text".
    let default = UploadersConfig::default();
    assert_eq!(default.task_text_format, "text");
    post(&default);

    // A task set to csharp: Paste2 and Slexy take it, Pastebin keeps its own "text".
    let mut cfg = UploadersConfig { task_text_format: "csharp".into(), ..Default::default() };
    post(&cfg);
    // Pastebin with no format of its own, or an empty one, takes the task's.
    cfg.pastebin_settings.text_format = None;
    pastebin_to(&job, &cfg, "dev", "a", &format!("{base}/pastebin"), &format!("{base}/raw/"));
    cfg.pastebin_settings.text_format = Some(String::new());
    pastebin_to(&job, &cfg, "dev", "a", &format!("{base}/pastebin"), &format!("{base}/raw/"));

    let captured = reqs.lock().unwrap();
    let sent: Vec<(String, Option<String>)> = captured
        .iter()
        .map(|r| {
            let field = match r.path.as_str() {
                "/paste2" => "lang",
                "/slexy" => "language",
                _ => "api_paste_format",
            };
            (r.path.clone(), multipart_field(&r.body, field))
        })
        .collect();
    let want = [
        ("/paste2", "text"),
        ("/slexy", "text"),
        ("/pastebin", "text"),
        ("/paste2", "csharp"),
        ("/slexy", "csharp"),
        ("/pastebin", "text"),
        ("/pastebin", "csharp"),
        ("/pastebin", "csharp"),
    ];
    let want: Vec<(String, Option<String>)> = want.iter().map(|(p, f)| (p.to_string(), Some(f.to_string()))).collect();
    assert_eq!(sent, want);
}

/// A Paste2 or Slexy instance with settings of its own goes through the flat merge, which rebuilds the config through
/// JSON (and, sealed, blanks the base's credentials the same way): the task's text format still reaches the upload.
#[test]
fn task_text_format_survives_instance_settings() {
    use sharex_uploaders::instance_secrets::{save_instance_secrets, try_apply_instance_to_config_with_secrets};
    use sharex_uploaders::oauth::MemorySecretStore;

    let base = UploadersConfig { task_text_format: "csharp".into(), ..Default::default() };
    let store = MemorySecretStore::new();
    for uploader in ["Paste2", "Slexy"] {
        let mut inst = DestinationInstance {
            id: "inst-1".into(),
            name: uploader.into(),
            uploader: uploader.into(),
            settings: serde_json::json!({ "Note": "x" }),
            accepts: vec![],
            secret_ref: None,
        };
        assert_eq!(apply_instance_to_config(&base, &inst).0.task_text_format, "csharp", "{uploader}");
        let secrets = [("Other".to_string(), "y".to_string())].into_iter().collect();
        inst.secret_ref = save_instance_secrets(&store, uploader, &inst.id, &secrets).unwrap();
        let (sealed, _) = try_apply_instance_to_config_with_secrets(&base, &inst, Some(&store)).unwrap();
        assert_eq!(sealed.task_text_format, "csharp", "{uploader} sealed");
    }
}

/// The task's text format is handed over per upload, never saved with or read from the uploaders file.
#[test]
fn task_text_format_is_not_a_saved_setting() {
    let cfg = UploadersConfig { task_text_format: "csharp".into(), ..Default::default() };
    let json = serde_json::to_value(&cfg).unwrap();
    assert!(json.get("TaskTextFormat").is_none());
    let read: UploadersConfig = serde_json::from_str(r#"{"TaskTextFormat":"cpp"}"#).unwrap();
    assert_eq!(read.task_text_format, "text");
}

#[test]
fn paste_ee_upaste_and_onetimesecret_work_and_handle_errors() {
    let (base, reqs) = serve_responses(vec![
        ("201 Created", vec![], r#"{"id":"abc","link":"https://paste.ee/p/abc"}"#.into()),
        ("200 OK", vec![], r#"{"status":"success","paste":{"link":"https://upaste.me/xyz"}}"#.into()),
        ("200 OK", vec![], r#"{"status":"error","error":"Invalid token"}"#.into()),
        ("200 OK", vec![], r#"{"secret_key":"sec777"}"#.into()),
    ]);

    let job = Job::default();
    let mut cfg = UploadersConfig::default();

    // Missing Paste.ee key reports localized error before network I/O. A build with the built-in key (a local
    // `APIKeysLocal.env`) has no missing key to report.
    if sharex_uploaders::api_keys::PASTE_EE_KEY.is_empty() {
        let missing_key = paste_ee_upload_at(&job, &cfg, "hello", &format!("{base}/v1/pastes"));
        assert!(!missing_key.is_success);
        assert!(!missing_key.errors.is_empty());
    }

    cfg.paste_ee_user_key = "pe-key-123".into();
    cfg.paste_ee_encrypt_paste = true;
    let pe = paste_ee_upload_at(&job, &cfg, "secret text", &format!("{base}/v1/pastes"));
    assert!(pe.is_success);
    assert_eq!(pe.url, "https://paste.ee/p/abc");

    cfg.upaste_user_key = "up-bearer".into();
    cfg.upaste_is_public = true;
    let up_ok = upaste_upload_at(&job, &cfg, "hello upaste", &format!("{base}/upaste"));
    assert!(up_ok.is_success);
    assert_eq!(up_ok.url, "https://upaste.me/xyz");

    let up_err = upaste_upload_at(&job, &cfg, "hello upaste", &format!("{base}/upaste"));
    assert!(!up_err.is_success);
    assert_eq!(up_err.errors, vec!["Invalid token"]);

    cfg.one_time_secret_api_username = "otsuser".into();
    cfg.one_time_secret_api_key = "otskey".into();
    let ots = one_time_secret_upload_at(&job, &cfg, "burn me", &format!("{base}/share"), "https://onetimesecret.com/secret/");
    assert!(ots.is_success);
    assert_eq!(ots.url, "https://onetimesecret.com/secret/sec777");

    let captured = reqs.lock().unwrap();
    assert_eq!(captured[0].headers.get("x-auth-token").map(String::as_str), Some("pe-key-123"));
    let pe_json: Value = serde_json::from_slice(&captured[0].body).unwrap();
    assert_eq!(pe_json["encrypted"], true);
    assert_eq!(pe_json["sections"][0]["contents"], "secret text");
    assert_eq!(captured[1].headers.get("authorization").map(String::as_str), Some("Bearer up-bearer"));
    let expected_basic = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("otsuser:otskey"));
    assert_eq!(captured[3].headers.get("authorization").map(String::as_str), Some(expected_basic.as_str()));
}

#[test]
fn private_bin_encrypts_payload_decryptable_by_url_fragment_and_password() {
    let (base, reqs) = serve_responses(vec![
        (
            "200 OK",
            vec![],
            r#"{"status":0,"id":"pbin01","url":"/?pbin01","deletetoken":"deltok99"}"#.into(),
        ),
        ("401 Unauthorized", vec![], "Auth required".into()),
    ]);

    let job = Job::default();
    let settings = PrivateBinSettings {
        username: Some("puser".into()),
        password: Some("ppass".into()),
        burn_after_reading: true,
        expiration: PrivateBinExpiration::H1,
        format: PrivateBinFormat::Markdown,
        custom_url: format!("{base}/"),
        paste_password: "extra-password".into(),
    };

    let res = private_bin_upload_at(&job, &settings, "# Private Markdown\nLine 2");
    assert!(res.is_success);
    let (base_res, key_fragment) = res.url.split_once('#').expect("PrivateBin URL must carry Base58 key fragment");
    assert_eq!(base_res, format!("{base}/?pbin01"));
    assert_eq!(res.deletion_url, format!("{base}/?pasteid=pbin01&deletetoken=deltok99"));

    let unauth = private_bin_upload_at(&job, &settings, "secret");
    assert!(!unauth.is_success);
    assert!(unauth.errors.iter().any(|e| e.to_lowercase().contains("authorization")));

    let captured = reqs.lock().unwrap();
    assert_eq!(captured[0].headers.get("x-requested-with").map(String::as_str), Some("JSONHttpRequest"));
    let expected_basic = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("puser:ppass"));
    assert_eq!(captured[0].headers.get("authorization").map(String::as_str), Some(expected_basic.as_str()));

    // Verify wire JSON format & decrypt `ct` back using Base58 URL key + `extra-password`.
    let body: Value = serde_json::from_slice(&captured[0].body).unwrap();
    assert_eq!(body["v"], 2);
    assert_eq!(body["meta"]["expire"], "1hour");
    assert_eq!(body["adata"][1], "markdown");
    assert_eq!(body["adata"][3], 1);

    let iv_b64 = body["adata"][0][0].as_str().unwrap();
    let salt_b64 = body["adata"][0][1].as_str().unwrap();
    let iterations = body["adata"][0][2].as_u64().unwrap() as u32;
    let ct_b64 = body["ct"].as_str().unwrap();

    let iv_vec = base64::engine::general_purpose::STANDARD.decode(iv_b64).unwrap();
    let iv: [u8; 16] = iv_vec.try_into().unwrap();
    let salt = base64::engine::general_purpose::STANDARD.decode(salt_b64).unwrap();
    let ct = base64::engine::general_purpose::STANDARD.decode(ct_b64).unwrap();

    let mut key_bytes = crypto::base58_decode(key_fragment).unwrap();
    key_bytes.extend_from_slice(b"extra-password");
    let derived = crypto::pbkdf2_hmac_sha256(&key_bytes, &salt, iterations, 32);
    let aes_key: [u8; 32] = derived.try_into().unwrap();

    let plaintext = crypto::aes256_cbc_decrypt(&aes_key, &iv, &ct).unwrap();
    let decrypted_json: Value = serde_json::from_slice(&plaintext).unwrap();
    assert_eq!(decrypted_json["paste"], "# Private Markdown\nLine 2");
}

#[test]
fn dispatch_and_instances_support_text_hosts() {
    let (base, _reqs) = serve_responses(vec![("200 OK", vec![], r#"{"secret_key":"k99"}"#.into())]);
    // Unknown destination error stops cleanly and multi-instance Pastebin/PrivateBin snapshot & apply work.
    let mut cfg = UploadersConfig::default();
    cfg.pastebin_settings.raw_url = true;
    let snap = snapshot_settings_from_config("Pastebin", &cfg);
    assert_eq!(snap["RawURL"], true);

    let inst = DestinationInstance {
        id: "inst-pb".into(),
        name: "My Pastebin".into(),
        uploader: "Pastebin".into(),
        settings: serde_json::json!({ "Exposure": "Public", "RawURL": false, "TextFormat": "rust" }),
        accepts: vec![],
        secret_ref: None,
    };
    let (overlaid, _) = apply_instance_to_config(&cfg, &inst);
    assert_eq!(overlaid.pastebin_settings.exposure, PastebinPrivacy::Public);
    assert!(!overlaid.pastebin_settings.raw_url);
    assert_eq!(overlaid.pastebin_settings.text_format.as_deref(), Some("rust"));

    // Dispatch through `upload()` for Text kind with PrivateBin (unconfigured local port only fails on HTTP or hits mock).
    let mut cfg_pbin = UploadersConfig::default();
    cfg_pbin.private_bin_settings.custom_url = format!("{base}/");
    let ots_res = one_time_secret_upload_at(&Job::default(), &cfg, "x", &format!("{base}/share"), "https://onetimesecret.com/secret/");
    assert!(ots_res.is_success);
    let dests = Destinations {
        image: "Imgur".into(),
        image_file: "Dropbox".into(),
        text: "Paste_ee".into(),
        text_file: "Dropbox".into(),
        file: "Dropbox".into(),
        url_shortener: "Isgd".into(),
    };
    // With the built-in Paste.ee key this would upload to paste.ee itself, so it only runs in a build without it.
    if sharex_uploaders::api_keys::PASTE_EE_KEY.is_empty() {
        let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
        let res = upload(&Job::default(), &cfg_pbin, &dests, DataKind::Text, UploadData::from(b"hi".to_vec()), "a.txt", &interaction);
        assert!(!res.errors.is_empty());
        assert!(res.errors.iter().any(|e| e.to_lowercase().contains("api key")));
    }
}
