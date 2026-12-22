//! Mock HTTP server and cryptographic tests for UP-26 built-in file hosts:
//! Puush, MEGA, MediaFire, SendSpace, ImgFish, Streamable, s-ul, LobFile (Lithiio),
//! transfer.sh, Plik, Pushbullet, and Hostr (Localhostr).

use sharex_uploaders::UploadData;
use base64::Engine as _;
use serde_json::{Value, json};
use sharex_uploaders::config::{
    AccountType, ImgFishSettings, MegaFolderInfo, PlikSettings, PushbulletDevice, PushbulletSettings, UploadersConfig,
};
use sharex_uploaders::{crypto, file_hosts, mega, upload_file_to, Job, NoInteraction};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug)]
struct RecordedReq {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl RecordedReq {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn body_str(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

struct MockResp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl MockResp {
    fn ok_text(text: impl Into<String>) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type".into(), "text/plain".into())],
            body: text.into().into_bytes(),
        }
    }

    fn ok_json(v: Value) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: v.to_string().into_bytes(),
        }
    }

    fn ok_bytes(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type".into(), "application/octet-stream".into())],
            body,
        }
    }
}

fn read_http_request(stream: &mut std::net::TcpStream) -> RecordedReq {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut tmp).unwrap();
        assert!(n > 0, "unexpected EOF before headers");
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end - 4]);
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap().to_string();
    let target = parts.next().unwrap().to_string();
    let mut headers = Vec::new();
    let mut content_len = 0usize;
    let mut chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim().to_string();
            let v = v.trim().to_string();
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.parse().unwrap_or(0);
            }
            if k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            }
            headers.push((k, v));
        }
    }
    let mut body = buf[header_end..].to_vec();
    if chunked {
        let mut raw = body;
        while !raw.windows(5).any(|w| w == b"0\r\n\r\n") {
            let n = stream.read(&mut tmp).unwrap();
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&tmp[..n]);
        }
        body = decode_chunked(&raw);
    } else {
        while body.len() < content_len {
            let n = stream.read(&mut tmp).unwrap();
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
        }
        body.truncate(content_len);
    }
    RecordedReq { method, target, headers, body }
}

fn decode_chunked(mut raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = raw.windows(2).position(|w| w == b"\r\n") {
        let size_str = String::from_utf8_lossy(&raw[..pos]);
        let size = usize::from_str_radix(size_str.trim(), 16).unwrap_or(0);
        raw = &raw[pos + 2..];
        if size == 0 {
            break;
        }
        out.extend_from_slice(&raw[..size.min(raw.len())]);
        raw = &raw[(size + 2).min(raw.len())..];
    }
    out
}

fn spawn_server<F>(count: usize, handler: F) -> (String, Arc<Mutex<Vec<RecordedReq>>>, std::thread::JoinHandle<()>)
where
    F: Fn(usize, &RecordedReq) -> MockResp + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let rec_clone = recorded.clone();
    let handle = std::thread::spawn(move || {
        for idx in 0..count {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            let resp = handler(idx, &req);
            rec_clone.lock().unwrap().push(req);
            let mut raw = format!("HTTP/1.1 {} OK\r\nContent-Length: {}\r\nConnection: close\r\n", resp.status, resp.body.len());
            for (k, v) in resp.headers {
                raw.push_str(&format!("{k}: {v}\r\n"));
            }
            raw.push_str("\r\n");
            stream.write_all(raw.as_bytes()).unwrap();
            stream.write_all(&resp.body).unwrap();
            let _ = stream.flush();
        }
    });
    (format!("http://127.0.0.1:{port}"), recorded, handle)
}

#[test]
fn puush_upload_errors_login_and_delete() {
    let (base, recorded, handle) = spawn_server(4, |idx, _| match idx {
        0 => MockResp::ok_text("0,https://puu.sh/abc123/shot.png,9876,1024"),
        1 => MockResp::ok_text("-1"),
        2 => MockResp::ok_text("0,my-puush-api-key,0,123"),
        _ => MockResp::ok_text("0\n1234,2026-11-21"),
    });

    let job = Job::default();
    let res = file_hosts::puush_at(&job, "secret-k", UploadData::from(b"PNG".to_vec()), "shot.png", &base);
    assert!(res.is_success);
    assert_eq!(res.url, "https://puu.sh/abc123/shot.png");

    let err_res = file_hosts::puush_at(&job, "bad-k", UploadData::from(b"PNG".to_vec()), "shot.png", &base);
    assert!(!err_res.is_success);
    assert!(!err_res.errors.is_empty());

    let key = file_hosts::puush_login_at(&job, "user@example.com", "pw", &base);
    assert_eq!(key.as_deref(), Some("my-puush-api-key"));

    assert!(file_hosts::puush_delete_at(&job, "secret-k", "9876", &base));
    handle.join().unwrap();

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].target, "/up");
    assert!(reqs[0].body_str().contains("name=\"k\"\r\n\r\nsecret-k"));
    assert!(reqs[0].body_str().contains("name=\"f\"; filename=\"shot.png\""));
    assert_eq!(reqs[2].target, "/auth");
    assert_eq!(reqs[3].target, "/del");
}

#[test]
fn imgfish_upload_and_error() {
    let (base, recorded, handle) = spawn_server(2, |idx, _| match idx {
        0 => MockResp::ok_json(json!({
            "link": "https://img.fish/abcdefgh",
            "destroy": "https://img.fish/del/xyz"
        })),
        _ => MockResp::ok_json(json!({ "error": "rate limited" })),
    });

    let job = Job::default();
    let settings = ImgFishSettings { api_key: "fish-key".into(), file_id_length: 12 };
    let res = file_hosts::imgfish_at(&job, &settings, UploadData::from(b"IMG".to_vec()), "cat.png", &base);
    assert!(res.is_success);
    assert_eq!(res.url, "https://img.fish/abcdefgh");
    assert_eq!(res.deletion_url, "https://img.fish/del/xyz");

    let err = file_hosts::imgfish_at(&job, &settings, UploadData::from(b"IMG".to_vec()), "cat.png", &base);
    assert!(!err.is_success);
    assert_eq!(err.errors, vec!["rate limited"]);

    // Invalid FileIDLength rejected before HTTP
    let invalid = ImgFishSettings { api_key: String::new(), file_id_length: 4 };
    let inv_res = file_hosts::imgfish_at(&job, &invalid, UploadData::from(b"IMG".to_vec()), "cat.png", &base);
    assert!(!inv_res.is_success);
    assert!(!inv_res.errors.is_empty());

    handle.join().unwrap();
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs[0].header("x-api-key"), Some("fish-key"));
    assert_eq!(reqs[0].header("accept"), Some("application/json"));
    assert!(reqs[0].body_str().contains("name=\"length\"\r\n\r\n12"));
}

#[test]
fn streamable_upload_polls_and_supports_direct_url() {
    let (base, recorded, handle) = spawn_server(3, |idx, _| match idx {
        0 => MockResp::ok_json(json!({ "shortcode": "vid99", "status": 1 })),
        1 => MockResp::ok_json(json!({ "status": 1, "percent": 50 })),
        _ => MockResp::ok_json(json!({
            "status": 2,
            "percent": 100,
            "url": "streamable.com/vid99",
            "files": { "mp4": { "url": "//cdn.streamable.com/video/mp4/vid99.mp4" } }
        })),
    });

    let mut cfg = UploadersConfig::default();
    cfg.streamable_username = "alice@example.com".into();
    cfg.streamable_password = "pw".into();
    cfg.streamable_use_direct_url = true;

    let res = file_hosts::streamable_at(&Job::default(), &cfg, UploadData::from(b"MP4".to_vec()), "clip.mp4", &base, Duration::ZERO);
    assert!(res.is_success);
    assert_eq!(res.url, "https://cdn.streamable.com/video/mp4/vid99.mp4");
    handle.join().unwrap();

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs[0].target, "/upload");
    let expected_auth = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode("alice@example.com:pw")
    );
    assert_eq!(reqs[0].header("authorization"), Some(expected_auth.as_str()));
    assert_eq!(reqs[1].target, "/videos/vid99");
    assert_eq!(reqs[2].target, "/videos/vid99");
}

#[test]
fn sul_lobfile_transfersh_and_hostr() {
    let (base, recorded, handle) = spawn_server(5, |idx, _| match idx {
        0 => MockResp::ok_json(json!({
            "protocol": "https://",
            "domain": "i.s-ul.eu",
            "filename": "abc123",
            "extension": ".png"
        })),
        1 => MockResp::ok_json(json!({ "success": true, "url": "https://lobfile.com/file/xyz.bin" })),
        2 => MockResp::ok_json(json!({ "success": true, "api_key": "lob-key-99" })),
        3 => MockResp::ok_text("https://transfer.sh/a1b2/test.txt\n"),
        _ => MockResp::ok_json(json!({
            "id": "h42",
            "name": "shot.png",
            "href": "https://hostr.co/h42",
            "direct": { "150x": "https://hostr.co/file/150/h42/shot.png" }
        })),
    });

    let job = Job::default();
    let sul_res = file_hosts::sul_at(&job, "sul-key", UploadData::from(b"PNG".to_vec()), "shot.png", &base);
    assert!(sul_res.is_success);
    assert_eq!(sul_res.url, "https://i.s-ul.eu/abc123.png");
    assert_eq!(sul_res.deletion_url, format!("{base}/delete.php?key=sul-key&file=abc123"));

    let lob_res = file_hosts::lobfile_at(&job, "lob-key", UploadData::from(b"BIN".to_vec()), "a.bin", &base);
    assert!(lob_res.is_success);
    assert_eq!(lob_res.url, "https://lobfile.com/file/xyz.bin");
    let fetched_key = file_hosts::lobfile_fetch_api_key_at(&job, "me@example.com", "pw", &base).unwrap();
    assert_eq!(fetched_key, "lob-key-99");

    let tsh_res = file_hosts::transfersh_at(&job, UploadData::from(b"TXT".to_vec()), "test.txt", &base);
    assert!(tsh_res.is_success);
    assert_eq!(tsh_res.url, "https://transfer.sh/a1b2/test.txt");

    let mut cfg = UploadersConfig::default();
    cfg.localhostr_email = "me@hostr.co".into();
    cfg.localhostr_password = "pw".into();
    cfg.localhostr_direct_url = true;
    let hostr_res = file_hosts::hostr_at(&job, &cfg, UploadData::from(b"PNG".to_vec()), "shot.png", &base);
    assert!(hostr_res.is_success);
    assert_eq!(hostr_res.url, "http://hostr.co/file/h42/shot.png");
    assert_eq!(hostr_res.thumbnail_url, "https://hostr.co/file/150/h42/shot.png");

    handle.join().unwrap();
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs[0].target, "/api/v1/upload");
    assert!(reqs[0].body_str().contains("name=\"client\"\r\n\r\nsharex-native"));
    assert_eq!(reqs[1].target, "/upload");
    assert_eq!(reqs[2].target, "/fetch-api-key");
    assert!(reqs[4].header("authorization").unwrap().starts_with("Basic "));
}

#[test]
fn plik_upload_and_ttl_conversion() {
    assert_eq!(file_hosts::plik_ttl_seconds(0, 2.0), 172_800); // 2 days
    assert_eq!(file_hosts::plik_ttl_seconds(1, 3.0), 10_800); // 3 hours
    assert_eq!(file_hosts::plik_ttl_seconds(2, 30.0), 1_800); // 30 minutes
    assert_eq!(file_hosts::plik_ttl_seconds(3, 30.0), -1); // never

    let (base, recorded, handle) = spawn_server(2, |idx, _| match idx {
        0 => MockResp::ok_json(json!({
            "id": "up1",
            "uploadToken": "tok-up-1",
            "files": {
                "0": { "id": "f1", "fileName": "my file #1.png" }
            }
        })),
        _ => MockResp::ok_json(json!({ "id": "f1", "status": "uploaded" })),
    });

    let settings = PlikSettings {
        url: base.clone(),
        api_key: "plik-token".into(),
        is_secured: true,
        login: "u".into(),
        password: "p".into(),
        removable: true,
        one_shot: true,
        ttl_unit: 2,
        ttl: 30.0,
        has_comment: true,
        comment: "hi".into(),
    };
    let res = file_hosts::plik_at(&Job::default(), &settings, UploadData::from(b"DATA".to_vec()), "my file #1.png");
    assert!(res.is_success);
    assert_eq!(res.url, format!("{base}/file/up1/f1/my%20file%20%231.png"));
    handle.join().unwrap();

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs[0].target, "/upload");
    assert_eq!(reqs[1].target, "/file/up1/f1/my%20file%20%231.png");
    assert_eq!(reqs[0].header("x-pliktoken"), Some("plik-token"));
    let meta: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    assert_eq!(meta["ttl"], 1800);
    assert_eq!(meta["removable"], true);
    assert_eq!(meta["oneShot"], true);
    assert_eq!(meta["comments"], "hi");
    assert_eq!(meta["login"], "u");
    assert_eq!(meta["password"], "p");
    assert_eq!(reqs[1].header("x-uploadtoken"), Some("tok-up-1"));
}

#[test]
fn pushbullet_file_upload_and_device_list() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let base_srv = base.clone();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let rec_clone = recorded.clone();
    let handle = std::thread::spawn(move || {
        for idx in 0..4 {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            let resp = match idx {
                0 => MockResp::ok_json(json!({
                    "file_type": "image/png",
                    "file_name": "shot.png",
                    "file_url": "https://dl.pushbulletusercontent.com/xyz/shot.png",
                    "upload_url": format!("{base_srv}/s3-upload"),
                    "data": {
                        "awsaccesskeyid": "AKIA",
                        "acl": "public-read",
                        "key": "k1",
                        "signature": "sig1",
                        "policy": "pol1",
                        "content-type": "image/png"
                    }
                })),
                1 => MockResp::ok_text(""),
                2 => MockResp::ok_json(json!({ "iden": "push_777" })),
                _ => MockResp::ok_json(json!({
                    "devices": [
                        { "iden": "dev1", "nickname": "Pixel" },
                        { "iden": "dev2", "nickname": "" }
                    ]
                })),
            };
            rec_clone.lock().unwrap().push(req);
            let raw = format!("HTTP/1.1 {} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", resp.status, resp.body.len());
            stream.write_all(raw.as_bytes()).unwrap();
            stream.write_all(&resp.body).unwrap();
        }
    });

    let settings = PushbulletSettings {
        user_api_key: "pb-key".into(),
        device_list: vec![PushbulletDevice { key: Some("dev1".into()), name: Some("Pixel".into()) }],
        selected_device: 0,
    };
    let job = Job::default();
    let res = file_hosts::pushbullet_at(&job, &settings, UploadData::from(b"PNG".to_vec()), "shot.png", &base, "https://www.pushbullet.com/pushes");
    assert!(res.is_success);
    assert_eq!(res.url, "https://www.pushbullet.com/pushes?push_iden=push_777");

    let devices = file_hosts::pushbullet_get_devices_at(&job, "pb-key", &base).unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].key.as_deref(), Some("dev1"));
    assert_eq!(devices[0].name.as_deref(), Some("Pixel"));

    handle.join().unwrap();
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs[0].target, "/upload-request");
    assert_eq!(reqs[1].target, "/s3-upload");
    assert!(reqs[1].body_str().contains("name=\"awsaccesskeyid\"\r\n\r\nAKIA"));
    assert_eq!(reqs[2].target, "/pushes");
    assert!(reqs[2].body_str().contains("name=\"device_iden\"\r\n\r\ndev1"));
    assert_eq!(reqs[3].target, "/devices");
}

#[test]
fn mediafire_upload_signatures_key_rotation_and_polling() {
    let (base, recorded, handle) = spawn_server(4, |idx, _| match idx {
        0 => MockResp::ok_json(json!({
            "response": {
                "result": "Success",
                "session_token": "mf-tok-1",
                "secret_key": 1000,
                "time": "1700000000.12"
            }
        })),
        1 => MockResp::ok_json(json!({
            "response": {
                "result": "Success",
                "new_key": "yes",
                "doupload": { "result": 0, "key": "upkey-42" }
            }
        })),
        2 => MockResp::ok_json(json!({
            "response": {
                "result": "Success",
                "doupload": { "result": 0, "status": 17 }
            }
        })),
        _ => MockResp::ok_json(json!({
            "response": {
                "result": "Success",
                "doupload": {
                    "result": 0,
                    "status": 99,
                    "quickkey": "qk999",
                    "filename": "hello world.txt"
                }
            }
        })),
    });

    let mut cfg = UploadersConfig::default();
    cfg.media_fire_username = "mf@example.com".into();
    cfg.media_fire_password = "secret".into();
    cfg.media_fire_path = "ShareX".into();
    cfg.media_fire_use_long_link = true;

    let res = file_hosts::mediafire_at(
        &Job::default(),
        &cfg,
        UploadData::from(b"HELLO".to_vec()),
        "hello world.txt",
        "12345",
        "apikey",
        &base,
        Duration::ZERO,
    );
    assert!(res.is_success, "errors: {:?}", res.errors);
    assert_eq!(res.url, "http://www.mediafire.com/view/qk999/hello%20world.txt");
    handle.join().unwrap();

    let reqs = recorded.lock().unwrap();
    let expected_init_sig = crypto::sha1_hex(b"mf@example.comsecret12345apikey");
    assert!(reqs[0].body_str().contains(&expected_init_sig));
    // Initial secret_key = 1000 => 1000 % 256 = 232
    let expected_upload_sig = crypto::md5_hex(
        b"2321700000000.12/api/upload/simple.php?session_token=mf-tok-1&path=ShareX&response_format=json",
    );
    assert!(reqs[1].target.contains(&format!("signature={expected_upload_sig}")));
    // After simple.php returned new_key="yes": (1000 * 16807) % 2147483647 = 16807000 => 16807000 % 256 = 88
    let expected_poll_sig = crypto::md5_hex(
        b"881700000000.12/api/upload/poll_upload.php?session_token=mf-tok-1&key=upkey-42&filename=hello world.txt&response_format=json",
    );
    assert!(reqs[2].body_str().contains(&expected_poll_sig));
}

#[test]
fn sendspace_anonymous_and_user_upload() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let base_srv = base.clone();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let rec_clone = recorded.clone();
    let handle = std::thread::spawn(move || {
        for idx in 0..6 {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            let resp = match idx {
                // Anonymous: uploadGetInfo -> upload
                0 => MockResp::ok_text(format!(
                    r#"<result method="anonymous.uploadGetInfo" status="ok"><upload url="{base_srv}/anon-up" max_file_size="300" upload_identifier="uid1" extra_info="ex1"/></result>"#
                )),
                1 => MockResp::ok_text(
                    r#"<result><status>ok</status><download_url>https://www.sendspace.com/file/anon9</download_url><delete_url>https://www.sendspace.com/delete/anon9/k</delete_url></result>"#,
                ),
                // User: createToken -> login -> getInfo -> upload
                2 => MockResp::ok_text(r#"<result method="auth.createToken" status="ok"><token>tok_abc</token></result>"#),
                3 => MockResp::ok_text(r#"<result method="auth.login" status="ok"><session_key>sess_xyz</session_key></result>"#),
                4 => MockResp::ok_text(format!(
                    r#"<result method="upload.getInfo" status="ok"><upload url="{base_srv}/user-up" max_file_size="500" upload_identifier="uid2" extra_info="ex2"/></result>"#
                )),
                _ => MockResp::ok_text("upload_status=ok\nfile_id=usr42\n"),
            };
            rec_clone.lock().unwrap().push(req);
            let raw = format!("HTTP/1.1 {} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", resp.status, resp.body.len());
            stream.write_all(raw.as_bytes()).unwrap();
            stream.write_all(&resp.body).unwrap();
        }
    });

    let job = Job::default();
    let anon_cfg = UploadersConfig::default();
    let anon_res = file_hosts::sendspace_at(&job, &anon_cfg, UploadData::from(b"A".to_vec()), "a.bin", "ss-key", &format!("{base}/rest/"));
    assert!(anon_res.is_success, "errors: {:?}", anon_res.errors);
    assert_eq!(anon_res.url, "https://www.sendspace.com/file/anon9");
    assert_eq!(anon_res.deletion_url, "https://www.sendspace.com/delete/anon9/k");

    let mut user_cfg = UploadersConfig::default();
    user_cfg.send_space_account_type = AccountType::User;
    user_cfg.send_space_username = "alice".into();
    user_cfg.send_space_password = "pw".into();
    let user_res = file_hosts::sendspace_at(&job, &user_cfg, UploadData::from(b"B".to_vec()), "b.bin", "ss-key", &format!("{base}/rest/"));
    assert!(user_res.is_success, "errors: {:?}", user_res.errors);
    assert_eq!(user_res.url, "http://www.sendspace.com/file/usr42");

    handle.join().unwrap();
    let reqs = recorded.lock().unwrap();
    let expected_pw = crypto::md5_hex(format!("tok_abc{}", crypto::md5_hex(b"pw")).as_bytes());
    assert!(reqs[3].body_str().contains(&expected_pw));
}

#[test]
fn mega_chunked_upload_decrypt_roundtrip_and_hashcash() {
    let master_key: [u8; 16] = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x01];
    let completion_raw: Vec<u8> = (0u8..36).map(|i| i.wrapping_mul(7).wrapping_add(0x80)).collect(); // non-UTF-8 binary token!
    let completion_b64 = crypto::base64url_encode(&completion_raw);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let base_srv = base.clone();
    let comp_srv = completion_raw.clone();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let rec_clone = recorded.clone();

    let handle = std::thread::spawn(move || {
        for idx in 0..6 {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            let resp = match idx {
                // 0: root folder lookup -> respond 402 with trivial hashcash (easiness 255 => very high threshold, nonce 0 passes)
                0 => {
                    let token = crypto::base64url_encode(&[0x42u8; 48]);
                    MockResp {
                        status: 402,
                        headers: vec![("X-Hashcash".into(), format!("1:255:1700000000:{token}"))],
                        body: Vec::new(),
                    }
                }
                // 1: retried root folder lookup with X-Hashcash
                1 => MockResp::ok_json(json!([{ "f": [{ "h": "ROOT1", "t": 2 }] }])),
                // 2: upload URL request
                2 => MockResp::ok_json(json!([{ "p": format!("{base_srv}/upload-bin") }])),
                // 3: binary chunk upload -> returns 36 raw non-UTF-8 bytes
                3 => MockResp::ok_bytes(comp_srv.clone()),
                // 4: create node ("p")
                4 => MockResp::ok_json(json!([{ "f": [{ "h": "NODE9" }] }])),
                // 5: public handle ("l")
                _ => MockResp::ok_json(json!(["PUBHANDLE"])),
            };
            rec_clone.lock().unwrap().push(req);
            let mut raw = format!("HTTP/1.1 {} OK\r\nContent-Length: {}\r\nConnection: close\r\n", resp.status, resp.body.len());
            for (k, v) in resp.headers {
                raw.push_str(&format!("{k}: {v}\r\n"));
            }
            raw.push_str("\r\n");
            stream.write_all(raw.as_bytes()).unwrap();
            stream.write_all(&resp.body).unwrap();
        }
    });

    let mut cfg = UploadersConfig::default();
    cfg.mega_session_id = "sid_123".into();
    cfg.mega_master_key = crypto::base64url_encode(&master_key);
    cfg.mega_selected_folder = MegaFolderInfo::default();

    let plaintext = b"Hello MEGA encrypted upload payload with more than 16 bytes!";
    let res = mega::upload_at(
        &Job::default(),
        &cfg,
        UploadData::from(plaintext.to_vec()),
        "secret.txt",
        &format!("{base}/cs"),
        "https://mega.nz/file/",
    );
    assert!(res.is_success, "errors: {:?}", res.errors);
    assert!(res.url.starts_with("https://mega.nz/file/PUBHANDLE#"));
    handle.join().unwrap();

    let reqs = recorded.lock().unwrap();
    // Verify hashcash header was sent on retry
    assert!(reqs[1].header("x-hashcash").unwrap().starts_with("1:"));
    // Verify completion handle in create-node request matches base64url(36 raw bytes)
    let create_req: Value = serde_json::from_slice(&reqs[4].body).unwrap();
    assert_eq!(create_req[0]["n"][0]["h"], completion_b64);

    // Decrypt the uploaded ciphertext using the key from the public URL fragment!
    let key_b64 = res.url.split('#').nth(1).unwrap();
    let full_key = crypto::base64url_decode(key_b64).unwrap();
    assert_eq!(full_key.len(), 32);
    let mut file_key = [0u8; 16];
    let mut iv = [0u8; 8];
    for i in 0..8 {
        iv[i] = full_key[16 + i];
        file_key[i] = full_key[i] ^ iv[i];
        file_key[8 + i] = full_key[8 + i] ^ full_key[24 + i];
    }
    let ciphertext = &reqs[3].body;
    assert_eq!(ciphertext.len(), plaintext.len());
    assert_ne!(ciphertext.as_slice(), plaintext.as_slice());

    // Decrypt AES-128-CTR and verify plaintext matches byte-for-byte
    let mut decrypted = Vec::with_capacity(ciphertext.len());
    for (block_idx, chunk) in ciphertext.chunks(16).enumerate() {
        let mut ctr = [0u8; 16];
        ctr[0..8].copy_from_slice(&iv);
        ctr[8..16].copy_from_slice(&(block_idx as u64).to_be_bytes());
        let ks = crypto::aes128_encrypt_block(&file_key, &ctr);
        for (i, &b) in chunk.iter().enumerate() {
            decrypted.push(b ^ ks[i]);
        }
    }
    assert_eq!(decrypted, plaintext);

    // Decrypt attributes and verify filename matches
    let enc_attr = crypto::base64url_decode(create_req[0]["n"][0]["a"].as_str().unwrap()).unwrap();
    let dec_attr = crypto::aes128_cbc_decrypt_nopad(&file_key, &[0u8; 16], &enc_attr).unwrap();
    let attr_text = std::str::from_utf8(&dec_attr).unwrap().trim_end_matches('\0');
    assert_eq!(attr_text, r#"MEGA{"n":"secret.txt"}"#);
}

#[test]
fn mega_login_v2_and_folders_decryption() {
    let salt = [0x55u8; 16];
    let salt_b64 = crypto::base64url_encode(&salt);
    let auth = mega::create_authentication_info("user@example.com", "my-pass", 2, Some(&salt_b64)).unwrap();

    let master_key = [0xabu8; 16];
    let enc_master = crypto::aes128_ecb_transform(&auth.password_key, &master_key, true).unwrap();

    // Build valid temporary session ID: first 16 bytes = challenge, next 16 = AES-ECB-encrypt(challenge, master_key)
    let challenge = [0x33u8; 16];
    let enc_challenge = crypto::aes128_ecb_transform(&master_key, &challenge, true).unwrap();
    let mut tsid_bytes = Vec::with_capacity(32);
    tsid_bytes.extend_from_slice(&challenge);
    tsid_bytes.extend_from_slice(&enc_challenge);
    let tsid = crypto::base64url_encode(&tsid_bytes);

    // Build an encrypted folder node under ROOT1
    let folder_key = [0x77u8; 16];
    let enc_folder_key = crypto::aes128_ecb_transform(&master_key, &folder_key, true).unwrap();
    let enc_folder_attr = mega::encrypt_attributes("Screenshots", &folder_key).unwrap();

    let (base, _, handle) = spawn_server(3, move |idx, _| match idx {
        0 => MockResp::ok_json(json!([{ "v": 2, "s": salt_b64 }])),
        1 => MockResp::ok_json(json!([{
            "k": crypto::base64url_encode(&enc_master),
            "tsid": tsid
        }])),
        _ => MockResp::ok_json(json!([{
            "f": [
                { "h": "ROOT1", "t": 2 },
                {
                    "h": "FLD1",
                    "p": "ROOT1",
                    "t": 1,
                    "a": crypto::base64url_encode(&enc_folder_attr),
                    "k": format!("uid:{}", crypto::base64url_encode(&enc_folder_key))
                }
            ]
        }])),
    });

    let job = Job::default();
    let sess = mega::login_at(&job, "user@example.com", "my-pass", None, &format!("{base}/cs")).unwrap();
    assert_eq!(sess.master_key, crypto::base64url_encode(&master_key));

    let folders = mega::get_folders_at(&job, &sess.session_id, &sess.master_key, None, &format!("{base}/cs")).unwrap();
    assert_eq!(folders.len(), 1);
    assert_eq!(folders[0].id, "FLD1");
    assert_eq!(folders[0].name, "Screenshots");
    handle.join().unwrap();
}

#[test]
fn mega_chunk_schedule_and_error_messages() {
    assert_eq!(mega::chunk_sizes(0), vec![0]);
    assert_eq!(mega::chunk_sizes(100), vec![100]);
    assert_eq!(mega::chunk_sizes(400 * 1024), vec![128 * 1024, 256 * 1024, 16 * 1024]);
    assert!(mega::mega_api_error_message(-15).contains("expired"));
    assert!(mega::mega_api_error_message(-26).contains("two-factor"));
}

#[test]
fn upload_file_to_dispatches_all_up26_hosts() {
    let job = Job::default();
    let cfg = UploadersConfig::default();
    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    // Every UP-26 destination must dispatch (returning its config validation error rather than "not available in this version yet")
    for dest in [
        "Puush",
        "Mega",
        "MediaFire",
        "ImgFish",
        "Streamable",
        "Sul",
        "Lithiio",
        "Plik",
        "Pushbullet",
        "Localhostr",
    ] {
        let mut c = cfg.clone();
        if dest == "ImgFish" {
            c.img_fish_settings.file_id_length = 0; // force config validation error without hitting network
        }
        let res = upload_file_to(&job, &c, dest, UploadData::from(b"x".to_vec()), "a.txt", &interaction);
        assert!(
            !res.errors.iter().any(|e| e.contains("not available in this version")),
            "{dest} still returned not_available: {:?}",
            res.errors
        );
    }
}

#[test]
fn the_shared_folder_takes_the_account_chosen_for_the_data_type() {
    use sharex_uploaders::config::LocalhostAccount;
    use sharex_uploaders::{DataKind, Interaction, NoInteraction};
    use std::sync::Arc;
    let root = std::env::temp_dir().join(format!("sharex-shared-folder-kind-{}", std::process::id()));
    let account = |name: &str| LocalhostAccount { name: Some(name.into()), localhost_root: Some(root.join(name).to_string_lossy().into_owned()), ..Default::default() };
    let config = sharex_uploaders::config::UploadersConfig {
        localhost_account_list: vec![account("images"), account("text"), account("files")],
        localhost_selected_images: 0,
        localhost_selected_text: 1,
        localhost_selected_files: 2,
        ..Default::default()
    };
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let job = sharex_uploaders::http::Job::default();
    for (kind, folder) in [(DataKind::Image, "images"), (DataKind::Text, "text"), (DataKind::File, "files")] {
        let name = format!("{folder}.bin");
        let result = sharex_uploaders::upload_file_to_kind(&job, &config, "SharedFolder", kind, UploadData::from(b"x".to_vec()), &name, &interaction);
        assert!(result.is_success, "{kind:?}: {:?}", result.errors);
        assert!(root.join(folder).join(&name).is_file(), "{kind:?} went to {}", result.response);
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A destination counts as set up only when its uploader takes the settings.
#[test]
fn the_configuration_check_asks_for_what_the_uploaders_need() {
    use sharex_uploaders::instance_validate::validate_uploader_config;
    let mut c = UploadersConfig::default();
    c.plik_settings.url = "https://plik.example".into();
    assert!(validate_uploader_config("Plik", &c).is_err());
    c.plik_settings.api_key = "key".into();
    assert!(validate_uploader_config("Plik", &c).is_ok());

    c.image_shack_settings.username = Some("me".into());
    c.image_shack_settings.password = Some("secret".into());
    assert!(validate_uploader_config("ImageShack", &c).is_err());
    c.image_shack_settings.auth_token = Some("token".into());
    assert!(validate_uploader_config("ImageShack", &c).is_ok());

    let s3 = &mut c.amazon_s3_settings;
    (s3.access_key_id, s3.secret_access_key, s3.bucket) = (Some("id".into()), Some("secret".into()), Some("bucket".into()));
    (s3.endpoint, s3.region) = (Some(String::new()), Some("eu-west-1".into()));
    assert!(validate_uploader_config("AmazonS3", &c).is_err());
    c.amazon_s3_settings.endpoint = Some("s3.amazonaws.com".into());
    assert!(validate_uploader_config("AmazonS3", &c).is_ok());
}
