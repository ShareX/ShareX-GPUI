use super::*;
use crate::destination_pages::{self as pages, Accounts, Section};
use std::collections::BTreeSet;

fn whole_json(config: &UploadersConfig) -> Value {
    let _all = sharex_uploaders::oauth::legacy_file_guard();
    serde_json::to_value(config).unwrap()
}

/// A populated configuration exercising top-level scalars/enums, nested objects, account lists, and `other` entries.
fn populated_config() -> UploadersConfig {
    let mut config = UploadersConfig {
        immich_url: "https://one.example".into(),
        email_smtp_port: 2525,
        google_drive_is_public: true,
        box_share_access_level: BoxShareAccessLevel::Company,
        ..Default::default()
    };
    config.amazon_s3_settings.bucket = Some("shots-bucket".into());
    config.amazon_s3_settings.use_path_style = true;
    config.amazon_s3_settings.multipart_concurrency = 6;
    config.amazon_s3_settings.storage_class = AmazonS3StorageClass::STANDARD_IA;
    config.plik_settings.url = "https://plik.example".into();
    config.plik_settings.ttl = 3.5;
    config.lithiio_settings.user_api_key = "lob-key".into();
    config.pushbullet_settings.user_api_key = "pb-key".into();
    config.pushbullet_settings.selected_device = 1;

    Accounts::Ftp.add(&mut config);
    Accounts::Ftp.add(&mut config);
    config.ftp_account_list[1].host = Some("ftp.example".into());
    config.ftp_account_list[1].port = 2222;
    config.ftp_account_list[1].protocol = FtpProtocol::SFTP;
    config.ftp_account_list[1].is_active = true;
    config.ftp_account_list[1].other.insert("CustomFtpFlag".into(), Value::Bool(true));

    Accounts::SharedFolder.add(&mut config);
    config.localhost_account_list[0].port = 8080;
    config.localhost_account_list[0].other.insert("RemoteProtocol".into(), Value::String("https".into()));

    config.other.insert("FutureSetting".into(), serde_json::json!({ "Nested": [1, 2] }));
    config
}

/// Every editor path shown anywhere in Destination settings (all 47 pages + account lists + custom account/S3 cards).
fn all_editor_paths() -> Vec<Vec<Step>> {
    let mut paths = Vec::new();
    for category in pages::CATEGORIES {
        for def in category.pages {
            for section in pages::sections(def) {
                match section {
                    Section::List { accounts, .. } => {
                        for editor in pages::account_editors(accounts, 0) {
                            paths.push(editor.path);
                        }
                    }
                    Section::Card { editors, .. } => {
                        for editor in editors {
                            paths.push(editor.path);
                        }
                    }
                }
            }
        }
    }
    // Custom card paths outside the generic section builder.
    paths.push(vec![Step::Key("PuushAPIKey")]);
    paths.push(vec![Step::Key("LithiioSettings"), Step::Key("UserAPIKey")]);
    paths.push(vec![Step::Key("PushbulletSettings"), Step::Key("UserAPIKey")]);
    paths.push(vec![Step::Key("PushbulletSettings"), Step::Key("SelectedDevice")]);
    for key in [
        "AccessKeyID",
        "SecretAccessKey",
        "Endpoint",
        "Region",
        "UsePathStyle",
        "Bucket",
        "ObjectPrefix",
        "UseCustomCNAME",
        "CustomDomain",
        "StorageClass",
        "SetPublicACL",
        "SignedPayload",
        "UseMultipartUpload",
        "MultipartConcurrency",
        "RemoveExtensionImage",
        "RemoveExtensionVideo",
        "RemoveExtensionText",
    ] {
        paths.push(vec![Step::Key("AmazonS3Settings"), Step::Key(key)]);
    }
    paths
}

#[test]
fn top_level_table_matches_every_field_of_uploaders_config() {
    let json = whole_json(&UploadersConfig::default());
    let serialized: BTreeSet<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
    let table: BTreeSet<&str> = TOP_LEVEL_NAMES.iter().copied().collect();
    assert_eq!(table.len(), TOP_LEVEL_NAMES.len(), "a top-level name is listed twice");
    assert_eq!(table.difference(&serialized).collect::<Vec<_>>(), Vec::<&&str>::new(), "not in UploadersConfig.json");
    assert_eq!(serialized.difference(&table).collect::<Vec<_>>(), Vec::<&&str>::new(), "missing from TOP_LEVEL_NAMES");
}

#[test]
fn every_config_member_is_registered_at_top_level() {
    for member in pages::CONFIG {
        assert!(TOP_LEVEL_NAMES.contains(&member.name), "{} missing from TOP_LEVEL_NAMES", member.name);
    }
}

#[test]
fn every_shown_editor_path_matches_whole_json_read_and_round_trips() {
    for mut config in [
        {
            let mut c = UploadersConfig::default();
            Accounts::Ftp.add(&mut c);
            Accounts::SharedFolder.add(&mut c);
            c
        },
        populated_config(),
    ] {
        let whole = whole_json(&config);
        for path in all_editor_paths() {
            // The file has this one only when it is on.
            let absent = if path.ends_with(&[Step::Key("FTPSAcceptInvalidCertificate")]) { Value::Bool(false) } else { Value::Null };
            let expected = at_value(&whole, &path).cloned().unwrap_or(absent);
            assert_eq!(get(&config, &path), expected, "get mismatch at {path:?}");
            assert_eq!(get_bool(&config, &path), expected.as_bool().unwrap_or(false), "get_bool mismatch at {path:?}");
            assert_eq!(get_text(&config, &path), expected.as_str().unwrap_or(""), "get_text mismatch at {path:?}");
            assert_eq!(get_number(&config, &path), expected.as_f64().unwrap_or(0.0), "get_number mismatch at {path:?}");
            assert_eq!(get_i64(&config, &path), expected.as_i64(), "get_i64 mismatch at {path:?}");

            // Writing the read value back must succeed and preserve the whole serialized config.
            set(&mut config, &path, expected.clone()).unwrap_or_else(|e| panic!("round-trip set failed at {path:?}: {e}"));
            assert_eq!(get(&config, &path), expected, "round-trip value changed at {path:?}");
        }
        assert_eq!(whole_json(&config), whole);
    }
}

#[test]
fn direct_writes_touch_only_the_target_field_without_rebuilding_config() {
    let mut config = populated_config();
    config.ftp_account_list.reserve(64);
    let ftp_cap = config.ftp_account_list.capacity();
    let ftp_ptr = config.ftp_account_list.as_ptr();

    set(&mut config, &[Step::Key("ImmichURL")], Value::String("https://two.example".into())).unwrap();
    set(&mut config, &[Step::Key("AmazonS3Settings"), Step::Key("Bucket")], Value::String("next-bucket".into())).unwrap();
    set(&mut config, &[Step::Key("FTPAccountList"), Step::Index(1), Step::Key("Host")], Value::String("sftp.example".into())).unwrap();
    set(&mut config, &[Step::Key("LocalhostAccountList"), Step::Index(0), Step::Key("RemoteProtocol")], Value::String("file".into())).unwrap();

    assert_eq!(config.immich_url, "https://two.example");
    assert_eq!(config.amazon_s3_settings.bucket.as_deref(), Some("next-bucket"));
    assert_eq!(config.ftp_account_list[1].host.as_deref(), Some("sftp.example"));
    assert_eq!(config.localhost_account_list[0].other.get("RemoteProtocol").and_then(Value::as_str), Some("file"));

    // Neither the Vec allocation nor unrelated fields were rebuilt.
    assert_eq!(config.ftp_account_list.capacity(), ftp_cap);
    assert_eq!(config.ftp_account_list.as_ptr(), ftp_ptr);
    assert_eq!(config.other["FutureSetting"]["Nested"][1], 2);
}

#[test]
fn null_default_and_strict_type_validation_match_serde() {
    let mut config = populated_config();
    // `MegaEmail` uses `de_null_default`, so `Null` clears it.
    config.mega_email = "user@example.com".into();
    set(&mut config, &[Step::Key("MegaEmail")], Value::Null).unwrap();
    assert_eq!(config.mega_email, "");

    // `ImmichURL` is a strict `String`, so `Null` is rejected without mutation.
    assert!(set(&mut config, &[Step::Key("ImmichURL")], Value::Null).is_err());
    assert_eq!(config.immich_url, "https://one.example");

    // Wrong types on ints/bools/floats fail without mutation.
    assert!(set(&mut config, &[Step::Key("EmailSmtpPort")], Value::String("x".into())).is_err());
    assert_eq!(config.email_smtp_port, 2525);
    assert!(set(&mut config, &[Step::Key("GoogleDriveIsPublic")], Value::from(1)).is_err());
    assert!(config.google_drive_is_public);
    assert!(set(&mut config, &[Step::Key("PlikSettings"), Step::Key("TTL")], Value::String("nan".into())).is_err());
    assert_eq!(config.plik_settings.ttl, 3.5);
}

#[test]
fn opaque_and_invalid_paths_are_rejected_and_never_leak_into_other() {
    let mut config = populated_config();
    assert!(set(&mut config, &[], Value::Null).is_err());
    assert!(set(&mut config, &[Step::Index(0)], Value::Null).is_err());
    assert!(set(&mut config, &[Step::Key("ImgurOAuth2Info")], Value::String("x".into())).is_err());
    assert!(!config.other.contains_key("ImgurOAuth2Info"));
    assert!(set(&mut config, &[Step::Key("PushbulletSettings"), Step::Key("DeviceList")], Value::Null).is_err());
    assert!(set(&mut config, &[Step::Key("AmazonS3Settings"), Step::Key("DoesNotExist")], Value::String("x".into())).is_err());
    assert!(set(&mut config, &[Step::Key("ImmichURL"), Step::Key("Extra")], Value::String("x".into())).is_err());
    assert!(set(&mut config, &[Step::Key("FTPAccountList"), Step::Index(99), Step::Key("Host")], Value::String("x".into())).is_err());
}

#[test]
fn unknown_properties_read_and_write_via_other() {
    let mut config = populated_config();
    assert_eq!(get(&config, &[Step::Key("FutureSetting"), Step::Key("Nested"), Step::Index(1)]), Value::from(2));
    set(&mut config, &[Step::Key("FutureSetting"), Step::Key("Nested"), Step::Index(1)], Value::from(99)).unwrap();
    assert_eq!(config.other["FutureSetting"]["Nested"][1], 99);

    set(&mut config, &[Step::Key("AnotherOne")], Value::from(3)).unwrap();
    assert_eq!(get(&config, &[Step::Key("AnotherOne")]), Value::from(3));
    assert_eq!(get_i64(&config, &[Step::Key("AnotherOne")]), Some(3));
    assert!(get_bool(&config, &[Step::Key("FTPAccountList"), Step::Index(1), Step::Key("CustomFtpFlag")]));
}
