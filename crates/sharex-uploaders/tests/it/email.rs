use sharex_uploaders::UploadData;
use base64::Engine;
use sharex_uploaders::email::{
    self, build_mime_message, check_config, dot_stuff, parse_recipient_addresses, parse_single_address,
    EmailMessage, SmtpSecurity,
};
use sharex_uploaders::instances::{apply_instance_to_config, snapshot_settings_from_config};
use sharex_uploaders::{
    DestinationInstance, EmailPromptResult, Interaction, Job, NoInteraction,
    PremadeFileType, UploadersConfig,
};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Default)]
struct RecordedSession {
    commands: Vec<String>,
    data: String,
}

#[derive(Clone, Copy)]
enum MockAuthMode {
    Plain,
    Login,
    NoStartTls,
}

fn spawn_mock_smtp(mode: MockAuthMode) -> (u16, Arc<Mutex<RecordedSession>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock smtp");
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(RecordedSession::default()));
    let rec = recorded.clone();

    let handle = thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else { return };
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);

        let _ = writer.write_all(b"220 mock.smtp.local ESMTP Ready\r\n");
        let _ = writer.flush();

        let mut line = String::new();
        let mut auth_login_step = 0u8;

        loop {
            line.clear();
            let Ok(n) = reader.read_line(&mut line) else { break };
            if n == 0 {
                break;
            }
            let cmd = line.trim_end_matches(['\r', '\n']).to_string();
            rec.lock().unwrap().commands.push(cmd.clone());

            if auth_login_step == 1 {
                auth_login_step = 2;
                let _ = writer.write_all(b"334 UGFzc3dvcmQ6\r\n");
                let _ = writer.flush();
                continue;
            }
            if auth_login_step == 2 {
                auth_login_step = 0;
                let _ = writer.write_all(b"235 2.7.0 Authentication successful\r\n");
                let _ = writer.flush();
                continue;
            }

            let upper = cmd.to_ascii_uppercase();
            if upper.starts_with("EHLO ") {
                match mode {
                    MockAuthMode::Plain | MockAuthMode::NoStartTls => {
                        let _ = writer.write_all(b"250-mock.smtp.local\r\n250-SIZE 35882577\r\n250 AUTH PLAIN LOGIN\r\n");
                    }
                    MockAuthMode::Login => {
                        let _ = writer.write_all(b"250-mock.smtp.local\r\n250 AUTH LOGIN\r\n");
                    }
                }
                let _ = writer.flush();
            } else if upper.starts_with("AUTH PLAIN ") {
                let _ = writer.write_all(b"235 2.7.0 Authentication successful\r\n");
                let _ = writer.flush();
            } else if upper == "AUTH LOGIN" {
                auth_login_step = 1;
                let _ = writer.write_all(b"334 VXNlcm5hbWU6\r\n");
                let _ = writer.flush();
            } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") {
                let _ = writer.write_all(b"250 2.1.0 OK\r\n");
                let _ = writer.flush();
            } else if upper == "DATA" {
                let _ = writer.write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n");
                let _ = writer.flush();
                let mut data = String::new();
                loop {
                    let mut dline = String::new();
                    let Ok(dn) = reader.read_line(&mut dline) else { break };
                    if dn == 0 {
                        break;
                    }
                    if dline == ".\r\n" || dline == ".\n" {
                        break;
                    }
                    if let Some(stripped) = dline.strip_prefix("..") {
                        data.push('.');
                        data.push_str(stripped);
                    } else {
                        data.push_str(&dline);
                    }
                }
                rec.lock().unwrap().data = data;
                let _ = writer.write_all(b"250 2.0.0 Queued\r\n");
                let _ = writer.flush();
            } else if upper == "QUIT" {
                let _ = writer.write_all(b"221 2.0.0 Bye\r\n");
                let _ = writer.flush();
                break;
            } else {
                let _ = writer.write_all(b"502 Command not implemented\r\n");
                let _ = writer.flush();
            }
        }
    });

    (port, recorded, handle)
}

struct MockEmailInteraction {
    seen: Mutex<Vec<(String, String, String)>>,
    response: Option<EmailPromptResult>,
}

impl Interaction for MockEmailInteraction {
    fn email_dialog(&self, to_email: &str, subject: &str, body: &str) -> Option<EmailPromptResult> {
        self.seen
            .lock()
            .unwrap()
            .push((to_email.to_string(), subject.to_string(), body.to_string()));
        self.response.clone()
    }
}

fn base_email_config(port: u16) -> UploadersConfig {
    let mut cfg = UploadersConfig::default();
    cfg.email_smtp_server = "127.0.0.1".into();
    cfg.email_smtp_port = port as i32;
    cfg.email_from = "sender@example.com".into();
    cfg.email_password = "app-password-123".into();
    cfg.email_default_subject = "ShareX Upload".into();
    cfg.email_default_body = "Attached file.".into();
    cfg
}

#[test]
fn email_config_defaults_serde_and_instance_overlay() {
    let cfg = UploadersConfig::default();
    assert_eq!(cfg.email_smtp_server, "smtp.gmail.com");
    assert_eq!(cfg.email_smtp_port, 587);
    assert_eq!(cfg.email_from, "...@gmail.com");
    assert_eq!(cfg.email_password, "");
    assert!(cfg.email_remember_last_to);
    assert_eq!(cfg.email_last_to, "");
    assert_eq!(cfg.email_default_subject, "Sending email from ShareX");
    assert_eq!(cfg.email_default_body, "Screenshot is attached.");
    assert!(!cfg.email_automatic_send);
    assert_eq!(cfg.email_automatic_send_to, "");

    let raw = serde_json::json!({
        "EmailSmtpServer": "smtp.fastmail.com",
        "EmailSmtpPort": 465,
        "EmailFrom": "alice@example.com",
        "EmailPassword": "secret",
        "EmailRememberLastTo": false,
        "EmailLastTo": null,
        "EmailDefaultSubject": "Daily shot",
        "EmailDefaultBody": "See attached",
        "EmailAutomaticSend": true,
        "EmailAutomaticSendTo": "team@example.com"
    });
    let parsed: UploadersConfig = serde_json::from_value(raw).unwrap();
    assert_eq!(parsed.email_smtp_server, "smtp.fastmail.com");
    assert_eq!(parsed.email_smtp_port, 465);
    assert_eq!(parsed.email_from, "alice@example.com");
    assert_eq!(parsed.email_password, "secret");
    assert!(!parsed.email_remember_last_to);
    assert_eq!(parsed.email_last_to, "");
    assert!(parsed.email_automatic_send);
    assert_eq!(parsed.email_automatic_send_to, "team@example.com");

    let serialized = serde_json::to_value(&parsed).unwrap();
    assert_eq!(serialized["EmailSmtpServer"], "smtp.fastmail.com");
    assert_eq!(serialized["EmailSmtpPort"], 465);
    assert_eq!(serialized["EmailAutomaticSendTo"], "team@example.com");

    // Verify DestinationInstance snapshot + overlay roundtrip.
    let snap = snapshot_settings_from_config("Email", &parsed);
    let inst = DestinationInstance {
        id: "email-work".into(),
        name: "Work Email".into(),
        uploader: "Email".into(),
        accepts: vec![PremadeFileType::Images, PremadeFileType::OtherFiles],
        settings: snap,
        secret_ref: None,
    };
    let (overlaid, idx) = apply_instance_to_config(&UploadersConfig::default(), &inst);
    assert_eq!(idx, None);
    assert_eq!(overlaid.email_smtp_server, "smtp.fastmail.com");
    assert_eq!(overlaid.email_smtp_port, 465);
    assert_eq!(overlaid.email_automatic_send_to, "team@example.com");
}

#[test]
fn address_parsing_handles_display_names_multiple_and_rejects_injection() {
    assert_eq!(parse_single_address("alice@example.com").unwrap(), "alice@example.com");
    assert_eq!(parse_single_address("Alice Smith <alice@example.com>").unwrap(), "alice@example.com");
    assert_eq!(
        parse_recipient_addresses("\"Doe, Jane\" <jane@example.com>, bob@example.com; carol@example.org").unwrap(),
        vec!["jane@example.com", "bob@example.com", "carol@example.org"]
    );

    assert!(parse_single_address("").is_err());
    assert!(parse_single_address("no-at-sign").is_err());
    assert!(parse_single_address("bad@addr.com\r\nRCPT TO:<evil@x.com>").is_err());
    assert!(parse_recipient_addresses("   ").is_err());
    assert!(parse_recipient_addresses("a@example.com\r\nRCPT TO:<evil@x.com>").is_err());
    // The error is what was typed, which the translated message shows.
    assert_eq!(parse_recipient_addresses("a@example.com, no-at-sign").unwrap_err(), "\"no-at-sign\"");
    assert_eq!(parse_single_address("Alice > <").unwrap_err(), "\"Alice > <\"");
}

#[test]
fn mime_builder_handles_plain_utf8_attachment_and_dot_stuffing() {
    let plain_msg = EmailMessage {
        from: "sender@example.com",
        to: "rcpt@example.com",
        subject: "Héllo 日本語",
        body: "Line 1\r\n.leading dot\r\nLine 3",
        attachment: None,
    };
    let plain_bytes = build_mime_message(&plain_msg, "example.com").unwrap();
    let plain_text = String::from_utf8(plain_bytes).unwrap();
    assert!(plain_text.contains("Subject: =?UTF-8?B?"));
    assert!(plain_text.contains("Content-Type: text/plain; charset=\"utf-8\"\r\n"));
    let body_section = plain_text.split("\r\n\r\n").nth(1).unwrap();
    let decoded_body = base64::engine::general_purpose::STANDARD
        .decode(body_section.replace("\r\n", ""))
        .unwrap();
    assert_eq!(String::from_utf8(decoded_body).unwrap(), plain_msg.body);

    let payload = b"\x89PNG\r\n\x1a\nfake-png-bytes";
    let multi_msg = EmailMessage {
        from: "sender@example.com",
        to: "rcpt@example.com",
        subject: "Screenshot",
        body: "Here is the shot.",
        attachment: Some(("folder/shot 截图.png", payload)),
    };
    let multi_bytes = build_mime_message(&multi_msg, "example.com").unwrap();
    let multi_text = String::from_utf8(multi_bytes).unwrap();
    assert!(multi_text.contains("Content-Type: multipart/mixed; boundary="));
    assert!(multi_text.contains("Content-Type: image/png; name=\"shot __.png\""));
    assert!(multi_text.contains("filename*=UTF-8''shot%20%E6%88%AA%E5%9B%BE.png"));
    let expected_b64 = base64::engine::general_purpose::STANDARD.encode(payload);
    assert!(multi_text.contains(&expected_b64));

    let stuffed = dot_stuff(b"hello\r\n.dot\r\n..two\r\nend");
    assert_eq!(stuffed, b"hello\r\n..dot\r\n...two\r\nend\r\n.\r\n");
}

#[test]
fn smtp_auth_plain_automatic_upload_sends_attachment_without_reporting_progress() {
    let (port, recorded, server) = spawn_mock_smtp(MockAuthMode::Plain);
    let mut cfg = base_email_config(port);
    cfg.email_automatic_send = true;
    cfg.email_automatic_send_to = "alice@example.com, Bob <bob@example.com>".into();

    let last_progress = Arc::new(Mutex::new(None));
    let lp = last_progress.clone();
    let job = Job {
        progress: Some(Arc::new(move |p| *lp.lock().unwrap() = Some(p))),
        ..Default::default()
    };
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let file_bytes: Arc<[u8]> = Arc::from(b"hello-attachment-payload".as_slice());

    let result = email::upload_with_security(&job, &cfg, UploadData::from(file_bytes), "capture.png", &interaction, SmtpSecurity::Plain);
    server.join().unwrap();

    assert!(result.is_success, "errors: {:?}", result.errors);
    assert!(!result.is_error());
    assert!(!result.is_url_expected);

    // `SmtpClient.Send` has no `ProgressManager`: the C# email sender reports no progress.
    assert!(last_progress.lock().unwrap().is_none());

    let rec = recorded.lock().unwrap();
    let expected_auth = format!(
        "AUTH PLAIN {}",
        base64::engine::general_purpose::STANDARD.encode("\0sender@example.com\0app-password-123")
    );
    assert!(rec.commands.iter().any(|c| c == "EHLO example.com"), "commands: {:?}", rec.commands);
    assert!(rec.commands.iter().any(|c| c == &expected_auth), "commands: {:?}", rec.commands);
    assert!(rec.commands.iter().any(|c| c == "MAIL FROM:<sender@example.com>"));
    assert!(rec.commands.iter().any(|c| c == "RCPT TO:<alice@example.com>"));
    assert!(rec.commands.iter().any(|c| c == "RCPT TO:<bob@example.com>"));
    assert!(rec.commands.iter().any(|c| c == "DATA"));
    assert!(rec.commands.iter().any(|c| c == "QUIT"));

    let expected_b64 = base64::engine::general_purpose::STANDARD.encode(b"hello-attachment-payload");
    assert!(rec.data.contains("Content-Type: multipart/mixed;"));
    assert!(rec.data.contains("filename=\"capture.png\""));
    assert!(rec.data.contains(&expected_b64));
}

#[test]
fn smtp_auth_login_and_interactive_prompt_respect_remember_last_to() {
    let (port, recorded, server) = spawn_mock_smtp(MockAuthMode::Login);
    let mut cfg = base_email_config(port);
    cfg.email_automatic_send = false;
    cfg.email_remember_last_to = true;
    cfg.email_last_to = "previous@example.com".into();

    let mock_ui = Arc::new(MockEmailInteraction {
        seen: Mutex::new(Vec::new()),
        response: Some(EmailPromptResult {
            to_email: "custom@example.com".into(),
            subject: "Custom Subject".into(),
            body: "Custom Body".into(),
        }),
    });
    let interaction: Arc<dyn Interaction> = mock_ui.clone();
    let job = Job::default();

    let result = email::upload_with_security(
        &job,
        &cfg,
        UploadData::from(b"data".as_slice()),
        "notes.txt",
        &interaction,
        SmtpSecurity::Plain,
    );
    server.join().unwrap();

    assert!(result.is_success, "errors: {:?}", result.errors);
    let seen = mock_ui.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0], ("previous@example.com".into(), "ShareX Upload".into(), "Attached file.".into()));

    let rec = recorded.lock().unwrap();
    assert!(rec.commands.iter().any(|c| c == "AUTH LOGIN"));
    assert!(rec.commands.iter().any(|c| c == &base64::engine::general_purpose::STANDARD.encode("sender@example.com")));
    assert!(rec.commands.iter().any(|c| c == &base64::engine::general_purpose::STANDARD.encode("app-password-123")));
    assert!(rec.commands.iter().any(|c| c == "RCPT TO:<custom@example.com>"));
    assert!(rec.data.contains("Subject: Custom Subject\r\n"));
}

#[test]
fn email_share_url_sends_plain_body_and_handles_cancel_quietly() {
    let (port, recorded, server) = spawn_mock_smtp(MockAuthMode::Plain);
    let mut cfg = base_email_config(port);
    cfg.email_automatic_send = true;
    cfg.email_automatic_send_to = "friend@example.com".into();

    let job = Job::default();
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let res = email::share_url_with_security(&job, &cfg, "https://example.com/shot.png", &interaction, SmtpSecurity::Plain);
    server.join().unwrap();

    assert!(res.is_success, "errors: {:?}", res.errors);
    assert_eq!(res.url, "https://example.com/shot.png");
    assert!(!res.is_url_expected);

    let rec = recorded.lock().unwrap();
    assert!(rec.data.contains("Content-Type: text/plain; charset=\"utf-8\"\r\n"));
    let expected_body = base64::engine::general_purpose::STANDARD.encode("https://example.com/shot.png");
    assert!(rec.data.contains(&expected_body));

    // Interactive cancel on share_url: returns URL without error or job cancellation.
    cfg.email_automatic_send = false;
    let cancel_job = Job::default();
    let res_cancel = email::share_url_with_security(
        &cancel_job,
        &cfg,
        "https://example.com/shot.png",
        &interaction,
        SmtpSecurity::Plain,
    );
    assert!(!res_cancel.is_error());
    assert!(!cancel_job.is_cancelled());
    assert_eq!(res_cancel.url, "https://example.com/shot.png");

    // Interactive cancel on file upload: marks job cancelled (`StopRequested = true`).
    let upload_cancel_job = Job::default();
    let res_upload_cancel = email::upload_with_security(
        &upload_cancel_job,
        &cfg,
        UploadData::from(b"abc".as_slice()),
        "a.png",
        &interaction,
        SmtpSecurity::Plain,
    );
    assert!(upload_cancel_job.is_cancelled());
    assert!(!res_upload_cancel.is_error());
}

#[test]
fn auto_security_requires_starttls_and_never_sends_password_in_plaintext() {
    let (port, recorded, server) = spawn_mock_smtp(MockAuthMode::NoStartTls);
    let mut cfg = base_email_config(port);
    cfg.email_automatic_send = true;
    cfg.email_automatic_send_to = "alice@example.com".into();

    let job = Job::default();
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    // Default `email::upload` uses `SmtpSecurity::Auto` -> `StartTls` on non-465 ports.
    let result = email::upload(&job, &cfg, UploadData::from(b"secret".as_slice()), "a.png", &interaction);
    server.join().unwrap();

    assert!(result.is_error());
    assert!(
        result.errors.iter().any(|e| e.contains("STARTTLS")),
        "expected STARTTLS error, got: {:?}",
        result.errors
    );
    let rec = recorded.lock().unwrap();
    assert!(
        !rec.commands.iter().any(|c| c.to_ascii_uppercase().starts_with("AUTH")),
        "must never authenticate before STARTTLS: {:?}",
        rec.commands
    );
}

#[test]
fn invalid_email_config_returns_error_without_connecting() {
    let cfg = UploadersConfig::default(); // password is empty by default
    assert!(!check_config(&cfg));

    let job = Job::default();
    let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
    let up = email::upload(&job, &cfg, UploadData::from(b"x".as_slice()), "x.png", &interaction);
    assert!(up.is_error());
    assert!(!up.is_url_expected);

    let sh = email::share_url(&job, &cfg, "https://example.com", &interaction);
    assert!(sh.is_error());
    assert!(!sh.is_url_expected);
}

#[test]
fn a_greeting_that_is_not_utf8_fails_the_upload_instead_of_panicking() {
    for greeting in [&b"250\xFFbad\r\n"[..], &b"25\xC3\xA9 ready\r\n"[..], &b"220\xFF\xFE text\r\n"[..]] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let sent = greeting.to_vec();
        let server = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(&sent);
                let _ = stream.flush();
            }
        });
        let mut cfg = base_email_config(port);
        cfg.email_automatic_send = true;
        cfg.email_automatic_send_to = "alice@example.com".into();
        let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
        let result = email::upload(&Job::default(), &cfg, UploadData::from(b"x".as_slice()), "a.png", &interaction);
        server.join().unwrap();
        assert!(result.is_error(), "{greeting:?}");
    }
}

#[test]
fn the_address_headers_are_valid_lists() {
    let message = EmailMessage {
        from: "Jürgen <me@example.com>",
        to: "a@example.com; \"Doe, Jane\" <b@example.com>, \"Zoë \\\"Z\\\"\" <c@example.com>",
        subject: "s",
        body: "b",
        attachment: None,
    };
    let text = String::from_utf8(build_mime_message(&message, "example.com").unwrap()).unwrap();
    let word = |name: &str| format!("=?UTF-8?B?{}?=", base64::engine::general_purpose::STANDARD.encode(name));
    assert!(text.contains(&format!("From: {} <me@example.com>\r\n", word("Jürgen"))), "{text}");
    let to = format!("To: a@example.com, \"Doe, Jane\" <b@example.com>, {} <c@example.com>\r\n", word("Zoë \"Z\""));
    assert!(text.contains(&to), "{text}");
}
